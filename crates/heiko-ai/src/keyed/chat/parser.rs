//! Turns a chat completions stream into the shared events.

use heiko_ai_types::providers::Rates;
use serde_json::{Value, json};

use crate::{
    event::{AssistantEvent, DoneReason},
    keyed::blocks::{Blocks, Kind, priced},
    message::{Timestamp, Usage},
    retry::Class,
    sse::{JsonEvents, SseParser},
};

pub struct ChatParser {
    blocks: Blocks,
    decoder: JsonEvents,
    rates: Rates,
    /// The wire's index and id of the open call.
    call: Option<(Option<u64>, String)>,
    /// Why the model stopped. The usage comes after it.
    stopped: Option<DoneReason>,
}

/// What came with a call, kept in the signature of an empty thinking block
/// right before it.
pub(super) fn extra_content(signature: &str) -> Option<Value> {
    serde_json::from_str::<Value>(signature)
        .ok()?
        .get_mut("extra_content")
        .map(Value::take)
}

impl ChatParser {
    pub fn new(
        model: impl Into<String>,
        timestamp: Timestamp,
        rates: Rates,
    ) -> Self {
        Self {
            blocks: Blocks::new(model.into(), timestamp),
            decoder: JsonEvents::new(),
            rates,
            call: None,
            stopped: None,
        }
    }

    fn frame(
        &mut self,
        frame: &Value,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<(), String> {
        if let Some(error) = frame.get("error").filter(|e| !e.is_null()) {
            return Err(self.error(error));
        }
        // Gateways can begin with frames of their own, each with its id.
        if self.blocks.response.id.is_none()
            && let Some(id) = frame["id"].as_str().filter(|id| !id.is_empty())
        {
            self.blocks.response.id = Some(id.to_owned());
            self.blocks.response.accepted = true;
        }
        let rates = self.rates;
        let choice = frame["choices"].get(0);
        // Moonshot reports it in the choice.
        self.blocks
            .response
            .report(frame, choice, |usage| priced(rates, parse_usage(usage)));
        let Some(choice) = choice else {
            return Ok(());
        };
        if self.stopped.is_none() {
            self.delta(&choice["delta"], out);
        }
        match choice["finish_reason"].as_str() {
            None | Some("") => {}
            Some("length" | "max_tokens" | "model_length") => {
                self.stopped = Some(DoneReason::Length);
            }
            Some(reason @ ("content_filter" | "safety" | "sensitive")) => {
                return Err(format!(
                    "The provider stopped this answer ({reason})."
                ));
            }
            Some(
                reason @ ("error"
                | "network_error"
                | "insufficient_system_resource"),
            ) => {
                return Err(format!(
                    "The provider could not finish this answer ({reason})."
                ));
            }
            Some(_) => self.stopped = Some(DoneReason::Stop),
        }
        Ok(())
    }

    fn error(&mut self, error: &Value) -> String {
        self.blocks.response.error_code = error["code"]
            .as_str()
            .or_else(|| error["type"].as_str())
            .map(str::to_owned)
            .or_else(|| error["code"].as_u64().map(|code| code.to_string()));
        error["message"]
            .as_str()
            .or_else(|| error.as_str())
            .filter(|message| !message.trim().is_empty())
            .unwrap_or("The provider reported an error without a reason.")
            .to_owned()
    }

    fn delta(&mut self, delta: &Value, out: &mut Vec<AssistantEvent>) {
        // The same thinking can come under two names in one delta.
        let thinking = ["reasoning_content", "reasoning", "reasoning_text"]
            .into_iter()
            .find_map(|name| delta[name].as_str().filter(|t| !t.is_empty()));
        if let Some(text) = thinking {
            self.think(text, out);
        }
        match &delta["content"] {
            Value::String(text) => self.say(text, out),
            // Mistral sends the parts of an answer, thinking among them.
            Value::Array(parts) => {
                for part in parts {
                    match &part["thinking"] {
                        Value::Array(parts) => {
                            for part in parts {
                                if let Some(text) = part["text"].as_str() {
                                    self.think(text, out);
                                }
                            }
                        }
                        Value::String(text) => self.think(text, out),
                        _ => {
                            if let Some(text) = part["text"].as_str() {
                                self.say(text, out);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        for call in delta["tool_calls"].as_array().into_iter().flatten() {
            self.call(call, out);
        }
    }

    fn think(&mut self, text: &str, out: &mut Vec<AssistantEvent>) {
        if text.is_empty() {
            return;
        }
        if !matches!(self.blocks.open_kind(), Some(Kind::Thinking { .. })) {
            self.call = None;
            self.blocks.start(Kind::thinking(), out);
        }
        self.blocks.append(text, out);
    }

    fn say(&mut self, text: &str, out: &mut Vec<AssistantEvent>) {
        if text.is_empty() {
            return;
        }
        if !matches!(self.blocks.open_kind(), Some(Kind::Text)) {
            self.call = None;
            self.blocks.start(Kind::Text, out);
        }
        self.blocks.append(text, out);
    }

    fn call(&mut self, call: &Value, out: &mut Vec<AssistantEvent>) {
        let function = &call["function"];
        let index = call["index"].as_u64();
        let id = call["id"].as_str().unwrap_or_default();
        let name = function["name"].as_str().unwrap_or_default();
        // A new call has a name, and another index or another id: some send
        // every call of an answer at index 0, others repeat the id and the
        // name on each piece.
        let same = self.call.as_ref().is_some_and(|(open, known)| {
            name.is_empty()
                || (*open == index && (id.is_empty() || id == known))
        });
        if !same {
            if let Some(extra) =
                call.get("extra_content").filter(|e| !e.is_null())
            {
                let signature = json!({ "extra_content": extra }).to_string();
                self.blocks.start(
                    Kind::Thinking {
                        signature: Some(signature),
                        redacted: false,
                    },
                    out,
                );
            }
            self.blocks.start(
                Kind::Call {
                    id: id.to_owned(),
                    name: name.to_owned(),
                },
                out,
            );
            self.call = Some((index, id.to_owned()));
        }
        match &function["arguments"] {
            Value::String(text) => self.blocks.append(text, out),
            Value::Object(arguments) => {
                let text = Value::Object(arguments.clone()).to_string();
                self.blocks.append(&text, out);
            }
            _ => {}
        }
    }

    fn end(&mut self, out: &mut Vec<AssistantEvent>) -> bool {
        let Some(reason) = self.stopped else {
            return false;
        };
        self.blocks.done(reason, out);
        true
    }
}

impl SseParser for ChatParser {
    fn accepted(&self) -> bool {
        self.blocks.response.accepted
    }

    fn error_code(&self) -> Option<&str> {
        self.blocks.response.error_code.as_deref()
    }

    fn http_error_usage(&self, usage: &Value) -> Usage {
        priced(self.rates, parse_usage(usage))
    }

    fn push(&mut self, mut bytes: &[u8]) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        while !self.blocks.response.finished() {
            match self.decoder.next(&mut bytes) {
                Ok(Some(frame)) => {
                    if let Err(reason) = self.frame(&frame, &mut out) {
                        self.blocks.fail(reason, Class::Fatal, &mut out);
                    }
                }
                Ok(None) => break,
                Err(reason) => {
                    self.blocks.fail(reason, Class::Fatal, &mut out);
                }
            }
        }
        if self.decoder.done && !self.blocks.response.finished() {
            self.end(&mut out);
        }
        out
    }

    fn finish(&mut self) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        // Not every server says `[DONE]`.
        if !self.end(&mut out) {
            self.blocks.fail(
                "The provider closed the answer before its end.",
                Class::Fatal,
                &mut out,
            );
        }
        out
    }

    fn finish_with_error(&mut self, error: &str) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        self.blocks.fail(
            format!("The connection to the provider broke: {error}"),
            Class::Fatal,
            &mut out,
        );
        out
    }
}

fn parse_usage(usage: &Value) -> Usage {
    let count = |value: &Value| value.as_u64().unwrap_or(0);
    let prompt = count(&usage["prompt_tokens"]);
    let details = &usage["prompt_tokens_details"];
    // DeepSeek and Moonshot have a name of their own for it.
    let cache_read = [
        &details["cached_tokens"],
        &usage["prompt_cache_hit_tokens"],
        &usage["cached_tokens"],
    ]
    .into_iter()
    .find_map(Value::as_u64)
    .unwrap_or(0)
    .min(prompt);
    let cache_write = count(&details["cache_write_tokens"])
        .min(prompt.saturating_sub(cache_read));
    let reasoning =
        usage["completion_tokens_details"]["reasoning_tokens"].as_u64();
    let input = prompt - cache_read - cache_write;
    // Thinking some leave out of the completion is in the total.
    let total = count(&usage["total_tokens"]);
    let output =
        count(&usage["completion_tokens"]).max(total.saturating_sub(prompt));
    Usage {
        input,
        output,
        cache_read,
        cache_write,
        reasoning,
        total_tokens: total.max(prompt.saturating_add(output)),
        ..Usage::default()
    }
}

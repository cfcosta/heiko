//! Turns a Messages stream into the shared events.

use heiko_ai_types::providers::Rates;
use serde_json::{Map, Value};

use crate::{
    event::{AssistantEvent, DoneReason},
    keyed::blocks::{Blocks, Kind, priced},
    message::{Timestamp, Usage},
    retry::Class,
    sse::{JsonEvents, SseParser},
};

pub struct MessagesParser {
    blocks: Blocks,
    decoder: JsonEvents,
    rates: Rates,
    /// Later reports hold only the counters that changed.
    usage: Map<String, Value>,
    stopped: Option<DoneReason>,
}

impl MessagesParser {
    pub fn new(
        model: impl Into<String>,
        timestamp: Timestamp,
        rates: Rates,
    ) -> Self {
        Self {
            blocks: Blocks::new(model.into(), timestamp),
            decoder: JsonEvents::new(),
            rates,
            usage: Map::new(),
            stopped: None,
        }
    }

    fn report(&mut self, usage: &Value) {
        let Some(usage) = usage.as_object() else {
            return;
        };
        self.blocks.response.accepted = true;
        self.usage.extend(
            usage
                .iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(name, value)| (name.clone(), value.clone())),
        );
        self.blocks.response.usage =
            priced(self.rates, parse_usage(&Value::Object(self.usage.clone())));
    }

    fn frame(
        &mut self,
        frame: &Value,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<(), (String, Class)> {
        let fatal = |reason: &str| Err((reason.to_owned(), Class::Fatal));
        match frame["type"].as_str().unwrap_or_default() {
            "message_start" => {
                let message = &frame["message"];
                if let Err(reason) =
                    self.blocks.response.bind(message.get("id"), None)
                {
                    return fatal(reason);
                }
                self.report(&message["usage"]);
                self.blocks.response.start(out);
            }
            "content_block_start" => {
                let block = &frame["content_block"];
                let field = |name: &str| {
                    block[name].as_str().unwrap_or_default().to_owned()
                };
                let (kind, text) = match field("type").as_str() {
                    "text" => (Kind::Text, field("text")),
                    "thinking" => (
                        Kind::Thinking {
                            signature: Some(field("signature"))
                                .filter(|s| !s.is_empty()),
                            redacted: false,
                        },
                        field("thinking"),
                    ),
                    "redacted_thinking" => (
                        Kind::Thinking {
                            signature: Some(field("data")),
                            redacted: true,
                        },
                        String::new(),
                    ),
                    "tool_use" => (
                        Kind::Call {
                            id: field("id"),
                            name: field("name"),
                        },
                        // The whole input can come here, and is empty when
                        // it follows in pieces.
                        block["input"]
                            .as_object()
                            .filter(|input| !input.is_empty())
                            .map(|_| block["input"].to_string())
                            .unwrap_or_default(),
                    ),
                    _ => return Ok(()),
                };
                self.blocks.start(kind, out);
                self.blocks.append(&text, out);
            }
            "content_block_delta" => {
                let delta = &frame["delta"];
                let text = |name: &str| delta[name].as_str();
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => self.append(text("text"), out),
                    "thinking_delta" => self.append(text("thinking"), out),
                    "input_json_delta" => {
                        self.append(text("partial_json"), out)
                    }
                    "signature_delta" => {
                        if let Some(Kind::Thinking { signature, .. }) =
                            self.blocks.open_kind()
                        {
                            signature
                                .get_or_insert_default()
                                .push_str(text("signature").unwrap_or(""));
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => self.blocks.close(out),
            "message_delta" => {
                self.report(&frame["usage"]);
                let delta = &frame["delta"];
                match delta["stop_reason"].as_str() {
                    None => {}
                    Some("refusal") => {
                        let why = delta["stop_details"]["explanation"]
                            .as_str()
                            .unwrap_or("It gave no reason.");
                        return Err((
                            format!("The model declined this request. {why}"),
                            Class::Fatal,
                        ));
                    }
                    Some("max_tokens" | "model_context_window_exceeded") => {
                        self.stopped = Some(DoneReason::Length);
                    }
                    Some(_) => self.stopped = Some(DoneReason::Stop),
                }
            }
            "message_stop" => match self.stopped {
                Some(reason) => self.blocks.done(reason, out),
                None => {
                    return fatal("The answer ended without saying why.");
                }
            },
            "error" => {
                let error = &frame["error"];
                let kind = error["type"].as_str().unwrap_or_default();
                self.blocks.response.error_code = Some(kind.to_owned());
                // `Response` keeps this only when nothing was answered yet.
                let class = match kind {
                    "overloaded_error" | "rate_limit_error" => Class::Retryable,
                    _ => Class::Fatal,
                };
                let message = error["message"]
                    .as_str()
                    .unwrap_or("The provider reported an error.");
                return Err((message.to_owned(), class));
            }
            _ => {}
        }
        Ok(())
    }

    fn append(&mut self, text: Option<&str>, out: &mut Vec<AssistantEvent>) {
        self.blocks.append(text.unwrap_or_default(), out);
    }
}

impl SseParser for MessagesParser {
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
                    if let Err((reason, class)) = self.frame(&frame, &mut out) {
                        self.blocks.fail(reason, class, &mut out);
                    }
                }
                Ok(None) => break,
                Err(reason) => {
                    self.blocks.fail(reason, Class::Fatal, &mut out);
                }
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        self.blocks.fail(
            "The provider closed the answer before its end.",
            Class::Fatal,
            &mut out,
        );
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

/// `input_tokens` leaves out what was read from or written to the cache.
fn parse_usage(usage: &Value) -> Usage {
    let count = |name: &str| usage[name].as_u64().unwrap_or(0);
    let input = count("input_tokens");
    let output = count("output_tokens");
    let cache_read = count("cache_read_input_tokens");
    let cache_write = count("cache_creation_input_tokens");
    Usage {
        input,
        output,
        cache_read,
        cache_write,
        reasoning: usage["output_tokens_details"]["thinking_tokens"].as_u64(),
        total_tokens: [input, output, cache_read, cache_write]
            .into_iter()
            .fold(0, u64::saturating_add),
        ..Usage::default()
    }
}

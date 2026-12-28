//! Translate Google's streaming steps to the shared assistant grammar.
//! Step indices on the wire need not match the local content block indices.

use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::{
    event::{AssistantEvent, DoneReason, response::Response},
    message::{TextContent, ThinkingContent, Timestamp, ToolCall, Usage},
    retry::Class,
    sse::{JsonEvents, SseParser},
};

// A step owns one buffer. An unobserved argument stream differs from
// one that supplied an empty (invalid) JSON fragment.
struct Block {
    index: usize,
    kind: Kind,
    fragments: Option<String>,
}

enum Kind {
    Text,
    Thinking(Option<String>),
    ToolCall {
        step_index: Option<u64>,
        id: String,
        name: String,
        initial: Option<Map<String, Value>>,
    },
}

impl Block {
    fn append(&mut self, delta: String, out: &mut Vec<AssistantEvent>) {
        self.fragments.get_or_insert_default().push_str(&delta);
        if delta.is_empty() {
            return;
        }
        let index = self.index;
        out.push(match self.kind {
            Kind::Text => AssistantEvent::TextDelta { index, delta },
            Kind::Thinking(_) => AssistantEvent::ThinkingDelta { index, delta },
            Kind::ToolCall { .. } => {
                AssistantEvent::ToolCallDelta { index, delta }
            }
        });
    }

    fn finish(self) -> AssistantEvent {
        let Self {
            index,
            kind,
            fragments,
        } = self;
        match kind {
            Kind::Text => AssistantEvent::TextEnd {
                index,
                content: TextContent {
                    text: fragments.unwrap_or_default(),
                    text_signature: None,
                },
            },
            Kind::Thinking(signature) => AssistantEvent::ThinkingEnd {
                index,
                content: ThinkingContent {
                    thinking: fragments.unwrap_or_default(),
                    thinking_signature: signature,
                    redacted: None,
                },
            },
            Kind::ToolCall {
                id, name, initial, ..
            } => {
                let (arguments, arguments_error) = match (fragments, initial) {
                    (Some(text), _) => crate::wire_json::arguments(&text),
                    (None, Some(args)) => (args, None),
                    (None, None) => (
                        Map::new(),
                        Some("Missing tool call arguments".to_owned()),
                    ),
                };
                AssistantEvent::ToolCallEnd {
                    index,
                    tool_call: ToolCall {
                        id,
                        name,
                        arguments,
                        arguments_error,
                    },
                }
            }
        }
    }
}

/// Incremental SSE parser for Google Interactions `createPerUserQuota`
/// streams. Guarantees valid [`AssistantEvent`] grammar on any byte-chunking.
pub struct InteractionsParser {
    response: Response,
    calls: HashSet<String>,
    steps: HashSet<u64>,
    active: Option<Block>,
    pending_signature: Option<String>,
    decoder: JsonEvents,
}

impl InteractionsParser {
    pub fn new(model: impl Into<String>, timestamp: Timestamp) -> Self {
        Self {
            response: Response::new(model.into(), timestamp),
            calls: HashSet::new(),
            steps: HashSet::new(),
            active: None,
            pending_signature: None,
            decoder: JsonEvents::new(),
        }
    }

    /// Feeds raw HTTP response bytes and returns all resulting events.
    #[inline]
    pub fn feed(&mut self, mut bytes: &[u8]) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        while !self.response.finished() {
            match self.decoder.next(&mut bytes) {
                Ok(Some(event)) => {
                    if let Err(reason) = self.handle_event(&event, &mut out) {
                        self.emit_error(reason, &mut out);
                    }
                }
                Ok(None) => break,
                Err(reason) => self.emit_error(reason, &mut out),
            }
        }
        out
    }

    /// EOF cannot complete an unterminated SSE event.
    pub fn finish(&mut self) -> Vec<AssistantEvent> {
        self.finish_with_reason(
            "Google Interactions stream ended before completion",
        )
    }

    fn finish_with_reason(&mut self, reason: &str) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        self.emit_error(reason, &mut out);
        out
    }

    fn emit_error(
        &mut self,
        message: impl Into<String>,
        out: &mut Vec<AssistantEvent>,
    ) {
        // An error can cut the open block. Synthesizing ToolCallEnd here
        // would make an interrupted call look complete to a steering cut.
        self.active = None;
        self.response.fail(message, Class::Fatal, out);
    }

    fn kind(&self) -> Option<&Kind> {
        self.active.as_ref().map(|block| &block.kind)
    }

    fn close_active(&mut self, out: &mut Vec<AssistantEvent>) {
        if let Some(block) = self.active.take() {
            out.push(block.finish());
        }
    }

    fn open(
        &mut self,
        mut kind: Kind,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<&mut Block, &'static str> {
        self.close_active(out);
        let index = self.response.block();
        out.push(match &mut kind {
            Kind::Text => AssistantEvent::TextStart { index },
            Kind::Thinking(signature) => {
                if signature.is_none() {
                    *signature = self.pending_signature.take();
                }
                AssistantEvent::ThinkingStart { index }
            }
            Kind::ToolCall { id, name, .. } => {
                if !self.calls.insert(id.clone()) {
                    return Err("Duplicate Google function call ID");
                }
                AssistantEvent::ToolCallStart {
                    index,
                    id: id.clone(),
                    name: name.clone(),
                }
            }
        });
        Ok(self.active.insert(Block {
            index,
            kind,
            fragments: None,
        }))
    }

    fn handle_event<'a>(
        &mut self,
        event: &'a Value,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<(), &'a str> {
        let kind = event
            .get("event_type")
            .or_else(|| event.get("type"))
            .and_then(Value::as_str)
            .ok_or("Missing Interactions event type")?;
        let interaction = event.get("interaction");
        self.response.report(event, interaction, parse_usage);
        // A bare id belongs to a generation only on its own envelope.
        let id = match kind {
            "interaction.start"
            | "interaction.created"
            | "interaction.completed"
            | "interaction.complete" => interaction.unwrap_or(event).get("id"),
            _ => interaction.and_then(|v| v.get("id")),
        };
        self.response.bind(id, event.get("interaction_id"))?;
        self.response.accepted |= matches!(
            kind,
            "interaction.created"
                | "interaction.start"
                | "interaction.status_update"
                | "step.start"
                | "step.stop"
        );
        self.response.start(out);
        match kind {
            "error" => {
                let error = event.get("error").unwrap_or(event);
                self.response.error_code = error["status"]
                    .as_str()
                    .or_else(|| error["code"].as_str())
                    .map(str::to_owned)
                    .or_else(|| error["code"].as_u64().map(|n| n.to_string()));
                return Err(error["message"]
                    .as_str()
                    .unwrap_or("Google Interactions stream failed"));
            }
            "step.start" | "step.delta" | "step.stop" => {
                let index = self.step_index(kind, event)?;
                match kind {
                    "step.start" => {
                        self.start_step(&event["step"], index, out)?
                    }
                    "step.delta" => self.delta(&event["delta"], out)?,
                    _ => self.close_active(out),
                }
            }
            "interaction.completed" | "interaction.complete" => {
                self.complete(event, interaction.unwrap_or(event), out)?;
            }
            _ => {}
        }
        Ok(())
    }

    // A call must end on the same step on which it began. Older quota
    // streams omit the index consistently. A new step never ends a call.
    fn step_index(
        &mut self,
        kind: &str,
        event: &Value,
    ) -> Result<Option<u64>, &'static str> {
        let starting = kind == "step.start";
        if starting && matches!(self.kind(), Some(Kind::ToolCall { .. })) {
            return Err("Unfinished Google function call");
        }
        let index = event
            .get("index")
            .map(|v| v.as_u64().ok_or("Invalid Google step index"))
            .transpose()?;
        if starting && index.is_some_and(|n| !self.steps.insert(n)) {
            return Err("Repeated Google step index");
        }
        if let Some(Kind::ToolCall { step_index, .. }) = self.kind()
            && *step_index != index
        {
            return Err("Google function call changed steps");
        }
        Ok(index)
    }

    fn start_step(
        &mut self,
        step: &Value,
        index: Option<u64>,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<(), &'static str> {
        if !step.is_object() {
            return Err("Malformed Interactions step");
        }
        match step["type"].as_str() {
            Some("thought")
                if !matches!(self.kind(), Some(Kind::Thinking(_))) =>
            {
                let sig = step["signature"].as_str().map(str::to_owned);
                self.open(Kind::Thinking(sig), out)?
                    .append(join_text_parts(&step["summary"]), out);
            }
            Some("model_output") => {
                self.open(Kind::Text, out)?
                    .append(join_text_parts(&step["content"]), out);
            }
            Some("function_call") => {
                let field = |key: &str| {
                    step[key]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned)
                };
                let id =
                    field("id").ok_or("Missing Google function call ID")?;
                let name =
                    field("name").ok_or("Missing Google function name")?;
                let initial = match step.get("arguments") {
                    None => None,
                    Some(Value::Object(args)) => Some(args.clone()),
                    _ => {
                        return Err(
                            "Google function arguments must be an object",
                        );
                    }
                };
                self.open(
                    Kind::ToolCall {
                        step_index: index,
                        id,
                        name,
                        initial,
                    },
                    out,
                )?;
            }
            _ => {}
        }
        Ok(())
    }

    fn delta(
        &mut self,
        delta: &Value,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<(), &'static str> {
        if !delta.is_object() {
            return Err("Malformed Interactions delta");
        }
        let kind = delta["type"].as_str().unwrap_or("");
        let call = matches!(self.kind(), Some(Kind::ToolCall { .. }));
        let fragment = match kind {
            "arguments" | "arguments_delta" => {
                let text = delta
                    .get("arguments")
                    .unwrap_or(&delta["text"])
                    .as_str()
                    .ok_or("Google argument delta must be a string")?;
                if !call {
                    return Err(
                        "Google argument delta without a function call",
                    );
                }
                text.to_owned()
            }
            _ if call => return Err("Unfinished Google function call"),
            "text" => {
                let text = delta["text"]
                    .as_str()
                    .ok_or("Malformed Google text delta")?;
                if text.is_empty() {
                    return Ok(());
                }
                if !matches!(self.kind(), Some(Kind::Text)) {
                    self.open(Kind::Text, out)?;
                }
                text.to_owned()
            }
            "thought" | "thought_summary" | "raw_thought" => {
                let text = extract_thought_delta(delta);
                if text.is_empty() {
                    return Ok(());
                }
                if !matches!(self.kind(), Some(Kind::Thinking(_))) {
                    self.open(Kind::Thinking(None), out)?;
                }
                text
            }
            _ => {
                if (kind == "thought_signature" || delta.get("text").is_none())
                    && let Some(sig) =
                        delta["signature"].as_str().filter(|s| !s.is_empty())
                {
                    let slot = match &mut self.active {
                        Some(Block {
                            kind: Kind::Thinking(signature),
                            ..
                        }) => signature,
                        _ => &mut self.pending_signature,
                    };
                    *slot = Some(sig.to_owned());
                }
                return Ok(());
            }
        };
        self.active
            .as_mut()
            .expect("open block")
            .append(fragment, out);
        Ok(())
    }

    fn complete(
        &mut self,
        event: &Value,
        interaction: &Value,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<(), &'static str> {
        let status = interaction["status"].as_str().unwrap_or("");
        // A truncated interaction ends with Length even mid-call.
        let reason = if status.eq_ignore_ascii_case("incomplete") {
            DoneReason::Length
        } else {
            if crate::wire_json::has_failure_details(event)
                || crate::wire_json::has_failure_details(interaction)
            {
                return Err("Successful interaction included failure details");
            }
            if matches!(self.kind(), Some(Kind::ToolCall { .. })) {
                return Err("Unfinished Google function call");
            }
            if !(status.eq_ignore_ascii_case("completed")
                || (status.eq_ignore_ascii_case("requires_action")
                    && !self.calls.is_empty()))
            {
                return Err("Unexpected Google interaction status");
            }
            DoneReason::Stop
        };
        self.close_active(out);
        self.response.done(reason, !self.calls.is_empty(), out);
        Ok(())
    }
}

impl SseParser for InteractionsParser {
    fn accepted(&self) -> bool {
        self.response.accepted
    }

    fn error_code(&self) -> Option<&str> {
        self.response.error_code.as_deref()
    }

    fn http_error_usage(&self, usage: &Value) -> Usage {
        parse_usage(usage)
    }

    #[inline]
    fn push(&mut self, bytes: &[u8]) -> Vec<AssistantEvent> {
        self.feed(bytes)
    }

    fn finish(&mut self) -> Vec<AssistantEvent> {
        Self::finish(self)
    }

    fn finish_with_error(&mut self, error: &str) -> Vec<AssistantEvent> {
        self.finish_with_reason(&format!(
            "Google Interactions stream read error: {error}"
        ))
    }
}

fn join_text_parts(value: &Value) -> String {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect()
}

fn extract_thought_delta(delta: &Value) -> String {
    let content = &delta["content"];
    delta["text"]
        .as_str()
        .or_else(|| content.as_str())
        .or_else(|| content["text"].as_str())
        .map_or_else(|| join_text_parts(content), str::to_owned)
}

fn parse_usage(usage: &Value) -> Usage {
    let u64_of =
        |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    let prompt_tokens = u64_of("total_input_tokens");
    let cache_read = u64_of("total_cached_tokens");
    let candidates = u64_of("total_output_tokens");
    let thought = u64_of("total_thought_tokens");
    let tool_use = u64_of("total_tool_use_tokens");
    let output = candidates.saturating_add(thought);
    let input = prompt_tokens
        .saturating_sub(cache_read)
        .saturating_add(tool_use);
    let total_tokens = usage
        .get("total_tokens")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| {
            prompt_tokens
                .saturating_add(output)
                .saturating_add(tool_use)
        });
    Usage {
        input,
        output,
        cache_read,
        cache_write: 0,
        reasoning: usage.get("total_thought_tokens").and_then(Value::as_u64),
        total_tokens,
        ..Usage::default()
    }
}

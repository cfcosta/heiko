//! Translate Google's streaming steps to the shared assistant grammar.
//! Step indices on the wire need not match the local content block indices.

use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::{
    event::{AssistantEvent, DoneReason, ErrorReason},
    message::{TextContent, ThinkingContent, Timestamp, ToolCall, Usage},
    retry::Class,
    sse::{JsonEvents, SseParser},
};

enum ActiveBlock {
    Text {
        index: usize,
        text: String,
    },
    Thinking {
        index: usize,
        thinking: String,
        signature: Option<String>,
    },
    ToolCall {
        index: usize,
        step_index: Option<u64>,
        id: String,
        name: String,
        initial_args: Option<Map<String, Value>>,
        partial_json: Option<String>,
    },
}

/// Incremental SSE parser for Google Interactions `createPerUserQuota`
/// streams. Guarantees valid [`AssistantEvent`] grammar on any byte-chunking.
pub struct InteractionsParser {
    model: String,
    timestamp: Timestamp,
    started: bool,
    response_id: Option<String>,
    accepted: bool,
    error_code: Option<String>,
    finished: bool,
    next_index: usize,
    calls: HashSet<String>,
    steps: HashSet<u64>,
    active: Option<ActiveBlock>,
    pending_signature: Option<String>,
    latest_usage: Usage,
    decoder: JsonEvents,
}

impl InteractionsParser {
    pub fn new(model: impl Into<String>, timestamp: Timestamp) -> Self {
        Self {
            model: model.into(),
            timestamp,
            started: false,
            response_id: None,
            accepted: false,
            error_code: None,
            finished: false,
            next_index: 0,
            calls: HashSet::new(),
            steps: HashSet::new(),
            active: None,
            pending_signature: None,
            latest_usage: Usage::default(),
            decoder: JsonEvents::new(),
        }
    }

    /// Feeds raw HTTP response bytes and returns all resulting events.
    #[inline]
    pub fn feed(&mut self, mut bytes: &[u8]) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        while !self.finished {
            match self.decoder.next(&mut bytes) {
                Ok(Some(event)) => self.handle_event(&event, &mut out),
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
        if !self.finished {
            self.emit_error(reason, &mut out);
        }
        out
    }

    fn emit_error(
        &mut self,
        message: impl Into<String>,
        out: &mut Vec<AssistantEvent>,
    ) {
        self.ensure_started(out);
        // An error can cut the open block. Synthesizing ToolCallEnd here
        // would make an interrupted call look complete to a steering cut.
        self.active = None;
        self.finished = true;
        out.push(AssistantEvent::Error {
            reason: ErrorReason::Error,
            message: message.into(),
            usage: self.latest_usage.clone(),
            class: Class::Fatal,
        });
    }

    fn alloc_index(&mut self, out: &mut Vec<AssistantEvent>) -> usize {
        self.close_active(out);
        let index = self.next_index;
        self.next_index += 1;
        index
    }

    fn set_thought_signature(&mut self, sig: &str) {
        if let Some(ActiveBlock::Thinking { signature, .. }) = &mut self.active
        {
            *signature = Some(sig.to_owned());
        } else {
            self.pending_signature = Some(sig.to_owned());
        }
    }

    fn ensure_started(&mut self, out: &mut Vec<AssistantEvent>) {
        if !self.started {
            self.started = true;
            out.push(AssistantEvent::Start {
                model: self.model.clone(),
                response_id: self.response_id.clone(),
                timestamp: self.timestamp,
            });
        }
    }

    fn close_active(&mut self, out: &mut Vec<AssistantEvent>) {
        let Some(block) = self.active.take() else {
            return;
        };
        match block {
            ActiveBlock::Text { index, text } => {
                out.push(AssistantEvent::TextEnd {
                    index,
                    content: TextContent {
                        text,
                        text_signature: None,
                    },
                });
            }
            ActiveBlock::Thinking {
                index,
                thinking,
                mut signature,
            } => {
                if signature.is_none() {
                    signature = self.pending_signature.take();
                }
                out.push(AssistantEvent::ThinkingEnd {
                    index,
                    content: ThinkingContent {
                        thinking,
                        thinking_signature: signature,
                        redacted: None,
                    },
                });
            }
            ActiveBlock::ToolCall {
                index,
                id,
                name,
                initial_args,
                partial_json,
                ..
            } => {
                let (arguments, arguments_error) =
                    match (partial_json, initial_args) {
                        (Some(text), _) => crate::wire_json::arguments(&text),
                        (None, Some(args)) => (args, None),
                        (None, None) => (
                            Map::new(),
                            Some("Missing tool call arguments".to_owned()),
                        ),
                    };
                out.push(AssistantEvent::ToolCallEnd {
                    index,
                    tool_call: ToolCall {
                        id,
                        name,
                        arguments,
                        arguments_error,
                    },
                });
            }
        }
    }

    fn start_text(&mut self, initial: &str, out: &mut Vec<AssistantEvent>) {
        let index = self.alloc_index(out);
        out.push(AssistantEvent::TextStart { index });
        let mut text = String::new();
        if !initial.is_empty() {
            text.push_str(initial);
            out.push(AssistantEvent::TextDelta {
                index,
                delta: initial.to_owned(),
            });
        }
        self.active = Some(ActiveBlock::Text { index, text });
    }

    fn start_thinking(
        &mut self,
        initial: &str,
        signature: Option<String>,
        out: &mut Vec<AssistantEvent>,
    ) {
        let index = self.alloc_index(out);
        let sig = signature.or_else(|| self.pending_signature.take());
        out.push(AssistantEvent::ThinkingStart { index });
        let mut thinking = String::new();
        if !initial.is_empty() {
            thinking.push_str(initial);
            out.push(AssistantEvent::ThinkingDelta {
                index,
                delta: initial.to_owned(),
            });
        }
        self.active = Some(ActiveBlock::Thinking {
            index,
            thinking,
            signature: sig,
        });
    }

    fn start_tool_call(
        &mut self,
        id: String,
        step_index: Option<u64>,
        name: String,
        args: Option<Map<String, Value>>,
        out: &mut Vec<AssistantEvent>,
    ) {
        let index = self.alloc_index(out);
        if !self.calls.insert(id.clone()) {
            return self.emit_error("Duplicate Google function call ID", out);
        }
        out.push(AssistantEvent::ToolCallStart {
            index,
            id: id.clone(),
            name: name.clone(),
        });
        self.active = Some(ActiveBlock::ToolCall {
            index,
            step_index,
            id,
            name,
            initial_args: args,
            partial_json: None,
        });
    }

    fn handle_event(&mut self, event: &Value, out: &mut Vec<AssistantEvent>) {
        let Some(event_type) = event
            .get("event_type")
            .or_else(|| event.get("type"))
            .and_then(Value::as_str)
        else {
            return self.emit_error("Missing Interactions event type", out);
        };
        let interaction = event.get("interaction");
        let nested = interaction
            .and_then(|i| i.get("usage"))
            .and_then(Value::as_object);
        let top = event.get("usage").and_then(Value::as_object);
        self.accepted |= nested.is_some() || top.is_some();
        // Reports replace each other. An empty placeholder still
        // acknowledges a generation but has no counters to substitute.
        if let Some(usage) = nested
            .filter(|u| !u.is_empty())
            .or_else(|| top.filter(|u| !u.is_empty()))
        {
            self.latest_usage = parse_usage(usage);
        }
        // Only an interaction envelope can supply a bare id. Individual
        // steps and transport events have their own independent identities.
        let id = match interaction {
            Some(value) => value.get("id"),
            None if matches!(
                event_type,
                "interaction.start"
                    | "interaction.created"
                    | "interaction.completed"
                    | "interaction.complete"
            ) =>
            {
                event.get("id")
            }
            None => None,
        };
        if let Err(reason) = crate::wire_json::bind_generation(
            &mut self.response_id,
            id,
            event.get("interaction_id"),
        ) {
            return self.emit_error(reason, out);
        }
        self.accepted |= self.response_id.is_some()
            || matches!(
                event_type,
                "interaction.created"
                    | "interaction.start"
                    | "interaction.status_update"
                    | "step.start"
                    | "step.stop"
            );
        self.ensure_started(out);

        // A new step cannot implicitly close a tool call. Incomplete
        // interactions still report Length so the runner can diagnose it.
        let open_call =
            matches!(self.active, Some(ActiveBlock::ToolCall { .. }));
        if event_type == "step.start" && open_call {
            return self.emit_error("Unfinished Google function call", out);
        }
        // Google's step.start, step.delta and step.stop use the same
        // numeric index (https://ai.google.dev/gemini-api/docs/streaming).
        // Also accept older, consistently unindexed quota streams.
        let wire_index = if matches!(
            event_type,
            "step.start" | "step.delta" | "step.stop"
        ) {
            match event.get("index") {
                None => None,
                Some(index) => {
                    let Some(n) = index.as_u64() else {
                        return self
                            .emit_error("Invalid Google step index", out);
                    };
                    if event_type == "step.start" && !self.steps.insert(n) {
                        return self
                            .emit_error("Repeated Google step index", out);
                    }
                    Some(n)
                }
            }
        } else {
            None
        };
        if matches!(event_type, "step.delta" | "step.stop")
            && let Some(ActiveBlock::ToolCall { step_index, .. }) = &self.active
            && *step_index != wire_index
        {
            return self.emit_error("Google function call changed steps", out);
        }

        match event_type {
            "error" => {
                let error = event.get("error").unwrap_or(event);
                self.error_code = error["status"]
                    .as_str()
                    .or_else(|| error["code"].as_str())
                    .map(str::to_owned)
                    .or_else(|| {
                        error.get("code")?.as_u64().map(|code| code.to_string())
                    });
                let msg = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Google Interactions stream failed");
                self.emit_error(msg, out);
            }
            "step.start" => {
                let Some(step) = event.get("step").and_then(Value::as_object)
                else {
                    return self.emit_error("Malformed Interactions step", out);
                };
                match step.get("type").and_then(Value::as_str) {
                    Some("thought") => {
                        let sig = map_str(step, "signature");
                        let initial = join_text_parts(step.get("summary"));
                        if !matches!(
                            self.active,
                            Some(ActiveBlock::Thinking { .. })
                        ) {
                            self.start_thinking(&initial, sig, out);
                        }
                    }
                    Some("model_output") => {
                        let initial = join_text_parts(step.get("content"));
                        self.start_text(&initial, out);
                    }
                    Some("function_call") => {
                        let Some(id) = map_str(step, "id")
                            .filter(|s| !s.trim().is_empty())
                        else {
                            return self.emit_error(
                                "Missing Google function call ID",
                                out,
                            );
                        };
                        let Some(name) = map_str(step, "name")
                            .filter(|s| !s.trim().is_empty())
                        else {
                            return self.emit_error(
                                "Missing Google function name",
                                out,
                            );
                        };
                        let args = match step.get("arguments") {
                            None => None,
                            Some(Value::Object(map)) => Some(map.clone()),
                            Some(_) => return self.emit_error(
                                "Google function arguments must be an object",
                                out,
                            ),
                        };
                        self.start_tool_call(id, wire_index, name, args, out);
                    }
                    _ => {}
                }
            }
            "step.delta" => {
                let Some(delta) = event.get("delta").and_then(Value::as_object)
                else {
                    return self
                        .emit_error("Malformed Interactions delta", out);
                };
                let delta_type =
                    delta.get("type").and_then(Value::as_str).unwrap_or("");
                if open_call
                    && !matches!(delta_type, "arguments" | "arguments_delta")
                {
                    return self
                        .emit_error("Unfinished Google function call", out);
                }
                match delta_type {
                    "text" => {
                        let Some(text) =
                            delta.get("text").and_then(Value::as_str)
                        else {
                            return self.emit_error(
                                "Malformed Google text delta",
                                out,
                            );
                        };
                        if text.is_empty() {
                            return;
                        }
                        if let Some(ActiveBlock::Text { index, text: acc }) =
                            &mut self.active
                        {
                            acc.push_str(text);
                            out.push(AssistantEvent::TextDelta {
                                index: *index,
                                delta: text.to_owned(),
                            });
                        } else {
                            self.start_text(text, out);
                        }
                    }
                    "thought" | "thought_summary" | "raw_thought" => {
                        let text = extract_thought_delta(delta);
                        if text.is_empty() {
                            return;
                        }
                        if let Some(ActiveBlock::Thinking {
                            index,
                            thinking,
                            ..
                        }) = &mut self.active
                        {
                            thinking.push_str(&text);
                            out.push(AssistantEvent::ThinkingDelta {
                                index: *index,
                                delta: text,
                            });
                        } else {
                            self.start_thinking(&text, None, out);
                        }
                    }
                    "thought_signature" => {
                        if let Some(sig) = delta
                            .get("signature")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            self.set_thought_signature(sig);
                        }
                    }
                    "arguments" | "arguments_delta" => {
                        let Some(frag) = delta
                            .get("arguments")
                            .or_else(|| delta.get("text"))
                            .and_then(Value::as_str)
                        else {
                            return self.emit_error(
                                "Google argument delta must be a string",
                                out,
                            );
                        };
                        let Some(ActiveBlock::ToolCall {
                            index,
                            partial_json,
                            ..
                        }) = &mut self.active
                        else {
                            return self.emit_error(
                                "Google argument delta without a function call",
                                out,
                            );
                        };
                        partial_json.get_or_insert_default().push_str(frag);
                        if !frag.is_empty() {
                            out.push(AssistantEvent::ToolCallDelta {
                                index: *index,
                                delta: frag.to_owned(),
                            });
                        }
                    }
                    _ => {
                        if let Some(sig) = delta
                            .get("signature")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            && delta.get("text").is_none()
                        {
                            self.set_thought_signature(sig);
                        }
                    }
                }
            }
            "step.stop" => {
                self.close_active(out);
            }
            "interaction.completed" | "interaction.complete" => {
                let interaction = event.get("interaction").unwrap_or(event);
                let status = interaction
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !status.eq_ignore_ascii_case("incomplete") {
                    if crate::wire_json::has_failure_details(event)
                        || crate::wire_json::has_failure_details(interaction)
                    {
                        return self.emit_error(
                            "Successful interaction included failure details",
                            out,
                        );
                    }
                    if open_call {
                        return self.emit_error(
                            "Unfinished Google function call",
                            out,
                        );
                    }
                    if !(status.eq_ignore_ascii_case("completed")
                        || (status.eq_ignore_ascii_case("requires_action")
                            && !self.calls.is_empty()))
                    {
                        self.emit_error(
                            "Unexpected Google interaction status",
                            out,
                        );
                        return;
                    }
                }
                self.close_active(out);
                // A cut-off reply stays `Length` even with a tool call
                // in it, so the runner refuses its half-written arguments
                // instead of running them; only a whole reply becomes
                // `ToolUse`, as in the Responses stream.
                let reason = if status.eq_ignore_ascii_case("incomplete") {
                    DoneReason::Length
                } else if !self.calls.is_empty() {
                    DoneReason::ToolUse
                } else {
                    DoneReason::Stop
                };
                self.finished = true;
                out.push(AssistantEvent::Done {
                    reason,
                    usage: self.latest_usage.clone(),
                    response_id: self.response_id.take(),
                });
            }
            _ => {}
        }
    }
}

impl SseParser for InteractionsParser {
    fn accepted(&self) -> bool {
        self.accepted
    }

    fn error_code(&self) -> Option<&str> {
        self.error_code.as_deref()
    }

    fn http_error_usage(&self, usage: &Value) -> Usage {
        usage.as_object().map(parse_usage).unwrap_or_default()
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

fn map_str(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).and_then(Value::as_str).map(ToOwned::to_owned)
}

fn join_text_parts(value: Option<&Value>) -> String {
    let Some(arr) = value.and_then(Value::as_array) else {
        return String::new();
    };
    arr.iter()
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("")
}

fn extract_thought_delta(delta: &Map<String, Value>) -> String {
    if let Some(text) = delta.get("text").and_then(Value::as_str) {
        return text.to_owned();
    }
    if let Some(content) = delta.get("content") {
        if let Some(s) = content.as_str() {
            return s.to_owned();
        }
        if content.is_array() {
            return join_text_parts(Some(content));
        }
        if let Some(s) = content.get("text").and_then(Value::as_str) {
            return s.to_owned();
        }
    }
    String::new()
}

fn parse_usage(usage: &Map<String, Value>) -> Usage {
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

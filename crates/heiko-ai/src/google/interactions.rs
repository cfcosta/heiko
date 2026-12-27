//! Gemini Interactions API (`POST /v1beta/interactions:createPerUserQuota`)
//! streaming client implementing [`crate::llm::Llm`] and
//! [`crate::llm::LlmSession`] for Google AI Ultra plans.

use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use serde_json::{Map, Value, json};

use super::{AccountId, GoogleAuth};
use crate::{
    event::{AssistantEvent, DoneReason, ErrorReason},
    history::Revision,
    http::{self, Dialer, Tls},
    llm::{Llm, LlmError, LlmSession},
    message::{
        AssistantBlock,
        InputBlock,
        Message,
        StopReason,
        TextContent,
        ThinkingContent,
        Timestamp,
        ToolCall,
        Usage,
        UserContent,
    },
    refusal::Refusal,
    responses::{
        input::InputItems,
        request::{ReasoningEffort, Settings},
    },
    retry::Class,
    sse::{
        JsonEvents,
        Payload,
        Source,
        SseLimits,
        SseLlmSession,
        SseParser,
        SseTurn,
        classify_common_http_error,
        drive_sse_with_client,
    },
};

/// `Api-Revision` header required by Google's Interactions per-user-quota API.
pub const API_REVISION: &str = "2026-05-20";

/// Google AI Ultra upgrade URL surfaced on entitlement refusals.
pub const UPGRADE_URL: &str = "https://one.google.com/settings?expand=upgrade&g1_last_touchpoint=64&g1_landing_page=75&utm_source=ai_studio&utm_campaign=ais_gemini_api_upsell&utm_medium=web";

/// Fixed Google AI Ultra plan release catalog (`plan-models.ts`): plan tokens
/// cannot call `models.list`.
pub const PLAN_MODELS: &[PlanModel] = &[
    PlanModel {
        id: "gemini-4-hydrogen",
        name: "Gemini 4 Hydrogen",
        context_window: 1_048_576,
        max_output: 65_536,
        reasoning: true,
    },
    PlanModel {
        id: "gemini-4-neon",
        name: "Gemini 4 Neon",
        context_window: 1_048_576,
        max_output: 65_536,
        reasoning: true,
    },
    PlanModel {
        id: "gemini-4-carbon",
        name: "Gemini 4 Carbon",
        context_window: 1_048_576,
        max_output: 65_536,
        reasoning: true,
    },
    PlanModel {
        id: "gemini-3.5-flash-lite",
        name: "Gemini 3.5 Flash-Lite",
        context_window: 1_048_576,
        max_output: 65_536,
        reasoning: true,
    },
    PlanModel {
        id: "gemini-flash-lite-latest",
        name: "Gemini Flash-Lite Latest",
        context_window: 1_048_576,
        max_output: 65_536,
        reasoning: true,
    },
];

pub use crate::model::PlanModel;

/// Maps a [`ReasoningEffort`] to Gemini Interactions' `thinking_level`.
pub fn thinking_level(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::None | ReasoningEffort::Minimal => "minimal",
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High
        | ReasoningEffort::Xhigh
        | ReasoningEffort::Max => "high",
    }
}

/// Builds the JSON request body for `POST /v1beta/interactions:createPerUserQuota`.
pub fn build_request_body(
    settings: &Settings,
    transcript: &[Message],
) -> Value {
    let input: Vec<Value> =
        transcript.iter().flat_map(convert_message).collect();

    let mut body = request_fields(settings);
    body.insert("input".into(), Value::Array(input));
    Value::Object(body)
}

fn request_fields(settings: &Settings) -> Map<String, Value> {
    let mut body = Map::new();
    body.insert("model".into(), json!(settings.model));
    body.insert("store".into(), Value::Bool(false));
    body.insert("stream".into(), Value::Bool(true));

    if let Some(instructions) = &settings.instructions
        && !instructions.is_empty()
    {
        body.insert("system_instruction".into(), json!(instructions));
    }

    if !settings.tools.is_empty() {
        let tools: Vec<Value> = settings
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.parameters,
                })
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }

    let mut generation = Map::new();
    if let Some(max_tokens) = settings.max_output_tokens {
        generation.insert("max_output_tokens".into(), json!(max_tokens));
    }
    if let Some(effort) = settings.reasoning {
        generation
            .insert("thinking_level".into(), json!(thinking_level(effort)));
        generation.insert("thinking_summaries".into(), json!("auto"));
    }
    if !generation.is_empty() {
        body.insert("generation_config".into(), Value::Object(generation));
    }

    body
}

/// Interactions input is a direct concatenation of per-message steps.
/// Unlike Responses, no later step changes the selection of an old one.
#[derive(Default)]
struct Steps {
    revision: Option<Arc<Revision>>,
    converted: usize,
    input: InputItems,
}

impl Steps {
    fn payload(&mut self, settings: &Settings, source: Source<'_>) -> Payload {
        let (messages, revision) = match source {
            Source::Slice(messages) => (messages, None),
            Source::History(history) => (&history[..], Some(&history.revision)),
        };
        if !self
            .revision
            .as_ref()
            .zip(revision)
            .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
        {
            self.revision = revision.cloned();
            self.converted = 0;
            self.input = InputItems::default();
        }
        if self.converted < messages.len() {
            self.input.append(
                messages[self.converted..]
                    .iter()
                    .flat_map(convert_message)
                    .map(Arc::new),
            );
            self.converted = messages.len();
        }
        let input = if revision.is_some() {
            self.input.clone()
        } else {
            std::mem::take(&mut self.input)
        };
        Payload {
            fields: request_fields(settings),
            input,
        }
    }
}

fn convert_input_block(block: &InputBlock, pad_empty: bool) -> Value {
    match block {
        InputBlock::Text(t) => {
            let text = if pad_empty && t.text.is_empty() {
                " "
            } else {
                t.text.as_str()
            };
            json!({ "type": "text", "text": text })
        }
        InputBlock::Image(img) => json!({
            "type": "image",
            "mime_type": img.mime_type,
            "data": img.data,
        }),
    }
}

fn convert_message(message: &Message) -> Vec<Value> {
    match message {
        Message::User(user) => {
            let content = match &user.content {
                UserContent::Text(text) => {
                    let text =
                        if text.is_empty() { " " } else { text.as_str() };
                    vec![json!({ "type": "text", "text": text })]
                }
                UserContent::Blocks(blocks) => {
                    let mut parts: Vec<Value> = blocks
                        .iter()
                        .map(|block| convert_input_block(block, true))
                        .collect();
                    if parts.is_empty() {
                        parts.push(json!({ "type": "text", "text": " " }));
                    }
                    parts
                }
            };
            vec![json!({ "type": "user_input", "content": content })]
        }
        Message::ToolResult(tr) => {
            let mut result: Vec<Value> = tr
                .content
                .iter()
                .map(|block| convert_input_block(block, false))
                .collect();
            if let Some(meter) = tr.meter.as_deref().filter(|m| !m.is_empty()) {
                result.push(json!({ "type": "text", "text": meter }));
            }
            let name = if tr.tool_name.is_empty() {
                "tool"
            } else {
                tr.tool_name.as_str()
            };
            vec![json!({
                "type": "function_result",
                "call_id": tr.tool_call_id,
                "name": name,
                "result": result,
                "is_error": tr.is_error,
            })]
        }
        Message::Assistant(assistant) => {
            if assistant.stop_reason == StopReason::Error {
                return Vec::new();
            }
            let mut steps = Vec::new();
            for block in &assistant.content {
                match block {
                    AssistantBlock::Thinking(t) => {
                        let mut step = Map::new();
                        step.insert("type".into(), json!("thought"));
                        if let Some(sig) = &t.thinking_signature {
                            step.insert("signature".into(), json!(sig));
                        }
                        if !t.thinking.is_empty() {
                            step.insert(
                                "summary".into(),
                                json!([{ "type": "text", "text": t.thinking }]),
                            );
                        }
                        steps.push(Value::Object(step));
                    }
                    AssistantBlock::Text(t) => {
                        steps.push(json!({
                            "type": "model_output",
                            "content": [{ "type": "text", "text": t.text }],
                        }));
                    }
                    AssistantBlock::ToolCall(tc) => {
                        steps.push(json!({
                            "type": "function_call",
                            "id": tc.id,
                            "name": tc.name,
                            "arguments": Value::Object(tc.arguments.clone()),
                        }));
                    }
                }
            }
            steps
        }
    }
}

/// Classifies an HTTP error from Google's Interactions per-user-quota endpoint
/// into a retry [`Class`] and optional provider-neutral [`Refusal`].
pub fn classify_http_error(
    status: u16,
    body: &str,
    model_id: &str,
) -> (Class, Option<Refusal>) {
    let lower = body.to_ascii_lowercase();

    // 429 daily AI Ultra per-model pool limit (OpenClaw plan-errors.ts).
    if status == 429 && lower.contains("reached today's ai ultra limit") {
        let pool = if model_id == "gemini-flash-lite-latest" {
            "gemini-3.5-flash-lite"
        } else {
            model_id
        };
        let reset = extract_resets_in(body);
        let message = match reset {
            Some(refreshes) => format!(
                "You've reached today's Google AI Ultra plan limit for {pool}. \
                 It refreshes in {refreshes}. Switch to another model until then."
            ),
            None => format!(
                "You've reached today's Google AI Ultra plan limit for {pool}. \
                 Switch to another model until the daily reset."
            ),
        };
        return (
            Class::Fatal,
            Some(Refusal::usage_limit(
                Some(status),
                None,
                body.to_owned(),
                message,
            )),
        );
    }

    // 402/403 not entitled to Google AI Ultra plan.
    if (status == 402 || status == 403)
        && (lower.contains("ai ultra") || lower.contains("one.google.com"))
    {
        return (
            Class::Fatal,
            Some(Refusal::restricted(
                Some(status),
                None,
                body.to_owned(),
                format!(
                    "This Google account has no eligible Google AI Ultra plan. \
                     Upgrade at {UPGRADE_URL}."
                ),
            )),
        );
    }

    classify_common_http_error(
        status,
        body,
        body,
        Some("Google rejected your sign-in token. Sign in to Google again."),
    )
}

fn extract_resets_in(text: &str) -> Option<String> {
    let needle = "refreshes in ";
    let lower = text.to_ascii_lowercase();
    let start = lower.find(needle)? + needle.len();
    let rest = &text[start..];
    let end = rest.find(['.', '\n', '"', '}']).unwrap_or(rest.len());
    let slice = rest[..end].trim();
    (!slice.is_empty()).then(|| slice.to_owned())
}

// ---------------------------------------------------------------------------
// SSE Stream Parser (strict AssistantEvent grammar)
// ---------------------------------------------------------------------------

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
    finished: bool,
    next_index: usize,
    tool_counter: usize,
    saw_tool_call: bool,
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
            finished: false,
            next_index: 0,
            tool_counter: 0,
            saw_tool_call: false,
            active: None,
            pending_signature: None,
            latest_usage: Usage::default(),
            decoder: JsonEvents::new(),
        }
    }

    /// Feeds raw HTTP response bytes and returns all resulting events.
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
        self.ensure_started(None, out);
        self.close_active(out);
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

    fn ensure_started(
        &mut self,
        response_id: Option<String>,
        out: &mut Vec<AssistantEvent>,
    ) {
        if !self.started {
            self.started = true;
            out.push(AssistantEvent::Start {
                model: self.model.clone(),
                response_id,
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
            } => {
                let (arguments, arguments_error) =
                    if let Some(partial_json) = partial_json {
                        match serde_json::from_str::<Value>(&partial_json) {
                        Ok(Value::Object(map)) => (map, None),
                        Ok(_) => (
                            Map::new(),
                            Some(
                                "Tool call arguments must be a JSON object."
                                    .to_owned(),
                            ),
                        ),
                        Err(error) => (
                            Map::new(),
                            Some(format!(
                                "Invalid tool call arguments JSON: {error}"
                            )),
                        ),
                    }
                    } else {
                        (initial_args.unwrap_or_default(), None)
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
        id: Option<String>,
        name: String,
        args: Option<Map<String, Value>>,
        out: &mut Vec<AssistantEvent>,
    ) {
        let index = self.alloc_index(out);
        self.tool_counter += 1;
        self.saw_tool_call = true;
        let id = id.unwrap_or_else(|| {
            format!("{name}_{}_{}", self.timestamp, self.tool_counter)
        });
        out.push(AssistantEvent::ToolCallStart {
            index,
            id: id.clone(),
            name: name.clone(),
        });
        self.active = Some(ActiveBlock::ToolCall {
            index,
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
        let response_id = event
            .get("interaction")
            .and_then(|i| i.get("id"))
            .or_else(|| event.get("id"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        self.ensure_started(response_id.clone(), out);

        // A new step cannot implicitly close a tool call. Incomplete
        // interactions still report Length so the runner can diagnose it.
        let open_call =
            matches!(self.active, Some(ActiveBlock::ToolCall { .. }));
        if event_type == "step.start" && open_call {
            return self.emit_error("Unfinished Google function call", out);
        }
        match event_type {
            "error" => {
                let msg = event
                    .get("error")
                    .and_then(|e| e.get("message"))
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
                        let Some(name) =
                            map_str(step, "name").filter(|s| !s.is_empty())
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
                        self.start_tool_call(
                            map_str(step, "id"),
                            name,
                            args,
                            out,
                        );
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
                    && matches!(
                        delta_type,
                        "text" | "thought" | "thought_summary" | "raw_thought"
                    )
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
                if let Some(usage) =
                    event.get("usage").and_then(Value::as_object)
                {
                    self.latest_usage = parse_usage(usage);
                }
                self.close_active(out);
            }
            "interaction.completed" | "interaction.complete" => {
                self.close_active(out);
                let interaction = event.get("interaction").unwrap_or(event);
                if let Some(usage) =
                    interaction.get("usage").and_then(Value::as_object)
                {
                    self.latest_usage = parse_usage(usage);
                }
                let status = interaction
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !status.eq_ignore_ascii_case("incomplete") {
                    if open_call {
                        return self.emit_error(
                            "Unfinished Google function call",
                            out,
                        );
                    }
                    if !(status.eq_ignore_ascii_case("completed")
                        || (status.eq_ignore_ascii_case("requires_action")
                            && self.saw_tool_call))
                    {
                        self.emit_error(
                            "Unexpected Google interaction status",
                            out,
                        );
                        return;
                    }
                }
                // A cut-off reply stays `Length` even with a tool call
                // in it, so the runner refuses its half-written arguments
                // instead of running them; only a whole reply becomes
                // `ToolUse`, as in the Responses stream.
                let reason = if status.eq_ignore_ascii_case("incomplete") {
                    DoneReason::Length
                } else if self.saw_tool_call {
                    DoneReason::ToolUse
                } else {
                    DoneReason::Stop
                };
                self.finished = true;
                out.push(AssistantEvent::Done {
                    reason,
                    usage: self.latest_usage.clone(),
                    response_id,
                });
            }
            _ => {}
        }
    }
}

impl SseParser for InteractionsParser {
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
        total_tokens,
        ..Usage::default()
    }
}

// ---------------------------------------------------------------------------
// Llm & LlmSession implementation
// ---------------------------------------------------------------------------

/// Google AI Ultra client implementing [`Llm`] over
/// `POST /v1beta/interactions:createPerUserQuota`.
#[derive(Debug, Clone)]
pub struct Google<D: Dialer = Tls> {
    auth: Arc<GoogleAuth<D>>,
    account: AccountId,
    last_refusal: Arc<Mutex<Option<Refusal>>>,
    http: http::Client<D>,
    sse_limits: SseLimits,
}

impl<D: Dialer> Google<D> {
    pub fn new(auth: GoogleAuth<D>, account: AccountId) -> Self {
        Self {
            http: http::Client::shared(
                auth.dialer.clone(),
                http::Limits::default(),
            ),
            sse_limits: SseLimits::default(),
            auth: Arc::new(auth),
            account,
            last_refusal: Arc::new(Mutex::new(None)),
        }
    }

    /// Start a new pool with these limits. Subsequent clones share it.
    pub fn with_limits(
        mut self,
        limits: http::Limits,
        sse_limits: SseLimits,
    ) -> Self {
        self.http = http::Client::shared(self.auth.dialer.clone(), limits);
        self.sse_limits = sse_limits;
        self
    }

    /// Last refusal received from Google (rate limit, entitlement, or
    /// revoked sign-in), if any.
    pub fn last_refusal(&self) -> Option<Refusal> {
        self.last_refusal.lock().expect("not poisoned").clone()
    }
}

impl<D: Dialer + Clone> Llm for Google<D> {
    fn supports_output_token_limit(&self) -> bool {
        true
    }

    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        let client = self.clone();
        let mut steps = Steps::default();
        SseLlmSession::open_tracked(
            settings,
            move |settings, transcript, timestamp, budget| {
                let client = client.clone();
                let body = steps.payload(settings, transcript);
                let model = settings.model.clone();
                let model_for_classify = model.clone();
                let turn = SseTurn::new(
                    model.clone(),
                    timestamp,
                    InteractionsParser::new(model, timestamp),
                    move |status, text| {
                        let (class, refusal) = classify_http_error(
                            status,
                            text,
                            &model_for_classify,
                        );
                        let message = format!(
                            "Google Interactions API error HTTP {status}: {text}"
                        );
                        (class, message, refusal)
                    },
                ).with_limits(client.sse_limits).with_budget(budget);
                drive_sse_with_client(
                    client.http.clone(),
                    client.last_refusal.clone(),
                    turn,
                    "Google Interactions",
                    move || async move {
                        let token = client
                            .auth
                            .access_token(&client.account)
                            .await
                            .map_err(|error| {
                                (
                                    error.to_string(),
                                    Class::Fatal,
                                    error.to_refusal(),
                                )
                            })?;
                        let base = client
                            .auth
                            .endpoints()
                            .api_base_url
                            .as_str()
                            .trim_end_matches('/');
                        let url = url::Url::parse(&format!(
                            "{base}/interactions:createPerUserQuota"
                        ))
                        .map_err(|_| {
                            (
                                "invalid Google Interactions API URL"
                                    .to_owned(),
                                Class::Fatal,
                                None,
                            )
                        })?;
                        Ok(body
                            .request(url)
                            .bearer(&token)
                            .header("Api-Revision", API_REVISION))
                    },
                )
            },
        )
    }
}

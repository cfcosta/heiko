//! Gemini Interactions API (`POST /v1beta/interactions:createPerUserQuota`)
//! streaming client implementing [`crate::llm::Llm`] and
//! [`crate::llm::LlmSession`] for Google AI Ultra plans.

use std::sync::{Arc, Mutex};

use futures_util::{
    FutureExt,
    StreamExt,
    future::BoxFuture,
    stream::{self, BoxStream},
};
use serde_json::{Map, Value, json};

use super::{AccountId, GoogleAuth};
use crate::{
    event::{AssistantEvent, DoneReason, ErrorReason},
    http::{self, Dialer, Request, Tls},
    llm::{EventStream, Llm, LlmError, LlmSession},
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
    responses::request::{ReasoningEffort, Settings},
    retry::Class,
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

/// Metadata for one model in Google's AI Ultra release catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanModel {
    pub id: &'static str,
    pub name: &'static str,
    pub context_window: u64,
    pub max_output: u64,
    pub reasoning: bool,
}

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

    let mut body = Map::new();
    body.insert("model".into(), json!(settings.model));
    body.insert("input".into(), Value::Array(input));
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

    Value::Object(body)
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
                        .map(|block| match block {
                            InputBlock::Text(t) => {
                                let text = if t.text.is_empty() {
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
                        })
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
            let result: Vec<Value> = tr
                .content
                .iter()
                .map(|block| match block {
                    InputBlock::Text(t) => {
                        json!({ "type": "text", "text": t.text })
                    }
                    InputBlock::Image(img) => json!({
                        "type": "image",
                        "mime_type": img.mime_type,
                        "data": img.data,
                    }),
                })
                .collect();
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

    if status == 401 {
        return (
            Class::Fatal,
            Some(Refusal::sign_in_again(
                "Google rejected your sign-in token. Sign in to Google again.",
            )),
        );
    }

    if status == 400
        && (lower.contains("token count exceeds")
            || lower.contains("context length")
            || lower.contains("exceeds the maximum number of tokens"))
    {
        return (Class::ContextOverflow, None);
    }

    if status == 429 || status >= 500 {
        return (Class::Retryable, None);
    }

    (Class::Fatal, None)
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
        partial_json: String,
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
    buffer: Vec<u8>,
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
            buffer: Vec::new(),
        }
    }

    /// Feeds raw HTTP response bytes and returns all resulting events.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<AssistantEvent> {
        if self.finished {
            return Vec::new();
        }
        self.buffer.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some((frame_end, delim_len)) =
            find_sse_delimiter(&self.buffer)
        {
            let frame_bytes = self.buffer[..frame_end].to_vec();
            self.buffer.drain(..frame_end + delim_len);
            let frame = String::from_utf8_lossy(&frame_bytes);
            self.handle_frame(&frame, &mut out);
            if self.finished {
                break;
            }
        }
        out
    }

    /// Flushes any trailing frame at EOF and guarantees a terminal event
    /// (`Done` or `Error`) if the stream ended prematurely.
    pub fn finish(&mut self) -> Vec<AssistantEvent> {
        if self.finished {
            return Vec::new();
        }
        let mut out = Vec::new();
        if !self.buffer.is_empty() {
            let tail = String::from_utf8_lossy(&self.buffer).into_owned();
            self.buffer.clear();
            if tail.contains('\n') || tail.starts_with("data:") {
                self.handle_frame(&tail, &mut out);
            }
        }
        if !self.finished {
            self.ensure_started(None, &mut out);
            self.close_active(&mut out);
            self.finished = true;
            out.push(AssistantEvent::Error {
                reason: ErrorReason::Error,
                message: "Google Interactions stream ended before completion"
                    .into(),
                usage: self.latest_usage.clone(),
                class: Class::Retryable,
            });
        }
        out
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
                let arguments = if !partial_json.trim().is_empty() {
                    serde_json::from_str::<Value>(&partial_json)
                        .ok()
                        .and_then(|v| v.as_object().cloned())
                        .or(initial_args)
                        .unwrap_or_default()
                } else {
                    initial_args.unwrap_or_default()
                };
                out.push(AssistantEvent::ToolCallEnd {
                    index,
                    tool_call: ToolCall {
                        id,
                        name,
                        arguments,
                    },
                });
            }
        }
    }

    fn start_text(&mut self, initial: &str, out: &mut Vec<AssistantEvent>) {
        self.close_active(out);
        let index = self.next_index;
        self.next_index += 1;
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
        self.close_active(out);
        let index = self.next_index;
        self.next_index += 1;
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
        name: Option<String>,
        args: Option<Map<String, Value>>,
        out: &mut Vec<AssistantEvent>,
    ) {
        self.close_active(out);
        let index = self.next_index;
        self.next_index += 1;
        self.tool_counter += 1;
        self.saw_tool_call = true;
        let name = name.unwrap_or_else(|| "tool".to_owned());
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
            partial_json: String::new(),
        });
    }

    fn handle_frame(&mut self, frame: &str, out: &mut Vec<AssistantEvent>) {
        let data: String = frame
            .lines()
            .filter_map(|line| {
                let line = line.trim_end_matches('\r');
                line.strip_prefix("data:").map(|rest| rest.trim_start())
            })
            .collect::<Vec<_>>()
            .join("\n");
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            return;
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else {
            self.ensure_started(None, out);
            self.close_active(out);
            self.finished = true;
            out.push(AssistantEvent::Error {
                reason: ErrorReason::Error,
                message: "malformed JSON in Google Interactions SSE frame"
                    .into(),
                usage: self.latest_usage.clone(),
                class: Class::Retryable,
            });
            return;
        };

        let event_type = event
            .get("event_type")
            .or_else(|| event.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let response_id = event
            .get("interaction")
            .and_then(|i| i.get("id"))
            .or_else(|| event.get("id"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        self.ensure_started(response_id.clone(), out);

        match event_type {
            "error" => {
                let msg = event
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Google Interactions stream failed")
                    .to_owned();
                self.close_active(out);
                self.finished = true;
                out.push(AssistantEvent::Error {
                    reason: ErrorReason::Error,
                    message: msg,
                    usage: self.latest_usage.clone(),
                    class: Class::Retryable,
                });
            }
            "step.start" => {
                let Some(step) = event.get("step").and_then(Value::as_object)
                else {
                    return;
                };
                match step.get("type").and_then(Value::as_str) {
                    Some("thought") => {
                        let sig = step
                            .get("signature")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned);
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
                        let id = step
                            .get("id")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned);
                        let name = step
                            .get("name")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned);
                        let args = step
                            .get("arguments")
                            .and_then(Value::as_object)
                            .cloned();
                        self.start_tool_call(id, name, args, out);
                    }
                    _ => {}
                }
            }
            "step.delta" => {
                let Some(delta) = event.get("delta").and_then(Value::as_object)
                else {
                    return;
                };
                let delta_type =
                    delta.get("type").and_then(Value::as_str).unwrap_or("");
                match delta_type {
                    "text" => {
                        let text = delta
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or("");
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
                            if let Some(ActiveBlock::Thinking {
                                signature,
                                ..
                            }) = &mut self.active
                            {
                                *signature = Some(sig.to_owned());
                            } else {
                                self.pending_signature = Some(sig.to_owned());
                            }
                        }
                    }
                    "arguments" | "arguments_delta" => {
                        let frag = delta
                            .get("arguments")
                            .or_else(|| delta.get("text"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if !matches!(
                            self.active,
                            Some(ActiveBlock::ToolCall { .. })
                        ) {
                            let id = delta
                                .get("id")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned);
                            let name = delta
                                .get("name")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned);
                            self.start_tool_call(id, name, None, out);
                        }
                        if let Some(ActiveBlock::ToolCall {
                            index,
                            partial_json,
                            ..
                        }) = &mut self.active
                            && !frag.is_empty()
                        {
                            partial_json.push_str(frag);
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
                            if let Some(ActiveBlock::Thinking {
                                signature,
                                ..
                            }) = &mut self.active
                            {
                                *signature = Some(sig.to_owned());
                            } else {
                                self.pending_signature = Some(sig.to_owned());
                            }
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
                let interaction = event.get("interaction").unwrap_or(&event);
                if let Some(usage) =
                    interaction.get("usage").and_then(Value::as_object)
                {
                    self.latest_usage = parse_usage(usage);
                }
                let status = interaction
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if status.eq_ignore_ascii_case("failed") {
                    self.finished = true;
                    out.push(AssistantEvent::Error {
                        reason: ErrorReason::Error,
                        message: "interaction completed with status: failed"
                            .into(),
                        usage: self.latest_usage.clone(),
                        class: Class::Retryable,
                    });
                    return;
                }
                let reason = if self.saw_tool_call {
                    DoneReason::ToolUse
                } else if status.eq_ignore_ascii_case("incomplete") {
                    DoneReason::Length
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

fn find_sse_delimiter(buf: &[u8]) -> Option<(usize, usize)> {
    let crlf = buf.windows(4).position(|w| w == b"\r\n\r\n");
    let lf = buf.windows(2).position(|w| w == b"\n\n");
    match (crlf, lf) {
        (Some(a), Some(b)) if a < b => Some((a, 4)),
        (Some(_), Some(b)) => Some((b, 2)),
        (Some(a), None) => Some((a, 4)),
        (None, Some(b)) => Some((b, 2)),
        (None, None) => None,
    }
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
}

impl<D: Dialer> Google<D> {
    pub fn new(auth: GoogleAuth<D>, account: AccountId) -> Self {
        Self {
            auth: Arc::new(auth),
            account,
            last_refusal: Arc::new(Mutex::new(None)),
        }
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
        let session = GoogleSession {
            client: self.clone(),
            settings,
        };
        async move { Ok(Box::new(session) as Box<dyn LlmSession>) }.boxed()
    }
}

struct GoogleSession<D: Dialer> {
    client: Google<D>,
    settings: Settings,
}

impl<D: Dialer + Clone> LlmSession for GoogleSession<D> {
    fn settings(&self) -> &Settings {
        &self.settings
    }

    fn set_reasoning(&mut self, effort: Option<ReasoningEffort>) {
        self.settings.reasoning = effort;
    }

    fn respond(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
    ) -> EventStream {
        let client = self.client.clone();
        let settings = self.settings.clone();
        let body = build_request_body(&settings, transcript);

        let stream_fut = async move {
            let model = settings.model.clone();
            let token = match client.auth.access_token(&client.account).await {
                Ok(token) => token,
                Err(error) => {
                    if let Some(refusal) = error.to_refusal() {
                        *client.last_refusal.lock().expect("not poisoned") =
                            Some(refusal);
                    }
                    return single_error_stream(
                        model,
                        timestamp,
                        error.to_string(),
                        Class::Fatal,
                    );
                }
            };

            let base = client
                .auth
                .endpoints()
                .api_base_url
                .as_str()
                .trim_end_matches('/');
            let Ok(url) = url::Url::parse(&format!(
                "{base}/interactions:createPerUserQuota"
            )) else {
                return single_error_stream(
                    model,
                    timestamp,
                    "invalid Google Interactions API URL".into(),
                    Class::Fatal,
                );
            };

            let req = Request::post_json(url, &body)
                .bearer(&token)
                .header("Api-Revision", API_REVISION);

            let mut streaming = match http::open(&client.auth.dialer, &req)
                .await
            {
                Ok(streaming) => streaming,
                Err(error) => {
                    return single_error_stream(
                        model,
                        timestamp,
                        format!("Google Interactions request failed: {error}"),
                        Class::Retryable,
                    );
                }
            };

            if !streaming.is_success() {
                let status = streaming.status;
                let mut err_body = Vec::new();
                while let Ok(Some(chunk)) = streaming.chunk().await {
                    err_body.extend_from_slice(&chunk);
                }
                let text = String::from_utf8_lossy(&err_body).into_owned();
                let (class, refusal) =
                    classify_http_error(status, &text, &model);
                if let Some(refusal) = refusal {
                    *client.last_refusal.lock().expect("not poisoned") =
                        Some(refusal);
                }
                return single_error_stream(
                    model,
                    timestamp,
                    format!(
                        "Google Interactions API error HTTP {status}: {text}"
                    ),
                    class,
                );
            }

            // Clear any stale refusal once a request succeeds.
            *client.last_refusal.lock().expect("not poisoned") = None;

            let parser = InteractionsParser::new(model, timestamp);
            let s = stream::unfold(
                (streaming, parser, Vec::<AssistantEvent>::new(), false),
                |(mut streaming, mut parser, mut queue, mut done)| async move {
                    loop {
                        if !queue.is_empty() {
                            let next = queue.remove(0);
                            return Some((
                                next,
                                (streaming, parser, queue, done),
                            ));
                        }
                        if done {
                            return None;
                        }
                        match streaming.chunk().await {
                            Ok(Some(chunk)) => {
                                queue = parser.feed(&chunk);
                            }
                            Ok(None) => {
                                queue = parser.finish();
                                done = true;
                            }
                            Err(error) => {
                                queue = parser.finish();
                                if queue.is_empty() {
                                    queue.push(AssistantEvent::Error {
                                        reason: ErrorReason::Error,
                                        message: format!(
                                            "Google Interactions stream read error: {error}"
                                        ),
                                        usage: Usage::default(),
                                        class: Class::Retryable,
                                    });
                                }
                                done = true;
                            }
                        }
                    }
                },
            );
            s.boxed()
        };

        stream::once(stream_fut).flatten().boxed()
    }
}

fn single_error_stream(
    model: String,
    timestamp: Timestamp,
    message: String,
    class: Class,
) -> BoxStream<'static, AssistantEvent> {
    stream::iter([
        AssistantEvent::Start {
            model,
            response_id: None,
            timestamp,
        },
        AssistantEvent::Error {
            reason: ErrorReason::Error,
            message,
            usage: Usage::default(),
            class,
        },
    ])
    .boxed()
}

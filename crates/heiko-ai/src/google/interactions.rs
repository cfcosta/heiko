//! Gemini Interactions API (`POST /v1beta/interactions:createPerUserQuota`)
//! streaming client implementing [`crate::llm::Llm`] and
//! [`crate::llm::LlmSession`] for Google AI Ultra plans.

use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use serde_json::{Map, Value, json};

use super::{AccountId, GoogleAuth};
use crate::{
    history::Revision,
    http::{self, Dialer, Tls},
    llm::{Llm, LlmError, LlmSession},
    message::{AssistantBlock, InputBlock, Message, StopReason, UserContent},
    refusal::Refusal,
    responses::{
        input::InputItems,
        request::{ReasoningEffort, Settings},
    },
    retry::Class,
    sse::{
        Payload,
        Source,
        SseLimits,
        SseLlmSession,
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

mod parser;
pub use parser::InteractionsParser;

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
                            .request(url, client.http.max_request_bytes())?
                            .bearer(&token)
                            .header("Api-Revision", API_REVISION))
                    },
                )
            },
        )
    }
}

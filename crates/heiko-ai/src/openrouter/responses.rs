//! OpenRouter Responses API (`POST /api/v1/responses`) streaming client
//! implementing [`crate::llm::Llm`] and [`crate::llm::LlmSession`].
//!
//! Reuses [`crate::responses::input::InputCache`],
//! [`crate::responses::request::fields_on`], and
//! [`crate::responses::stream::StreamProcessor`] over OpenRouter's stateless
//! OpenAI-compatible Responses SSE endpoint.

use std::sync::{Arc, Mutex};

use futures_util::{FutureExt, future::BoxFuture};
use serde_json::Value;

use super::{APP_REFERER, APP_TITLE, AccountId, OpenRouterAuth};
use crate::{
    event::AssistantEvent,
    http::{Dialer, Request, Tls},
    llm::{EventStream, Llm, LlmError, LlmSession},
    message::{Message, Timestamp},
    refusal::Refusal,
    responses::{
        input::InputCache,
        request::{ReasoningEffort, Settings, Wire, fields_on},
        stream::StreamProcessor,
    },
    retry::{Class, Recovery},
    sse::{SseDecoder, SseEvent, SseParser, SseTurn, drive_sse_turn},
};

/// Curated flagship coding models served via OpenRouter's Responses API.
pub const PLAN_MODELS: &[PlanModel] = &[
    PlanModel {
        id: "anthropic/claude-opus-4.6",
        name: "Claude Opus 4.6",
        context_window: 200_000,
        max_output: 32_768,
        reasoning: true,
    },
    PlanModel {
        id: "anthropic/claude-sonnet-4.6",
        name: "Claude Sonnet 4.6",
        context_window: 200_000,
        max_output: 64_000,
        reasoning: true,
    },
    PlanModel {
        id: "google/gemini-2.5-pro",
        name: "Gemini 2.5 Pro",
        context_window: 1_048_576,
        max_output: 65_536,
        reasoning: true,
    },
    PlanModel {
        id: "google/gemini-2.5-flash",
        name: "Gemini 2.5 Flash",
        context_window: 1_048_576,
        max_output: 65_536,
        reasoning: true,
    },
    PlanModel {
        id: "openai/gpt-5.4",
        name: "GPT-5.4",
        context_window: 400_000,
        max_output: 128_000,
        reasoning: true,
    },
    PlanModel {
        id: "deepseek/deepseek-r1",
        name: "DeepSeek R1",
        context_window: 163_840,
        max_output: 32_768,
        reasoning: true,
    },
    PlanModel {
        id: "qwen/qwen3-coder",
        name: "Qwen3 Coder",
        context_window: 262_144,
        max_output: 65_536,
        reasoning: false,
    },
];

/// Metadata for one curated OpenRouter model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanModel {
    pub id: &'static str,
    pub name: &'static str,
    pub context_window: u64,
    pub max_output: u64,
    pub reasoning: bool,
}

/// Builds the stateless JSON request body for `POST /api/v1/responses`.
pub fn build_request_body(
    settings: &Settings,
    transcript: &[Message],
) -> Value {
    let mut cache = InputCache::new();
    build_request_body_with_cache(settings, transcript, &mut cache)
}

fn build_request_body_with_cache(
    settings: &Settings,
    transcript: &[Message],
    cache: &mut InputCache,
) -> Value {
    let wire = Wire {
        reasoning_model: PLAN_MODELS
            .iter()
            .find(|m| m.id == settings.model)
            .is_none_or(|m| m.reasoning),
        service_tier: None,
        lite: false,
    };
    let mut fields = fields_on(settings, &wire);
    // OpenRouter's HTTP Responses endpoint is stateless and does not accept
    // WebSocket-only or OpenAI-internal fields.
    fields.remove("type");
    fields.remove("prompt_cache_key");
    fields.remove("client_metadata");
    fields.remove("service_tier");
    fields.insert("store".into(), Value::Bool(false));
    fields.insert("stream".into(), Value::Bool(true));

    let input: Vec<Value> = cache
        .input(transcript)
        .into_iter()
        .map(|v| (*v).clone())
        .collect();
    fields.insert("input".into(), Value::Array(input));
    Value::Object(fields)
}

/// Incremental SSE parser for OpenRouter's OpenAI-compatible Responses API
/// stream, delegating byte framing to [`SseDecoder`] and frame-to-
/// [`AssistantEvent`] grammar to [`StreamProcessor`].
pub struct SseResponsesParser {
    processor: StreamProcessor,
    decoder: SseDecoder,
}

impl SseResponsesParser {
    pub fn new(model: impl Into<String>, timestamp: Timestamp) -> Self {
        Self {
            processor: StreamProcessor::new(model.into(), timestamp),
            decoder: SseDecoder::new(),
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        for ev in self.decoder.push(bytes) {
            self.process_event(&ev, &mut out);
        }
        out
    }

    pub fn finish(&mut self) -> Vec<AssistantEvent> {
        self.finish_with_error(None)
    }

    pub fn finish_with_error(
        &mut self,
        transport_error: Option<&str>,
    ) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        if let Some(ev) = self.decoder.finish() {
            self.process_event(&ev, &mut out);
        }
        for mut ev in self.processor.close() {
            if let AssistantEvent::Error {
                ref mut message, ..
            } = ev
            {
                *message = match transport_error {
                    Some(err) => format!("OpenRouter stream error: {err}"),
                    None => {
                        "OpenRouter stream closed before response.completed"
                            .to_owned()
                    }
                };
            }
            out.push(ev);
        }
        out
    }

    fn process_event(&mut self, ev: &SseEvent, out: &mut Vec<AssistantEvent>) {
        let trimmed = ev.data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return;
        }
        let Ok(frame) = serde_json::from_str::<Value>(trimmed) else {
            return;
        };
        out.extend(self.processor.push(&frame));
    }
}

impl SseParser for SseResponsesParser {
    fn push(&mut self, bytes: &[u8]) -> Vec<AssistantEvent> {
        Self::push(self, bytes)
    }

    fn finish(&mut self) -> Vec<AssistantEvent> {
        Self::finish(self)
    }

    fn finish_with_error(&mut self, error: &str) -> Vec<AssistantEvent> {
        Self::finish_with_error(self, Some(error))
    }
}

/// Classifies a non-2xx HTTP response from OpenRouter into a retry [`Class`],
/// user-readable message, and optional [`Refusal`].
pub fn classify_http_error(
    status: u16,
    body: &str,
) -> (Class, String, Option<Refusal>) {
    let message = extract_error_message(body)
        .unwrap_or_else(|| format!("OpenRouter HTTP {status}"));
    let lower = message.to_ascii_lowercase();
    match status {
        401 => (
            Class::Fatal,
            message.clone(),
            Some(Refusal::new(
                Recovery::SignInAgain,
                Some(401),
                None,
                None,
                body.to_owned(),
                message,
            )),
        ),
        402 => (
            Class::Fatal,
            message.clone(),
            Some(Refusal::usage_limit(
                Some(402),
                Some("insufficient_credits".into()),
                body.to_owned(),
                message,
            )),
        ),
        429 => (
            Class::Retryable,
            message.clone(),
            Some(Refusal::new(
                Recovery::RetryLater,
                Some(429),
                Some("rate_limit".into()),
                None,
                body.to_owned(),
                message,
            )),
        ),
        400 if lower.contains("context")
            || lower.contains("token")
            || lower.contains("too long") =>
        {
            (Class::ContextOverflow, message, None)
        }
        500..=599 => (Class::Retryable, message, None),
        _ => (Class::Fatal, message, None),
    }
}

fn extract_error_message(body: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(body).ok()?;
    let msg = parsed
        .get("error")
        .and_then(|e| {
            e.get("message")
                .and_then(Value::as_str)
                .or_else(|| e.as_str())
        })
        .or_else(|| parsed.get("message").and_then(Value::as_str))?;
    (!msg.trim().is_empty()).then(|| msg.to_owned())
}

/// OpenRouter client implementing [`Llm`] over `POST /api/v1/responses`.
#[derive(Debug, Clone)]
pub struct OpenRouter<D: Dialer = Tls> {
    auth: Arc<OpenRouterAuth<D>>,
    account: AccountId,
    last_refusal: Arc<Mutex<Option<Refusal>>>,
}

impl<D: Dialer> OpenRouter<D> {
    pub fn new(auth: OpenRouterAuth<D>, account: AccountId) -> Self {
        Self {
            auth: Arc::new(auth),
            account,
            last_refusal: Arc::new(Mutex::new(None)),
        }
    }

    pub fn last_refusal(&self) -> Option<Refusal> {
        self.last_refusal.lock().expect("not poisoned").clone()
    }
}

impl<D: Dialer + Clone> Llm for OpenRouter<D> {
    fn supports_output_token_limit(&self) -> bool {
        true
    }

    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        let session = OpenRouterSession {
            client: self.clone(),
            settings,
            input_cache: InputCache::new(),
        };
        async move { Ok(Box::new(session) as Box<dyn LlmSession>) }.boxed()
    }
}

struct OpenRouterSession<D: Dialer> {
    client: OpenRouter<D>,
    settings: Settings,
    input_cache: InputCache,
}

impl<D: Dialer + Clone> LlmSession for OpenRouterSession<D> {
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
        let body = build_request_body_with_cache(
            &self.settings,
            transcript,
            &mut self.input_cache,
        );
        let model = self.settings.model.clone();
        let turn = SseTurn::new(
            model.clone(),
            timestamp,
            SseResponsesParser::new(model, timestamp),
            classify_http_error,
        );
        let dialer = client.auth.dialer.clone();
        let last_refusal = client.last_refusal.clone();

        drive_sse_turn(
            dialer,
            last_refusal,
            turn,
            "OpenRouter",
            move || async move {
                let api_key = client
                    .auth
                    .api_key(&client.account)
                    .await
                    .map_err(|error| {
                        (error.to_string(), Class::Fatal, error.to_refusal())
                    })?;
                let base = client
                    .auth
                    .endpoints()
                    .api_base_url
                    .as_str()
                    .trim_end_matches('/');
                let url = url::Url::parse(&format!("{base}/responses"))
                    .map_err(|_| {
                        (
                            "invalid OpenRouter Responses API URL".to_owned(),
                            Class::Fatal,
                            None,
                        )
                    })?;
                Ok(Request::post_json(url, &body)
                    .bearer(&api_key)
                    .header("HTTP-Referer", APP_REFERER)
                    .header("X-Title", APP_TITLE))
            },
        )
    }
}

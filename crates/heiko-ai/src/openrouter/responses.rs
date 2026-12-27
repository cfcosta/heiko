//! OpenRouter Responses API (`POST /api/v1/responses`) streaming client
//! implementing [`crate::llm::Llm`] and [`crate::llm::LlmSession`].
//!
//! Reuses [`crate::responses::input::InputCache`],
//! [`crate::responses::request::fields_on`], and
//! [`crate::responses::stream::StreamProcessor`] over OpenRouter's stateless
//! OpenAI-compatible Responses SSE endpoint.

use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use serde_json::Value;

use super::{AccountId, OpenRouterAuth, with_attribution};
use crate::{
    event::AssistantEvent,
    http::{self, Dialer, Tls},
    llm::{Llm, LlmError, LlmSession},
    message::{Message, Timestamp},
    refusal::Refusal,
    responses::{
        input::{InputCache, to_input},
        request::{Settings, Wire, fields_on},
        stream::StreamProcessor,
    },
    retry::{Class, Recovery},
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
        id: "openai/gpt-6.3-astra",
        name: "GPT-6.3 Astra",
        context_window: 1_050_000,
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

pub use crate::model::PlanModel;

/// Builds the stateless JSON request body for `POST /api/v1/responses`.
pub fn build_request_body(
    settings: &Settings,
    transcript: &[Message],
) -> Value {
    let mut fields = request_fields(settings);
    fields.insert("input".into(), Value::Array(to_input(transcript)));
    Value::Object(fields)
}

fn request_fields(settings: &Settings) -> serde_json::Map<String, Value> {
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

    fields
}

fn payload(
    settings: &Settings,
    transcript: Source<'_>,
    cache: &mut InputCache,
) -> Payload {
    let input = match transcript {
        Source::History(history) => cache.input_history(history),
        Source::Slice(messages) => cache.items(messages),
    };
    Payload {
        fields: request_fields(settings),
        input,
    }
}

/// Incremental SSE parser for OpenRouter's OpenAI-compatible Responses API
/// stream, delegating byte framing to the shared decoder and frame-to-
/// [`AssistantEvent`] grammar to [`StreamProcessor`].
pub struct SseResponsesParser {
    processor: StreamProcessor,
    decoder: JsonEvents,
}

impl SseResponsesParser {
    pub fn new(model: impl Into<String>, timestamp: Timestamp) -> Self {
        Self {
            processor: StreamProcessor::new(model.into(), timestamp),
            decoder: JsonEvents::new(),
        }
    }

    pub fn push(&mut self, mut bytes: &[u8]) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        while !self.processor.is_finished() {
            match self.decoder.next(&mut bytes) {
                Ok(Some(frame))
                    if frame.get("type").is_some_and(Value::is_string) =>
                {
                    out.extend(self.processor.push(&frame));
                }
                Ok(Some(_)) => out.extend(
                    self.processor.fail("Missing Responses event type"),
                ),
                Ok(None) => break,
                Err(reason) => out.extend(self.processor.fail(reason)),
            }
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
        match transport_error {
            Some(err) => self
                .processor
                .fail(format!("OpenRouter stream error: {err}")),
            None => self
                .processor
                .fail("OpenRouter stream closed before response.completed"),
        }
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
    let (class, refusal) =
        classify_common_http_error(status, body, &message, None);
    match status {
        402 if refusal.as_ref().is_none_or(|r| r.code.is_none()) => (
            Class::Fatal,
            message.clone(),
            Some(Refusal::usage_limit(
                Some(402),
                Some("insufficient_credits".into()),
                body.to_owned(),
                message,
            )),
        ),
        429 if class == Class::Retryable => (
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
        _ => (class, message, refusal),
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
    http: http::Client<D>,
    sse_limits: SseLimits,
}

impl<D: Dialer> OpenRouter<D> {
    pub fn new(auth: OpenRouterAuth<D>, account: AccountId) -> Self {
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
        let client = self.clone();
        let mut input_cache = InputCache::new();
        SseLlmSession::open_tracked(
            settings,
            move |settings, transcript, timestamp, budget| {
                let client = client.clone();
                let body = payload(settings, transcript, &mut input_cache);
                let model = settings.model.clone();
                let turn = SseTurn::new(
                    model.clone(),
                    timestamp,
                    SseResponsesParser::new(model, timestamp),
                    classify_http_error,
                )
                .with_limits(client.sse_limits)
                .with_budget(budget);
                drive_sse_with_client(
                    client.http.clone(),
                    client.last_refusal.clone(),
                    turn,
                    "OpenRouter",
                    move || async move {
                        let api_key = client
                            .auth
                            .api_key(&client.account)
                            .await
                            .map_err(|error| {
                                (
                                    error.to_string(),
                                    Class::Fatal,
                                    error.to_refusal(),
                                )
                            })?;
                        let url = client
                            .auth
                            .endpoints()
                            .api_url("responses")
                            .map_err(|_| {
                                (
                                    "invalid OpenRouter Responses API URL"
                                        .to_owned(),
                                    Class::Fatal,
                                    None,
                                )
                            })?;
                        Ok(with_attribution(body.request(url).bearer(&api_key)))
                    },
                )
            },
        )
    }
}

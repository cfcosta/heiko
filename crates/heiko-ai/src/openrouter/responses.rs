//! OpenRouter Responses API (`POST /api/v1/responses`) streaming client
//! implementing [`crate::llm::Llm`] and [`crate::llm::LlmSession`].
//!
//! Reuses [`crate::responses::input::InputCache`],
//! [`crate::responses::request::fields_on`], and
//! [`crate::responses::stream::StreamProcessor`] over OpenRouter's stateless
//! OpenAI-compatible Responses SSE endpoint.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use futures_util::{
    FutureExt,
    StreamExt,
    future::BoxFuture,
    stream::{self, BoxStream},
};
use serde_json::Value;

use super::{APP_REFERER, APP_TITLE, AccountId, OpenRouterAuth};
use crate::{
    event::{AssistantEvent, ErrorReason},
    http::{self, Dialer, Request, Tls},
    llm::{EventStream, Llm, LlmError, LlmSession},
    message::{Message, Timestamp, Usage},
    refusal::Refusal,
    responses::{
        input::InputCache,
        request::{ReasoningEffort, Settings, Wire, fields_on},
        stream::StreamProcessor,
    },
    retry::{Class, Recovery},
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
/// stream, delegating frame-to-[`AssistantEvent`] grammar to
/// [`StreamProcessor`].
pub struct SseResponsesParser {
    processor: StreamProcessor,
    buf: Vec<u8>,
}

impl SseResponsesParser {
    pub fn new(model: impl Into<String>, timestamp: Timestamp) -> Self {
        Self {
            processor: StreamProcessor::new(model.into(), timestamp),
            buf: Vec::new(),
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<AssistantEvent> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some((end, delim_len)) = find_sse_delimiter(&self.buf) {
            let block = self.buf[..end].to_vec();
            self.buf.drain(..end + delim_len);
            self.process_block(&block, &mut out);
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
        if !self.buf.is_empty() {
            let block = std::mem::take(&mut self.buf);
            self.process_block(&block, &mut out);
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

    fn process_block(&mut self, block: &[u8], out: &mut Vec<AssistantEvent>) {
        let text = String::from_utf8_lossy(block);
        let mut data_lines = Vec::new();
        for line in text.lines() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.starts_with(':') {
                // OpenRouter sends `: OPENROUTER PROCESSING` keepalive comments.
                continue;
            }
            if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
            }
        }
        if data_lines.is_empty() {
            return;
        }
        let payload = data_lines.join("\n");
        let trimmed = payload.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return;
        }
        let Ok(frame) = serde_json::from_str::<Value>(trimmed) else {
            return;
        };
        out.extend(self.processor.push(&frame));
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
        let settings = self.settings.clone();
        let body = build_request_body_with_cache(
            &settings,
            transcript,
            &mut self.input_cache,
        );

        let stream_fut = async move {
            *client.last_refusal.lock().expect("not poisoned") = None;
            let model = settings.model.clone();
            let api_key = match client.auth.api_key(&client.account).await {
                Ok(key) => key,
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
            let Ok(url) = url::Url::parse(&format!("{base}/responses")) else {
                return single_error_stream(
                    model,
                    timestamp,
                    "invalid OpenRouter Responses API URL".into(),
                    Class::Fatal,
                );
            };

            let req = Request::post_json(url, &body)
                .bearer(&api_key)
                .header("HTTP-Referer", APP_REFERER)
                .header("X-Title", APP_TITLE);

            let mut streaming = match http::open(&client.auth.dialer, &req)
                .await
            {
                Ok(streaming) => streaming,
                Err(error) => {
                    return single_error_stream(
                        model,
                        timestamp,
                        format!("OpenRouter request failed: {error}"),
                        Class::Retryable,
                    );
                }
            };

            if !streaming.is_success() {
                let status = streaming.status;
                let request_id = streaming.request_id().map(str::to_owned);
                let mut err_body = Vec::new();
                while let Ok(Some(chunk)) = streaming.chunk().await {
                    err_body.extend_from_slice(&chunk);
                }
                let text = String::from_utf8_lossy(&err_body).into_owned();
                let (class, message, mut refusal) =
                    classify_http_error(status, &text);
                if let Some(ref mut refusal) = refusal {
                    refusal.request_id = request_id;
                    *client.last_refusal.lock().expect("not poisoned") =
                        Some(refusal.clone());
                }
                return single_error_stream(model, timestamp, message, class);
            }

            let parser = SseResponsesParser::new(model, timestamp);
            let s = stream::unfold(
                (
                    streaming,
                    parser,
                    VecDeque::<AssistantEvent>::new(),
                    false,
                ),
                |(mut streaming, mut parser, mut pending, mut done)| async move {
                    loop {
                        if let Some(ev) = pending.pop_front() {
                            return Some((
                                ev,
                                (streaming, parser, pending, done),
                            ));
                        }
                        if done {
                            return None;
                        }
                        match streaming.chunk().await {
                            Ok(Some(chunk)) => {
                                pending.extend(parser.push(&chunk));
                            }
                            Ok(None) => {
                                done = true;
                                pending.extend(parser.finish());
                            }
                            Err(err) => {
                                done = true;
                                pending.extend(
                                    parser.finish_with_error(Some(
                                        &err.to_string(),
                                    )),
                                );
                            }
                        }
                    }
                },
            );
            Box::pin(s) as BoxStream<'static, AssistantEvent>
        };

        stream_fut.flatten_stream().boxed()
    }
}

fn single_error_stream(
    model: String,
    timestamp: Timestamp,
    message: String,
    class: Class,
) -> BoxStream<'static, AssistantEvent> {
    let events = vec![
        AssistantEvent::Start {
            model,
            timestamp,
            response_id: None,
        },
        AssistantEvent::Error {
            reason: ErrorReason::Error,
            message,
            usage: Usage::default(),
            class,
        },
    ];
    stream::iter(events).boxed()
}

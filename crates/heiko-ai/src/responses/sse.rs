//! Decode a Responses endpoint's JSON events over SSE.

use serde_json::Value;

use super::stream::StreamProcessor;
use crate::{
    event::AssistantEvent,
    message::{Timestamp, Usage},
    refusal::Refusal,
    sse::{JsonEvents, SseParser},
};

#[derive(Clone, Copy)]
enum Provider {
    OpenRouter,
    OpenAi,
}

impl Provider {
    fn name(self) -> &'static str {
        match self {
            Self::OpenRouter => "OpenRouter",
            Self::OpenAi => "OpenAI",
        }
    }

    // OpenRouter reports the customer's total in USD credits. Its
    // upstream cost breakdown can differ, especially with BYOK.
    // https://openrouter.ai/docs/cookbook/administration/usage-accounting
    fn charge(self, raw: &Value, usage: &mut Usage) {
        if matches!(self, Self::OpenRouter)
            && let Some(amount) = raw.get("cost").and_then(Value::as_f64)
            && amount.is_finite()
            && amount >= 0.0
        {
            usage.cost.total = amount;
        }
    }
}

/// Incremental SSE parser for an OpenAI-compatible Responses API
/// stream, delegating byte framing to the shared decoder and frame-to-
/// [`AssistantEvent`] grammar to [`StreamProcessor`].
pub struct SseResponsesParser {
    processor: StreamProcessor,
    decoder: JsonEvents,
    provider: Provider,
    refusal: Option<Refusal>,
}

impl SseResponsesParser {
    pub fn new(model: impl Into<String>, timestamp: Timestamp) -> Self {
        Self::for_provider(Provider::OpenRouter, model.into(), timestamp)
    }

    pub(crate) fn openai(model: String, timestamp: Timestamp) -> Self {
        Self::for_provider(Provider::OpenAi, model, timestamp)
    }

    fn for_provider(
        provider: Provider,
        model: String,
        timestamp: Timestamp,
    ) -> Self {
        Self {
            provider,
            refusal: None,
            processor: StreamProcessor::new(model, timestamp),
            decoder: JsonEvents::new(),
        }
    }

    #[inline]
    pub fn push(&mut self, mut bytes: &[u8]) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        while !self.processor.is_finished() {
            match self.decoder.next(&mut bytes) {
                Ok(Some(frame))
                    if frame.get("type").is_some_and(Value::is_string) =>
                {
                    out.extend(self.processor.push(&frame));
                    if self.processor.is_finished() {
                        if let Some(
                            AssistantEvent::Done { usage, .. }
                            | AssistantEvent::Error { usage, .. },
                        ) = out.last_mut()
                            && let Some(raw) =
                                super::stream::frame_usage(&frame)
                        {
                            self.provider.charge(raw, usage);
                        }
                        if matches!(
                            out.last(),
                            Some(AssistantEvent::Error { .. })
                        ) {
                            self.refusal = Refusal::from_frame(&frame);
                        }
                    }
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
                .fail(format!("{} stream error: {err}", self.provider.name())),
            None => self.processor.fail(format!(
                "{} stream closed before response.completed",
                self.provider.name()
            )),
        }
    }
}

impl SseParser for SseResponsesParser {
    fn accepted(&self) -> bool {
        self.processor.accepted()
    }

    fn error_code(&self) -> Option<&str> {
        self.processor.error_code()
    }

    fn http_error_usage(&self, usage: &Value) -> Usage {
        let mut reported = super::stream::parse_usage(usage);
        self.provider.charge(usage, &mut reported);
        reported
    }

    fn take_refusal(&mut self) -> Option<Refusal> {
        self.refusal.take()
    }

    #[inline]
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

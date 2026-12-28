//! Envelope shared by Responses and Interactions. The protocol decides
//! which frames carry evidence and when authoritative blocks are complete.

use serde_json::Value;

use super::{AssistantEvent, Class, DoneReason, ErrorReason, Timestamp, Usage};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Phase {
    #[default]
    Opening,
    Streaming,
    Finished,
}

impl Phase {
    pub(crate) fn finish(&mut self) -> bool {
        std::mem::replace(self, Self::Finished) != Self::Finished
    }

    /// HTTP rejection is only possible before the body stream starts.
    pub(crate) fn reject(&mut self) -> bool {
        *self == Self::Opening && self.finish()
    }
}

/// A concrete bill takes priority over a placeholder. Prefer the nested
/// snapshot when both contain counters. A malformed field is still
/// evidence for the HTTP refusal classifier.
pub(crate) fn reported_usage<'a>(
    frame: &'a Value,
    nested: Option<&'a Value>,
) -> Option<&'a Value> {
    [frame.get("usage"), nested.and_then(|v| v.get("usage"))]
        .into_iter()
        .flatten()
        .filter(|v| !v.is_null())
        .max_by_key(|v| match v.as_object() {
            Some(fields) if !fields.is_empty() => 2,
            Some(_) => 1,
            None => 0,
        })
}

#[derive(Debug, Default)]
pub(crate) struct Response {
    pub model: String,
    pub id: Option<String>,
    pub usage: Usage,
    pub error_code: Option<String>,
    pub accepted: bool,
    timestamp: Timestamp,
    phase: Phase,
    next: usize,
}

impl Response {
    pub fn new(model: String, timestamp: Timestamp) -> Self {
        Self {
            model,
            timestamp,
            ..Self::default()
        }
    }

    pub fn finished(&self) -> bool {
        self.phase == Phase::Finished
    }

    pub fn bind(
        &mut self,
        id: Option<&Value>,
        reference: Option<&Value>,
    ) -> Result<(), &'static str> {
        let result =
            crate::wire_json::bind_generation(&mut self.id, id, reference);
        self.accepted |= self.id.is_some();
        result
    }

    /// Snapshots replace earlier totals. Even an empty usage object
    /// acknowledges a generation, but it cannot erase earlier charges.
    pub fn report(
        &mut self,
        frame: &Value,
        nested: Option<&Value>,
        parse: impl FnOnce(&Value) -> Usage,
    ) {
        if let Some(report) = reported_usage(frame, nested)
            && let Some(fields) = report.as_object()
        {
            self.accepted = true;
            if !fields.is_empty() {
                self.usage = parse(report);
            }
        }
    }

    pub fn start(&mut self, out: &mut Vec<AssistantEvent>) {
        if self.phase == Phase::Opening {
            self.phase = Phase::Streaming;
            out.push(AssistantEvent::Start {
                model: self.model.clone(),
                response_id: self.id.clone(),
                timestamp: self.timestamp,
            });
        }
    }

    pub fn block(&mut self) -> usize {
        self.accepted = true;
        let index = self.next;
        self.next += 1;
        index
    }

    pub fn fail(
        &mut self,
        message: impl Into<String>,
        class: Class,
        out: &mut Vec<AssistantEvent>,
    ) {
        self.start(out);
        if self.phase.finish() {
            out.push(AssistantEvent::Error {
                reason: ErrorReason::Error,
                message: message.into(),
                usage: self.usage.clone(),
                class: if self.accepted { Class::Fatal } else { class },
            });
        }
    }

    /// A truncated reply always keeps Length, even with completed calls.
    pub fn done(
        &mut self,
        reason: DoneReason,
        has_calls: bool,
        out: &mut Vec<AssistantEvent>,
    ) {
        self.start(out);
        if self.phase.finish() {
            let reason = if reason == DoneReason::Stop && has_calls {
                DoneReason::ToolUse
            } else {
                reason
            };
            out.push(AssistantEvent::Done {
                reason,
                usage: self.usage.clone(),
                response_id: self.id.clone(),
            });
        }
    }
}

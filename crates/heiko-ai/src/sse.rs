//! Shared sans-IO SSE framing, HTTP SSE turn state machine, and async
//! transport adapter for streaming HTTP providers (Google Interactions,
//! OpenRouter Responses, etc.).

mod driver;
mod session;

use std::time::Duration;

pub(crate) use driver::Reservation;
pub use driver::{drive_sse_turn, drive_sse_with_client};
use serde_json::Value;
pub use session::SseLlmSession;
pub(crate) use session::{Payload, Source};
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

use crate::{
    event::{AssistantEvent, ErrorReason},
    message::{Timestamp, Usage},
    refusal::{Refusal, is_context_overflow},
    retry::{AttemptBudget, Class, Delivery, Recovery},
};

/// One decoded Server-Sent Events block (`event:` optional, `data:` joined
/// with `\n`). Comment-only blocks (such as OpenRouter's
/// `: OPENROUTER PROCESSING`) are skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
    pub id: Option<String>,
}

/// Output of a frame-bounded [`SseDecoder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseFrame {
    Event(SseEvent),
    /// A line or event exceeded the configured `max_frame` byte limit and was
    /// dropped.
    TooLarge,
}

/// Incremental, allocation-light WHATWG SSE decoder invariant to arbitrary
/// byte chunking. Handles `\n`, `\r\n`, and bare `\r` line endings, `event:`,
/// `data:`, `id:` (`Last-Event-ID`), `retry:` (milliseconds), comments, and an
/// optional maximum frame byte size.
#[derive(Debug, Default)]
pub struct SseDecoder {
    last_id: Option<String>,
    retry: Option<Duration>,
    max_frame: Option<usize>,
    after_cr: bool,
    saw_line: bool,
    line: Vec<u8>,
    skipping: bool,
    data: String,
    event: String,
    too_large: bool,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a decoder pre-seeded with `last_id` and a per-frame byte limit
    /// `max_frame`.
    pub fn with_limit(last_id: Option<String>, max_frame: usize) -> Self {
        Self {
            last_id,
            max_frame: Some(max_frame),
            ..Self::default()
        }
    }

    /// Last `id:` field seen (or the initial `last_id`).
    pub fn last_id(&self) -> Option<&str> {
        self.last_id.as_deref()
    }

    /// Last valid `retry:` duration sent by the server, if any.
    pub fn retry(&self) -> Option<Duration> {
        self.retry
    }

    /// Feeds raw bytes and returns every complete [`SseEvent`] (dropping
    /// oversized frames when a limit is configured).
    #[inline]
    pub fn push(&mut self, mut bytes: &[u8]) -> Vec<SseEvent> {
        let mut events = Vec::new();
        while let Ok(Some(frame)) = self.next_frame(&mut bytes, false) {
            if let SseFrame::Event(event) = frame {
                events.push(event);
            }
        }
        events
    }

    /// Feeds raw bytes, reporting an overflow once at the end of its block.
    pub fn push_frames(&mut self, mut bytes: &[u8]) -> Vec<SseFrame> {
        let mut frames = Vec::new();
        while let Ok(Some(frame)) = self.next_frame(&mut bytes, false) {
            frames.push(frame);
        }
        frames
    }

    /// Legacy opt-in flush for feeds without a trailing blank line.
    /// Inference never calls this, even on a clean EOF.
    pub fn finish(&mut self) -> Option<SseEvent> {
        if std::mem::take(&mut self.skipping) {
            self.too_large = true;
        } else if !self.line.is_empty() {
            let line = std::mem::take(&mut self.line);
            self.process_line(&String::from_utf8_lossy(&line));
        }
        match self.dispatch()? {
            SseFrame::Event(event) => Some(event),
            SseFrame::TooLarge => None,
        }
    }

    // One event at a time so a terminal can stop parsing a large HTTP chunk.
    // Feed readers recover at a blank line. Inference fails immediately,
    // including when the peer never sends another line ending.
    #[inline]
    fn next_frame(
        &mut self,
        bytes: &mut &[u8],
        strict: bool,
    ) -> Result<Option<SseFrame>, &'static str> {
        while !bytes.is_empty() {
            if std::mem::take(&mut self.after_cr) && bytes[0] == b'\n' {
                *bytes = &bytes[1..];
                continue;
            }
            // Borrow complete lines. Only a line spanning chunks needs
            // the scratch buffer. Check the limit before extending it.
            // A scalar scan costs less than setting up a vector search
            // for a fragment shorter than a single SIMD register.
            let end = if bytes.len() < 16 {
                bytes.iter().position(|b| matches!(b, b'\r' | b'\n'))
            } else {
                memchr::memchr2(b'\r', b'\n', bytes)
            }
            .unwrap_or(bytes.len());
            let (part, rest) = bytes.split_at(end);
            if self
                .max_frame
                .is_some_and(|max| self.line.len() + part.len() > max)
            {
                if strict {
                    return Err("SSE event exceeded the byte limit");
                }
                self.line.clear();
                self.skipping = true;
            }
            let Some((&separator, tail)) = rest.split_first() else {
                *bytes = &[];
                if !self.skipping {
                    if let [byte] = part {
                        self.line.push(*byte);
                    } else {
                        self.line.extend_from_slice(part);
                    }
                }
                return Ok(None);
            };
            *bytes = tail;
            self.after_cr = separator == b'\r';
            if std::mem::take(&mut self.skipping) {
                self.too_large = true;
                self.saw_line = true;
            } else if self.line.is_empty() && part.is_empty() {
                self.saw_line = true;
                if let Some(frame) = self.dispatch() {
                    return Ok(Some(frame));
                }
            } else if self.line.is_empty() {
                self.process_bytes(part, strict)?;
            } else {
                let mut line = std::mem::take(&mut self.line);
                line.extend_from_slice(part);
                self.process_bytes(&line, strict)?;
                line.clear();
                self.line = line;
            }
            if strict && self.too_large {
                return Err("SSE event exceeded the byte limit");
            }
        }
        Ok(None)
    }

    fn process_bytes(
        &mut self,
        bytes: &[u8],
        strict: bool,
    ) -> Result<(), &'static str> {
        match std::str::from_utf8(bytes) {
            Ok(line) => self.process_line(line),
            Err(_) if strict => return Err("Invalid UTF-8 in SSE stream"),
            Err(_) => self.process_line(&String::from_utf8_lossy(bytes)),
        }
        Ok(())
    }

    fn process_line(&mut self, line: &str) {
        let line = if std::mem::replace(&mut self.saw_line, true) {
            line
        } else {
            line.strip_prefix('\u{feff}').unwrap_or(line)
        };
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => {
                (field, value.strip_prefix(' ').unwrap_or(value))
            }
            None => (line, ""),
        };
        match field {
            "event" => value.clone_into(&mut self.event),
            "data" => {
                if self
                    .max_frame
                    .is_some_and(|max| self.data.len() + value.len() + 1 > max)
                {
                    self.too_large = true;
                } else {
                    self.data.reserve(value.len() + 1);
                    self.data.push_str(value);
                    self.data.push('\n');
                }
            }
            "id" if !value.contains('\0') => {
                self.last_id = Some(value.to_owned());
            }
            "retry"
                if !value.is_empty()
                    && value.bytes().all(|b| b.is_ascii_digit()) =>
            {
                if let Ok(millis) = value.parse::<u64>() {
                    self.retry = Some(Duration::from_millis(millis));
                }
            }
            _ => {}
        }
    }

    fn dispatch(&mut self) -> Option<SseFrame> {
        let mut data = std::mem::take(&mut self.data);
        let event = std::mem::take(&mut self.event);
        if std::mem::take(&mut self.too_large) {
            return Some(SseFrame::TooLarge);
        }
        data.pop()?;
        Some(SseFrame::Event(SseEvent {
            event: (!event.is_empty()).then_some(event),
            data,
            id: self.last_id.clone(),
        }))
    }
}

/// Inference records must be delimited, bounded JSON objects. Keep this
/// separate from long-lived feeds, where a dropped event can be resumed.
pub(crate) struct JsonEvents(SseDecoder);

impl JsonEvents {
    pub(crate) fn new() -> Self {
        Self(SseDecoder::with_limit(None, 16 * 1024 * 1024))
    }

    #[inline]
    pub(crate) fn next(
        &mut self,
        bytes: &mut &[u8],
    ) -> Result<Option<Value>, &'static str> {
        while let Some(frame) = self.0.next_frame(bytes, true)? {
            let SseFrame::Event(event) = frame else {
                return Err("SSE event exceeded the byte limit");
            };
            let data = event.data.trim();
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            let frame = crate::wire_json::parse(data)
                .map_err(|_| "Malformed JSON in SSE event")?;
            if !frame.is_object() {
                return Err("Expected an SSE event object");
            }
            return Ok(Some(frame));
        }
        Ok(None)
    }
}

/// Provider-specific SSE byte-to-[`AssistantEvent`] parser plugged into
/// [`SseTurn`].
pub trait SseParser: Send + 'static {
    /// An acknowledgement can arrive without a public event or id.
    fn accepted(&self) -> bool {
        false
    }

    /// Provider diagnostics from an in-band failure on a 2xx stream.
    fn error_code(&self) -> Option<&str> {
        None
    }

    fn take_refusal(&mut self) -> Option<Refusal> {
        None
    }

    fn push(&mut self, bytes: &[u8]) -> Vec<AssistantEvent>;
    fn finish(&mut self) -> Vec<AssistantEvent>;
    fn finish_with_error(&mut self, error: &str) -> Vec<AssistantEvent>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnEvent {
    PreOpenFail,
    HttpError,
    Chunk,
    Terminal,
}

#[derive(Default)]
struct TurnPhases;

#[state_machine(
    initial = "State::opening()",
    state(derive(Debug, Clone, Copy, PartialEq, Eq))
)]
impl TurnPhases {
    #[state]
    fn opening(context: &mut bool, event: &TurnEvent) -> Outcome<State> {
        *context = true;
        match event {
            TurnEvent::PreOpenFail
            | TurnEvent::HttpError
            | TurnEvent::Terminal => Transition(State::finished()),
            TurnEvent::Chunk => Transition(State::streaming()),
        }
    }

    #[state]
    fn streaming(context: &mut bool, event: &TurnEvent) -> Outcome<State> {
        match event {
            TurnEvent::Chunk => {
                *context = true;
                Handled
            }
            TurnEvent::Terminal => {
                *context = true;
                Transition(State::finished())
            }
            TurnEvent::PreOpenFail | TurnEvent::HttpError => Handled,
        }
    }

    #[state]
    fn finished() -> Outcome<State> {
        Handled
    }
}

/// Limits on the whole inference response, including comments and
/// unknown events. Time spent consuming emitted events is excluded.
#[derive(Debug, Clone, Copy)]
pub struct SseLimits {
    pub max_turn_bytes: usize,
    pub first_event_timeout: Duration,
    pub progress_timeout: Duration,
}

impl Default for SseLimits {
    fn default() -> Self {
        Self {
            max_turn_bytes: 64 * 1024 * 1024,
            first_event_timeout: Duration::from_secs(120),
            progress_timeout: Duration::from_secs(120),
        }
    }
}

/// Pure sans-IO `statig` state machine for one HTTP SSE turn.
///
/// Models `Opening -> Streaming -> Finished` explicitly, guaranteeing valid
/// [`AssistantEvent`] grammar (`Start`, content events, exactly one terminal
/// `Done`/`Error`) across auth failures, dial failures, non-2xx HTTP errors,
/// arbitrary SSE byte chunking, premature EOF, and mid-stream transport
/// errors. Once `Finished`, all further inputs are no-ops.
pub struct SseTurn<P, F> {
    model: String,
    timestamp: Timestamp,
    parser: P,
    classify: F,
    phase: StateMachine<TurnPhases>,
    reservation: Option<Reservation>,
    limits: SseLimits,
    received: usize,
}

impl<P, F> SseTurn<P, F>
where
    P: SseParser,
    F: Fn(u16, &str) -> (Class, String, Option<Refusal>),
{
    pub fn new(
        model: impl Into<String>,
        timestamp: Timestamp,
        parser: P,
        classify: F,
    ) -> Self {
        Self {
            model: model.into(),
            timestamp,
            parser,
            classify,
            phase: TurnPhases.state_machine(),
            reservation: None,
            limits: SseLimits::default(),
            received: 0,
        }
    }

    pub fn with_limits(mut self, limits: SseLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Share the caller's retry budget and record transport metadata.
    pub fn with_budget(self, budget: &AttemptBudget) -> Self {
        self.with_reservation(Reservation::Pending(budget.clone()))
    }

    pub(crate) fn with_reservation(mut self, reservation: Reservation) -> Self {
        self.reservation = Some(reservation);
        self
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.phase.state(), State::Finished {})
    }

    fn step(&mut self, event: TurnEvent) -> bool {
        let mut accepted = false;
        self.phase.handle_with_context(&event, &mut accepted);
        accepted
    }

    /// Fails the turn before HTTP open (e.g. missing credentials or bad URL).
    pub fn fail_before_open(
        &mut self,
        message: String,
        class: Class,
        refusal: Option<Refusal>,
    ) -> (Vec<AssistantEvent>, Option<Refusal>) {
        if !self.step(TurnEvent::PreOpenFail) {
            return (Vec::new(), None);
        }
        (self.single_error_events(message, class), refusal)
    }

    /// Classifies a non-2xx HTTP response, attaching `request_id` to any
    /// produced [`Refusal`].
    pub fn http_error(
        &mut self,
        status: u16,
        request_id: Option<String>,
        body: &str,
    ) -> (Vec<AssistantEvent>, Option<Refusal>) {
        if !self.step(TurnEvent::HttpError) {
            return (Vec::new(), None);
        }
        let (mut class, message, mut refusal) = (self.classify)(status, body);
        // A provider error code describes the cause. The status still
        // constrains what can safely be sent again, even with Retry-After.
        let permitted = match class {
            Class::Retryable => matches!(status, 408 | 429 | 503),
            Class::ContextOverflow => matches!(status, 400 | 413),
            Class::Fatal => true,
        };
        if !permitted {
            class = Class::Fatal;
            refusal = refusal.filter(|r| r.class() == Class::Fatal);
        }
        if let Some(ref mut r) = refusal
            && r.request_id.is_none()
        {
            r.request_id = request_id;
        }
        (self.single_error_events(message, class), refusal)
    }

    /// Feeds one response body chunk into the SSE parser.
    pub fn chunk(&mut self, bytes: &[u8]) -> Vec<AssistantEvent> {
        if !self.step(TurnEvent::Chunk) {
            return Vec::new();
        }
        // Respect the terminal even if unrelated trailing bytes in the
        // same network read would otherwise exceed the budget.
        let n = bytes
            .len()
            .min(self.limits.max_turn_bytes.saturating_sub(self.received));
        self.received += n;
        let mut events = self.parser.push(&bytes[..n]);
        if events.iter().any(is_terminal) {
            self.step(TurnEvent::Terminal);
        } else if n < bytes.len() {
            events.extend(
                self.transport_error("SSE turn exceeded the byte limit"),
            );
        }
        events
    }

    /// Signals clean EOF on the HTTP body.
    pub fn eof(&mut self) -> Vec<AssistantEvent> {
        if !self.step(TurnEvent::Terminal) {
            return Vec::new();
        }
        self.parser.finish()
    }

    /// Signals a mid-stream transport read error.
    pub fn transport_error(&mut self, error: &str) -> Vec<AssistantEvent> {
        if !self.step(TurnEvent::Terminal) {
            return Vec::new();
        }
        self.parser.finish_with_error(error)
    }

    fn single_error_events(
        &self,
        message: String,
        class: Class,
    ) -> Vec<AssistantEvent> {
        vec![
            AssistantEvent::Start {
                model: self.model.clone(),
                timestamp: self.timestamp,
                response_id: None,
            },
            AssistantEvent::Error {
                reason: ErrorReason::Error,
                message,
                usage: Usage::default(),
                class,
            },
        ]
    }
}

fn is_terminal(ev: &AssistantEvent) -> bool {
    matches!(
        ev,
        AssistantEvent::Done { .. } | AssistantEvent::Error { .. }
    )
}

/// This applies to an inference POST, never to an upgrade or a dial.
/// A proxy can return 502 or 504 after the origin has processed the
/// request. A generic 500 provides no stronger evidence. Only a refusal
/// allows another send (RFC 9110 sections 9.2.2 and 15.6).
fn post_delivery(status: u16) -> Delivery {
    match status {
        400..=499 | 503 => Delivery::Rejected,
        _ => Delivery::Ambiguous,
    }
}

/// A typed denial takes precedence over a transient status or wording
/// that resembles an overflow. Only fall back to overflow text for
/// request-size failures. Authentication failures never cause replays.
pub fn classify_common_http_error(
    status: u16,
    body: &str,
    message: &str,
    sign_in_message: Option<&str>,
) -> (Class, Option<Refusal>) {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let error = parsed
        .as_ref()
        .map(|value| value.get("error").unwrap_or(value));
    let field = |name: &str| error.and_then(|e| e.get(name)?.as_str());
    let code = field("code");
    let kind = field("type");
    let recovery = match status {
        401 => Some(Recovery::SignInAgain),
        403 => Some(Recovery::Restricted),
        402 => Some(Recovery::UsageLimit),
        _ => [code, kind]
            .into_iter()
            .flatten()
            .find_map(|value| match value {
                "insufficient_quota"
                | "insufficient_credits"
                | "billing_hard_limit_reached" => Some(Recovery::UsageLimit),
                "invalid_api_key" | "authentication_error" => {
                    Some(Recovery::SignInAgain)
                }
                "billing_not_active"
                | "account_deactivated"
                | "permission_error" => Some(Recovery::Restricted),
                code => Recovery::of_code(code)
                    .filter(|r| *r != Recovery::RetryLater),
            }),
    };
    if let Some(recovery) = recovery {
        let reason = if recovery == Recovery::SignInAgain {
            sign_in_message.unwrap_or(message)
        } else {
            message
        };
        return (
            Class::Fatal,
            Some(Refusal::new(
                recovery,
                Some(status),
                code.or(kind).map(str::to_owned),
                None,
                body.to_owned(),
                reason,
            )),
        );
    }
    match status {
        400 | 413
            if crate::retry::is_context_overflow(code)
                || is_context_overflow(message)
                || is_context_overflow(body) =>
        {
            (Class::ContextOverflow, None)
        }
        408 | 429 | 503 => (Class::Retryable, None),
        _ => (Class::Fatal, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inference_fails_on_excess_bytes_even_before_a_delimiter() {
        for raw in [
            b"data: 1234567".as_slice(),
            b"data: 1234\ndata: 5678\ndata: 90\n",
        ] {
            let mut events = JsonEvents(SseDecoder::with_limit(None, 12));
            assert!(events.next(&mut &raw[..raw.len() - 1]).unwrap().is_none());
            assert!(events.next(&mut &raw[raw.len() - 1..]).is_err());
        }
    }
}

//! Shared sans-IO SSE framing, HTTP SSE turn state machine, and async
//! transport adapter for streaming HTTP providers (Google Interactions,
//! OpenRouter Responses, etc.).

mod deadline;
mod driver;
mod rejection;
mod session;

use std::time::Duration;

pub(crate) use driver::Reservation;
pub use driver::{drive_sse_turn, drive_sse_with_client};
pub use rejection::classify_common_http_error;
use serde_json::Value;
pub use session::SseLlmSession;
pub(crate) use session::{BuildError, Endpoint, Payload, Source};

use crate::{
    event::{AssistantEvent, Grammar, response::Phase},
    message::{Timestamp, Usage},
    refusal::Refusal,
    retry::{AttemptBudget, Class},
};

/// Result of credential lookup and serialization before an SSE request is sent.
pub type Prepared =
    Result<crate::http::Request, (String, Class, Option<Refusal>)>;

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
    // Keep this and JsonEvents::next inline together. On fragmented
    // streams most calls just extend a partial line and return None.
    #[inline(always)]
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

    #[inline(always)]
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

    /// A status carried inside an error event, distinct from HTTP headers.
    fn error_status(&self) -> Option<u16> {
        None
    }

    /// Decode a usage object reported on a non-success HTTP response.
    /// Even providers with no decoder block replay when usage is present.
    fn http_error_usage(&self, _usage: &Value) -> Usage {
        Usage::default()
    }

    fn take_refusal(&mut self) -> Option<Refusal> {
        None
    }

    fn push(&mut self, bytes: &[u8]) -> Vec<AssistantEvent>;
    fn finish(&mut self) -> Vec<AssistantEvent>;
    fn finish_with_error(&mut self, error: &str) -> Vec<AssistantEvent>;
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

/// State machine for one HTTP SSE turn, independent of I/O.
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
    grammar: Grammar,
    reservation: Option<Reservation>,
    limits: SseLimits,
    received: Option<usize>,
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
            grammar: Grammar::default(),
            reservation: None,
            limits: SseLimits::default(),
            received: None,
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
        self.grammar.phase == Phase::Finished
    }

    fn fresh(&self) -> bool {
        self.received.is_none() && self.grammar.phase == Phase::Opening
    }

    /// Fails the turn before HTTP open (e.g. missing credentials or bad URL).
    pub fn fail_before_open(
        &mut self,
        message: String,
        class: Class,
        refusal: Option<Refusal>,
    ) -> (Vec<AssistantEvent>, Option<Refusal>) {
        if !self.fresh() {
            return (Vec::new(), None);
        }
        self.failed((message, class, refusal).into())
    }

    fn failed(
        &mut self,
        failure: rejection::Failure,
    ) -> (Vec<AssistantEvent>, Option<Refusal>) {
        let mut events = Vec::with_capacity(2);
        self.push_error(
            &mut events,
            failure.message,
            failure.class,
            failure.usage,
        );
        (events, failure.refusal)
    }

    /// Feeds one response body chunk into the SSE parser.
    pub fn chunk(&mut self, bytes: &[u8]) -> Vec<AssistantEvent> {
        if self.is_finished() {
            return Vec::new();
        }
        // Respect the terminal even if unrelated trailing bytes in the
        // same network read would otherwise exceed the budget.
        let received = self.received.get_or_insert(0);
        let n = bytes
            .len()
            .min(self.limits.max_turn_bytes.saturating_sub(*received));
        *received += n;
        let mut events = self.parser.push(&bytes[..n]);
        self.check_batch(&mut events, false);
        if n < bytes.len() && !self.is_finished() {
            events.extend(
                self.transport_error("SSE turn exceeded the byte limit"),
            );
        }
        events
    }

    /// Signals clean EOF on the HTTP body.
    pub fn eof(&mut self) -> Vec<AssistantEvent> {
        self.finish(SseParser::finish)
    }

    /// Signals a mid-stream transport read error.
    pub fn transport_error(&mut self, error: &str) -> Vec<AssistantEvent> {
        self.finish(|parser| parser.finish_with_error(error))
    }

    fn finish(
        &mut self,
        close: impl FnOnce(&mut P) -> Vec<AssistantEvent>,
    ) -> Vec<AssistantEvent> {
        if self.is_finished() {
            return Vec::new();
        }
        let mut events = close(&mut self.parser);
        self.check_batch(&mut events, true);
        events
    }

    // The parser is an extension point. Only a valid prefix can be
    // published or affect transport recovery, even within a single read.
    fn check_batch(&mut self, events: &mut Vec<AssistantEvent>, last: bool) {
        for (i, event) in events.iter().enumerate() {
            if let Err(error) = self.grammar.check(event) {
                let usage = match event {
                    AssistantEvent::Done { usage, .. }
                    | AssistantEvent::Error { usage, .. } => usage.clone(),
                    _ => Usage::default(),
                };
                events.truncate(i);
                self.push_error(events, error.to_string(), Class::Fatal, usage);
                return;
            }
            if self.is_finished() {
                events.truncate(i + 1);
                return;
            }
        }
        if last {
            self.push_error(
                events,
                "SSE parser stopped without a terminal event".into(),
                Class::Fatal,
                Usage::default(),
            );
        }
    }

    fn push_error(
        &mut self,
        events: &mut Vec<AssistantEvent>,
        message: String,
        class: Class,
        usage: Usage,
    ) {
        let [start, error] = AssistantEvent::failure(
            std::mem::take(&mut self.model),
            self.timestamp,
            class,
            message,
            usage,
        );
        if self.grammar.phase == Phase::Opening {
            events.push(start);
        }
        events.push(error);
        self.grammar.phase.finish();
    }
}

fn is_terminal(ev: &AssistantEvent) -> bool {
    matches!(
        ev,
        AssistantEvent::Done { .. } | AssistantEvent::Error { .. }
    )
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

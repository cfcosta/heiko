//! Shared sans-IO SSE framing, HTTP SSE turn state machine, and async
//! transport adapter for streaming HTTP providers (Google Interactions,
//! OpenRouter Responses, etc.).

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::{
    FutureExt,
    StreamExt,
    future::BoxFuture,
    stream::{self, BoxStream},
};
use serde_json::Value;
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

use crate::{
    event::{AssistantEvent, ErrorReason},
    http::{self, Dialer, Request},
    llm::{EventStream, LlmError, LlmSession},
    message::{Message, Timestamp, Usage},
    refusal::{Refusal, is_context_overflow},
    responses::request::{ReasoningEffort, Settings},
    retry::{
        AttemptBudget,
        Class,
        Delivery,
        Recovery,
        TransportKind,
        parse_retry_after,
    },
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
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        self.push_frames(bytes)
            .into_iter()
            .filter_map(|frame| match frame {
                SseFrame::Event(ev) => Some(ev),
                SseFrame::TooLarge => None,
            })
            .collect()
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
    fn next_frame(
        &mut self,
        bytes: &mut &[u8],
        strict: bool,
    ) -> Result<Option<SseFrame>, &'static str> {
        while let Some((&byte, rest)) = bytes.split_first() {
            *bytes = rest;
            if std::mem::take(&mut self.after_cr) && byte == b'\n' {
                continue;
            }
            if byte == b'\n' || byte == b'\r' {
                self.after_cr = byte == b'\r';
                if std::mem::take(&mut self.skipping) {
                    self.too_large = true;
                    self.saw_line = true;
                } else if self.line.is_empty() {
                    self.saw_line = true;
                    if let Some(frame) = self.dispatch() {
                        return Ok(Some(frame));
                    }
                } else {
                    let mut line = std::mem::take(&mut self.line);
                    if strict {
                        self.process_line(
                            std::str::from_utf8(&line)
                                .map_err(|_| "Invalid UTF-8 in SSE stream")?,
                        );
                    } else {
                        self.process_line(&String::from_utf8_lossy(&line));
                    }
                    line.clear();
                    self.line = line;
                }
            } else if !self.skipping {
                if self.max_frame.is_some_and(|max| self.line.len() >= max) {
                    self.line.clear();
                    self.skipping = true;
                } else {
                    self.line.push(byte);
                }
            }
            if strict && (self.skipping || self.too_large) {
                return Err("SSE event exceeded the byte limit");
            }
        }
        Ok(None)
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
            let frame: Value = serde_json::from_str(data)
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
    budget: Option<AttemptBudget>,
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
            budget: None,
        }
    }

    pub(crate) fn with_budget(mut self, budget: &AttemptBudget) -> Self {
        self.budget = Some(budget.clone());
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
        let (class, message, mut refusal) = (self.classify)(status, body);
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
        let events = self.parser.push(bytes);
        if events.iter().any(is_terminal) {
            self.step(TurnEvent::Terminal);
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

/// Async transport adapter that drives [`SseTurn`] over `http::open`.
///
/// Clears `last_refusal` at the start of every turn, records any refusal from
/// `prepare` or a non-2xx HTTP response, and streams events via `VecDeque`.
pub fn drive_sse_turn<D, P, F, Prep, PrepFut>(
    dialer: D,
    last_refusal: Arc<Mutex<Option<Refusal>>>,
    mut turn: SseTurn<P, F>,
    provider_name: &'static str,
    prepare: Prep,
) -> EventStream
where
    D: Dialer + 'static,
    P: SseParser,
    F: Fn(u16, &str) -> (Class, String, Option<Refusal>) + Send + 'static,
    Prep: FnOnce() -> PrepFut + Send + 'static,
    PrepFut: std::future::Future<
            Output = Result<Request, (String, Class, Option<Refusal>)>,
        > + Send
        + 'static,
{
    let fut = async move {
        let budget = turn.budget.take().unwrap_or_default();
        budget.current(|attempt| attempt.transport = Some(TransportKind::Http));
        *last_refusal.lock().expect("not poisoned") = None;

        let req = match prepare().await {
            Ok(req) => req,
            Err((message, class, refusal)) => {
                budget.current(|attempt| {
                    attempt.delivery = Delivery::Rejected;
                    if let Some(refusal) = &refusal {
                        attempt.refusal(refusal);
                    }
                    attempt.class = Some(class);
                });
                let (events, refusal) =
                    turn.fail_before_open(message, class, refusal);
                if let Some(r) = refusal {
                    *last_refusal.lock().expect("not poisoned") = Some(r);
                }
                return stream::iter(events).boxed();
            }
        };

        let mut streaming =
            match http::open_tracked(&dialer, &req, Some(&budget)).await {
                Ok(streaming) => streaming,
                Err(error) => {
                    let class = budget.current(|attempt| {
                        let class = if attempt.delivery == Delivery::Dispatched
                        {
                            attempt.delivery = Delivery::Ambiguous;
                            Class::Fatal
                        } else {
                            attempt.delivery = Delivery::Rejected;
                            match error.kind() {
                                std::io::ErrorKind::InvalidInput
                                | std::io::ErrorKind::InvalidData => {
                                    Class::Fatal
                                }
                                _ => Class::Retryable,
                            }
                        };
                        attempt.class = Some(class);
                        class
                    });
                    let (events, _) = turn.fail_before_open(
                        format!("{provider_name} request failed: {error}"),
                        class,
                        None,
                    );
                    return stream::iter(events).boxed();
                }
            };

        budget.current(|attempt| {
            attempt.request_id = streaming.request_id().map(str::to_owned);
            attempt.status = Some(streaming.status);
            attempt.retry_after = streaming
                .headers
                .iter()
                .filter_map(|(name, value)| parse_retry_after(name, value))
                .max();
        });

        if !streaming.is_success() {
            let status = streaming.status;
            let request_id = streaming.request_id().map(str::to_owned);
            let mut err_body = Vec::new();
            while let Ok(Some(chunk)) = streaming.chunk().await {
                err_body.extend_from_slice(&chunk);
            }
            let text = String::from_utf8_lossy(&err_body).into_owned();
            let (events, refusal) = turn.http_error(status, request_id, &text);
            budget.current(|attempt| {
                attempt.delivery = Delivery::Rejected;
                if let Some(refusal) = &refusal {
                    attempt.refusal(refusal);
                }
                if let Some(AssistantEvent::Error { class, .. }) = events.last()
                {
                    attempt.class = Some(*class);
                }
            });
            if let Some(r) = refusal {
                *last_refusal.lock().expect("not poisoned") = Some(r);
            }
            return stream::iter(events).boxed();
        }

        let s = stream::unfold(
            (streaming, turn, VecDeque::<AssistantEvent>::new()),
            |(mut streaming, mut turn, mut pending)| async move {
                loop {
                    if let Some(ev) = pending.pop_front() {
                        return Some((ev, (streaming, turn, pending)));
                    }
                    if turn.is_finished() {
                        return None;
                    }
                    match streaming.chunk().await {
                        Ok(Some(chunk)) => {
                            pending.extend(turn.chunk(&chunk));
                        }
                        Ok(None) => {
                            pending.extend(turn.eof());
                        }
                        Err(err) => {
                            pending
                                .extend(turn.transport_error(&err.to_string()));
                        }
                    }
                }
            },
        );
        let mut accepted = false;
        let s = s.inspect(move |event| match event {
            AssistantEvent::Done { .. } => {
                budget.current(|attempt| attempt.delivery = Delivery::Completed)
            }
            AssistantEvent::Error { class, .. } => budget.current(|attempt| {
                attempt.class = Some(*class);
                attempt.delivery = if accepted {
                    Delivery::Accepted
                } else if *class == Class::Fatal {
                    Delivery::Ambiguous
                } else {
                    Delivery::Rejected
                };
            }),
            AssistantEvent::Start {
                response_id: None, ..
            } => {}
            _ if !accepted => {
                accepted = true;
                budget.current(|attempt| attempt.delivery = Delivery::Accepted);
            }
            _ => {}
        });
        Box::pin(s) as BoxStream<'static, AssistantEvent>
    };

    fut.flatten_stream().boxed()
}

/// Shared [`LlmSession`] adapter for stateless HTTP SSE providers.
///
/// Holds [`Settings`] (handling [`LlmSession::settings`] and
/// [`LlmSession::set_reasoning`]) and delegates each turn to a caller-supplied
/// closure.
pub struct SseLlmSession<F> {
    settings: Settings,
    respond: F,
    invoke: fn(
        &mut F,
        &Settings,
        &[Message],
        Timestamp,
        &AttemptBudget,
    ) -> EventStream,
}

impl<F> SseLlmSession<F>
where
    F: FnMut(&Settings, &[Message], Timestamp) -> EventStream + Send + 'static,
{
    pub fn new(settings: Settings, respond: F) -> Self {
        Self {
            settings,
            respond,
            invoke: |f, settings, input, now, _| f(settings, input, now),
        }
    }

    pub fn open_future(
        settings: Settings,
        respond: F,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        let session = Self::new(settings, respond);
        async move { Ok(Box::new(session) as Box<dyn LlmSession>) }.boxed()
    }
}

impl<F> SseLlmSession<F>
where
    F: FnMut(&Settings, &[Message], Timestamp, &AttemptBudget) -> EventStream
        + Send
        + 'static,
{
    pub(crate) fn open_tracked(
        settings: Settings,
        respond: F,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        let session = Self {
            settings,
            respond,
            invoke: |f, settings, input, now, budget| {
                f(settings, input, now, budget)
            },
        };
        async move { Ok(Box::new(session) as Box<dyn LlmSession>) }.boxed()
    }
}

impl<F: Send + 'static> LlmSession for SseLlmSession<F> {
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
        self.respond_with(transcript, timestamp, &AttemptBudget::default())
    }

    fn respond_with(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> EventStream {
        (self.invoke)(
            &mut self.respond,
            &self.settings,
            transcript,
            timestamp,
            budget,
        )
    }
}

/// Shared HTTP error classification for SSE LLM providers (`401` sign-in,
/// `400`/`413` context overflow, `429` / `5xx` retryable, else fatal).
///
/// Callers handle provider-specific status codes (e.g. billing/entitlement
/// errors) before delegating to this fallback.
pub fn classify_common_http_error(
    status: u16,
    body: &str,
    message: &str,
    sign_in_message: Option<&str>,
) -> (Class, Option<Refusal>) {
    match status {
        401 => (
            Class::Fatal,
            Some(Refusal::new(
                Recovery::SignInAgain,
                Some(401),
                None,
                None,
                body.to_owned(),
                sign_in_message.unwrap_or(message).to_owned(),
            )),
        ),
        400 | 413
            if is_context_overflow(message) || is_context_overflow(body) =>
        {
            (Class::ContextOverflow, None)
        }
        429 | 500..=599 => (Class::Retryable, None),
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

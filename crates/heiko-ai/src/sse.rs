//! Shared sans-IO SSE framing, HTTP SSE turn state machine, and async
//! transport adapter for streaming HTTP providers (Google Interactions,
//! OpenRouter Responses, etc.).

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
    retry::{Class, Recovery},
};

/// One decoded Server-Sent Events block (`event:` optional, `data:` joined
/// with `\n`). Comment-only blocks (such as OpenRouter's
/// `: OPENROUTER PROCESSING`) are skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

/// Incremental, allocation-light SSE block decoder invariant to arbitrary byte
/// chunking.
#[derive(Debug, Default)]
pub struct SseDecoder {
    buf: Vec<u8>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds raw bytes and returns every complete [`SseEvent`] delimited by
    /// `\r\n\r\n` or `\n\n`.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some((end, delim_len)) = find_sse_delimiter(&self.buf) {
            if let Some(ev) = parse_block(&self.buf[..end]) {
                out.push(ev);
            }
            self.buf.drain(..end + delim_len);
        }
        out
    }

    /// Flushes any trailing unterminated block at EOF.
    pub fn finish(&mut self) -> Option<SseEvent> {
        if self.buf.is_empty() {
            return None;
        }
        let tail = std::mem::take(&mut self.buf);
        parse_block(&tail)
    }
}

/// Where the first event ends: at the first blank line, whatever ends
/// the line before it and the blank line itself (LF or CRLF, mixed as
/// the spec allows). Returns the end of the event's block and the length
/// of the line ends that close it.
fn find_sse_delimiter(buf: &[u8]) -> Option<(usize, usize)> {
    let mut at = 0;
    while let Some(lf) = buf[at..].iter().position(|&b| b == b'\n') {
        let end = at + lf;
        // The line end the block's last line has: `\r\n` or `\n`.
        let start = if end > 0 && buf[end - 1] == b'\r' {
            end - 1
        } else {
            end
        };
        // A blank line right after it.
        match &buf[end + 1..] {
            [b'\n', ..] => return Some((start, end + 2 - start)),
            [b'\r', b'\n', ..] => return Some((start, end + 3 - start)),
            _ => {}
        }
        at = end + 1;
    }
    None
}

fn parse_block(block: &[u8]) -> Option<SseEvent> {
    let text = String::from_utf8_lossy(block);
    let mut event = None;
    let mut data_lines = Vec::new();
    for line in text.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with(':') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                event = Some(trimmed.to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if data_lines.is_empty() {
        return None;
    }
    Some(SseEvent {
        event,
        data: data_lines.join("\n"),
    })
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
        }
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
        *last_refusal.lock().expect("not poisoned") = None;

        let req = match prepare().await {
            Ok(req) => req,
            Err((message, class, refusal)) => {
                let (events, refusal) =
                    turn.fail_before_open(message, class, refusal);
                if let Some(r) = refusal {
                    *last_refusal.lock().expect("not poisoned") = Some(r);
                }
                return stream::iter(events).boxed();
            }
        };

        let mut streaming = match http::open(&dialer, &req).await {
            Ok(streaming) => streaming,
            Err(error) => {
                let (events, _) = turn.fail_before_open(
                    format!("{provider_name} request failed: {error}"),
                    Class::Retryable,
                    None,
                );
                return stream::iter(events).boxed();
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
            let (events, refusal) = turn.http_error(status, request_id, &text);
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
}

impl<F> SseLlmSession<F>
where
    F: FnMut(&Settings, &[Message], Timestamp) -> EventStream + Send + 'static,
{
    pub fn new(settings: Settings, respond: F) -> Self {
        Self { settings, respond }
    }

    pub fn open_future(
        settings: Settings,
        respond: F,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        let session = Self::new(settings, respond);
        async move { Ok(Box::new(session) as Box<dyn LlmSession>) }.boxed()
    }
}

impl<F> LlmSession for SseLlmSession<F>
where
    F: FnMut(&Settings, &[Message], Timestamp) -> EventStream + Send + 'static,
{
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
        (self.respond)(&self.settings, transcript, timestamp)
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

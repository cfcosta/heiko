//! `ScriptedModel`: a deterministic [`heiko_ai::llm::Llm`], ported from pi's
//! faux provider (`packages/ai/src/providers/faux.ts`), OpenAI-subset only.
//!
//! ```
//! use serde_json::json;
//! use heiko_scripted::ScriptedModel;
//!
//! let llm = ScriptedModel::new()
//!     .turn(|t| t.thinking("...").tool_call("search", json!({"q": "tokio"})))
//!     .turn(|t| t.text("Found it.").usage(1200, 80));
//! ```
//!
//! - **Shared script queue.** `ScriptedModel` clones share their script and
//!   their recording (`Arc` inside). Every [`heiko_ai::llm::Llm::open`] call
//!   returns a new session, but every session opened from the same model
//!   (or from a clone of it) draws its turns from the *same* queue, in the
//!   order `respond` is called. Two runs sharing one `ScriptedModel`
//!   therefore interleave their draws from one script; give each run its
//!   own `ScriptedModel` to keep their scripts independent.
//! - **Output ceiling simulation.** This fake accepts and records
//!   `Settings::max_output_tokens`, so its provider capability is true.
//!   It does not truncate scripted output to enforce the ceiling.
//! - **Recording.** Every request (`settings` plus the transcript it was
//!   asked to answer) is recorded in [`ScriptedModel::requests`], in call
//!   order, whichever session made the call.
//! - **Exhaustion.** Once the queue is empty, `respond` still answers: the
//!   stream is `Start` then `Error` with a message that says the script is
//!   exhausted. It never hangs. [`ScriptedModel::assert_exhausted`] and
//!   [`ScriptedModel::remaining`] let a test check the script was fully
//!   used.
//! - **Errors.** [`TurnBuilder::error`] scripts a failed turn (for example
//!   `rate_limit_exceeded` or `context_length_exceeded`);
//!   [`TurnBuilder::dropped`] scripts a connection dropped mid-stream, whose
//!   terminal event's message is exactly `"connection lost"`;
//!   [`TurnBuilder::fails_before_start`] scripts a connection that never
//!   got going. All three still open with `Start`, so the stream keeps the
//!   grammar in `heiko_ai::event`: `Start` then exactly one terminal event.
//! - **Cache simulation.** Like pi's faux provider, each session tracks the
//!   serialized text of the transcript it last answered. The next request
//!   on that session reports `cache_read` for the common prefix with that
//!   text and `cache_write` for the rest, and `input` is the turn's prompt
//!   tokens minus `cache_read`. A session's first request has no prefix to
//!   share, so it reports `cache_read: 0` and pays full `cache_write`. This
//!   is per session, not global: a fresh session (a fresh `open` call)
//!   starts with no cached prefix even if other sessions of the same
//!   `ScriptedModel` have already answered requests.
//! - **Streaming.** A turn's text, thinking and tool-call-argument content
//!   is split into a few deltas, deterministically (no randomness), so a
//!   test can rely on exact event sequences.
//! - **Delay.** [`TurnBuilder::delay`] makes the stream sleep once, with
//!   `tokio::time::sleep`, before its first event. Under
//!   `heiko_testing::block_on`'s paused clock this costs no real time, so a test
//!   can assert on cancellation and timing without waiting.
//!   [`TurnBuilder::stall`] sleeps mid-way through a block instead, so a
//!   test can act while the response streams.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use futures_util::{FutureExt, StreamExt, future, stream};
use heiko_ai::{
    event::{AssistantEvent, DoneReason, ErrorReason},
    llm::{EventStream, Llm, LlmError, LlmSession},
    message::{
        AssistantBlock,
        InputBlock,
        Message,
        StopReason,
        TextContent,
        ThinkingContent,
        Timestamp,
        ToolCall,
        ToolResultMessage,
        Usage,
        UsageCost,
        UserContent,
    },
    responses::request::Settings,
    retry::{Class, Failure, classify},
};
use serde_json::Value;

/// The message on the terminal `Error` event of a [`TurnBuilder::dropped`]
/// turn.
pub const DROPPED_MESSAGE: &str = "connection lost";

/// The message on the terminal `Error` event of a
/// [`TurnBuilder::fails_before_start`] turn.
pub const FAILS_BEFORE_START_MESSAGE: &str =
    "connection failed before the response could start";

/// The message on the terminal `Error` event a request gets when the
/// script has no turn left for it.
pub const EXHAUSTED_MESSAGE: &str = "ScriptedModel: script exhausted; no scripted turn is left for this request";

/// One request `ScriptedModel` received: the settings a session was opened
/// with, and the transcript it was asked to answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub settings: Settings,
    pub transcript: Vec<Message>,
}

type Factory = Box<dyn FnOnce(&[Message]) -> ResolvedTurn + Send>;

enum Turn {
    Static(ResolvedTurn),
    Dynamic(Factory),
}

/// What one request resolves to, before it is turned into events.
struct ResolvedTurn {
    blocks: Vec<AssistantBlock>,
    terminal: Terminal,
    /// Overrides the turn's `(input, output)` token estimate. `cache_read`
    /// and `cache_write` are always computed from the transcript, and
    /// layered on top of this (see the module docs' "Cache simulation").
    usage: Option<(u64, u64)>,
    /// The turn's cost in USD, reported as `usage.cost`.
    cost: f64,
    delay: Option<Duration>,
    stall: Option<Stall>,
}

enum Terminal {
    Done(DoneReason),
    Error(ErrorReason, String, Class),
}

impl From<StopReason> for Terminal {
    fn from(reason: StopReason) -> Self {
        match reason {
            StopReason::Stop => Self::Done(DoneReason::Stop),
            StopReason::Length => Self::Done(DoneReason::Length),
            StopReason::ToolUse => Self::Done(DoneReason::ToolUse),
            StopReason::Error => {
                Self::Error(ErrorReason::Error, String::new(), Class::Fatal)
            }
            StopReason::Aborted => {
                Self::Error(ErrorReason::Aborted, String::new(), Class::Fatal)
            }
        }
    }
}

/// A sleep mid-way through block `block`: after its first delta.
#[derive(Clone, Copy)]
struct Stall {
    block: usize,
    for_: Duration,
}

#[derive(Default)]
struct Inner {
    turns: VecDeque<Turn>,
    requests: Vec<Request>,
    /// The settings of every session that warmed up, in order.
    warm_ups: Vec<Settings>,
}

/// A deterministic [`Llm`], scripted turn by turn. See the module docs.
#[derive(Clone, Default)]
pub struct ScriptedModel {
    inner: Arc<Mutex<Inner>>,
    tool_call_ids: Arc<AtomicU64>,
}

impl ScriptedModel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one scripted turn, built with a [`TurnBuilder`].
    pub fn turn(self, build: impl FnOnce(TurnBuilder) -> TurnBuilder) -> Self {
        let builder = TurnBuilder::new(self.tool_call_ids.clone());
        let turn = build(builder).build();
        self.lock().turns.push_back(Turn::Static(turn));
        self
    }

    /// Builds one turn when the next session responds. The factory sees
    /// that session's transcript and shares the model's tool call IDs.
    pub fn turn_for(
        self,
        factory: impl FnOnce(&[Message], TurnBuilder) -> TurnBuilder
        + Send
        + 'static,
    ) -> Self {
        let ids = self.tool_call_ids.clone();
        let turn = Turn::Dynamic(Box::new(move |transcript| {
            factory(transcript, TurnBuilder::new(ids)).build()
        }));
        self.lock().turns.push_back(turn);
        self
    }

    /// Every request received so far, in order.
    pub fn requests(&self) -> Vec<Request> {
        self.lock().requests.clone()
    }

    /// The settings of every session that warmed up, in order. A warm-up
    /// draws no scripted turn and costs nothing.
    pub fn warm_ups(&self) -> Vec<Settings> {
        self.lock().warm_ups.clone()
    }

    /// How many scripted turns have not been drawn yet.
    pub fn remaining(&self) -> usize {
        self.lock().turns.len()
    }

    /// Panics unless every scripted turn was drawn.
    pub fn assert_exhausted(&self) {
        let remaining = self.remaining();
        assert_eq!(
            remaining, 0,
            "ScriptedModel: {remaining} scripted turn(s) were never used"
        );
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn resolve(
        &self,
        settings: &Settings,
        transcript: &[Message],
    ) -> (String, ResolvedTurn) {
        let request = Request {
            settings: settings.clone(),
            transcript: transcript.to_vec(),
        };
        // Concurrent sessions draw in recording order. A factory may
        // inspect the recording or script more turns on the same model.
        let (index, turn) = {
            let mut inner = self.lock();
            let index = inner.requests.len();
            inner.requests.push(request);
            (index, inner.turns.pop_front())
        };
        let resolved = match turn {
            Some(Turn::Static(turn)) => turn,
            Some(Turn::Dynamic(factory)) => factory(transcript),
            None => TurnBuilder::new(self.tool_call_ids.clone())
                .failure(EXHAUSTED_MESSAGE, Class::Fatal)
                .build(),
        };
        (format!("resp_{index}"), resolved)
    }
}

impl Llm for ScriptedModel {
    fn supports_output_token_limit(&self) -> bool {
        true
    }

    fn open(
        &self,
        settings: Settings,
    ) -> futures_util::future::BoxFuture<
        'static,
        Result<Box<dyn LlmSession>, LlmError>,
    > {
        let session = ScriptedSession {
            model: self.clone(),
            settings,
            previous_prompt: None,
        };
        future::ready(Ok(Box::new(session) as Box<dyn LlmSession>)).boxed()
    }
}

struct ScriptedSession {
    model: ScriptedModel,
    settings: Settings,
    /// The serialized transcript of the last request this session
    /// answered, for the cache simulation. `None` before the first
    /// request.
    previous_prompt: Option<String>,
}

impl ScriptedSession {
    /// Reports `cache_read`/`cache_write` for the part of `transcript_text`
    /// that repeats (or doesn't) the previous request's transcript on this
    /// session, ported from pi's `withUsageEstimate`
    /// (`packages/ai/src/providers/faux.ts`).
    fn make_usage(
        &mut self,
        transcript_text: &str,
        content_text: &str,
        usage_override: Option<(u64, u64)>,
    ) -> Usage {
        let prompt_tokens = usage_override
            .map(|(input, _)| input)
            .unwrap_or_else(|| estimate_tokens(transcript_text));
        let output_tokens = usage_override
            .map(|(_, output)| output)
            .unwrap_or_else(|| estimate_tokens(content_text));

        let (cache_read, cache_write, input) = match &self.previous_prompt {
            Some(previous) => {
                let (matched, remainder) =
                    common_prefix_split(previous, transcript_text);
                let cache_read = estimate_tokens(&matched);
                let cache_write = estimate_tokens(&remainder);
                let input = prompt_tokens.saturating_sub(cache_read);
                (cache_read, cache_write, input)
            }
            None => (0, prompt_tokens, prompt_tokens),
        };
        self.previous_prompt = Some(transcript_text.to_owned());

        Usage {
            input,
            output: output_tokens,
            cache_read,
            cache_write,
            reasoning: None,
            total_tokens: input + output_tokens + cache_read + cache_write,
            cost: UsageCost::default(),
        }
    }

    fn materialize(
        &mut self,
        resolved: ResolvedTurn,
        transcript_text: &str,
        timestamp: Timestamp,
        response_id: String,
    ) -> EventStream {
        let ResolvedTurn {
            blocks,
            terminal,
            usage,
            cost,
            delay,
            stall,
        } = resolved;
        // Where the stall goes: the position, among the events, of the
        // event after the stalled block's first delta.
        let mut pause = None;
        let content_text = assistant_content_text(&blocks);
        let mut usage = self.make_usage(transcript_text, &content_text, usage);
        usage.cost = UsageCost {
            output: cost,
            total: cost,
            ..UsageCost::default()
        };

        let mut events = vec![AssistantEvent::Start {
            model: self.settings.model.clone(),
            response_id: Some(response_id),
            timestamp,
        }];
        for (index, block) in blocks.into_iter().enumerate() {
            // The block's first delta is two events on: its start's next.
            if let Some(stall) = stall.filter(|stall| stall.block == index) {
                pause = Some((events.len() + 2, stall.for_));
            }
            match block {
                AssistantBlock::Text(TextContent { text, .. }) => {
                    events.push(AssistantEvent::TextStart { index });
                    for delta in chunk_text(&text) {
                        events.push(AssistantEvent::TextDelta { index, delta });
                    }
                    events.push(AssistantEvent::TextEnd {
                        index,
                        content: TextContent {
                            text,
                            text_signature: None,
                        },
                    });
                }
                AssistantBlock::Thinking(ThinkingContent {
                    thinking, ..
                }) => {
                    events.push(AssistantEvent::ThinkingStart { index });
                    for delta in chunk_text(&thinking) {
                        events.push(AssistantEvent::ThinkingDelta {
                            index,
                            delta,
                        });
                    }
                    events.push(AssistantEvent::ThinkingEnd {
                        index,
                        content: ThinkingContent {
                            thinking,
                            thinking_signature: None,
                            redacted: None,
                        },
                    });
                }
                AssistantBlock::ToolCall(call) => {
                    events.push(AssistantEvent::ToolCallStart {
                        index,
                        id: call.id.clone(),
                        name: call.name.clone(),
                    });
                    let json = serde_json::to_string(&call.arguments)
                        .expect("a JSON map always serializes");
                    for delta in chunk_text(&json) {
                        events.push(AssistantEvent::ToolCallDelta {
                            index,
                            delta,
                        });
                    }
                    events.push(AssistantEvent::ToolCallEnd {
                        index,
                        tool_call: call,
                    });
                }
            }
        }

        events.push(match terminal {
            Terminal::Done(reason) => AssistantEvent::Done {
                reason,
                usage,
                response_id: None,
            },
            Terminal::Error(reason, message, class) => AssistantEvent::Error {
                reason,
                message,
                usage,
                class,
            },
        });
        to_stream(events, delay, pause)
    }
}

impl LlmSession for ScriptedSession {
    fn settings(&self) -> &Settings {
        &self.settings
    }

    fn set_reasoning(
        &mut self,
        effort: Option<heiko_ai::responses::request::ReasoningEffort>,
    ) {
        self.settings.reasoning = effort;
    }

    fn respond(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
    ) -> EventStream {
        let (response_id, turn) =
            self.model.resolve(&self.settings, transcript);
        self.materialize(
            turn,
            &serialize_transcript(transcript),
            timestamp,
            response_id,
        )
    }

    fn warm_up(
        &mut self,
        _timestamp: Timestamp,
    ) -> futures_util::future::BoxFuture<'static, Result<Usage, LlmError>> {
        self.model.lock().warm_ups.push(self.settings.clone());
        future::ready(Ok(Usage::default())).boxed()
    }
}

/// Turns `events` into a stream, sleeping once for `delay` (if any) before
/// the first event, and once for `pause` (if any) before the event at its
/// position. Dropping the stream at any point is safe: it holds no lock
/// and no other resource across an `.await`.
fn to_stream(
    events: Vec<AssistantEvent>,
    delay: Option<Duration>,
    pause: Option<(usize, Duration)>,
) -> EventStream {
    stream::unfold(
        (events.into_iter().enumerate(), delay, pause),
        |(mut events, mut delay, pause)| async move {
            if let Some(delay) = delay.take() {
                tokio::time::sleep(delay).await;
            }
            let (at, event) = events.next()?;
            if let Some((_, sleep)) =
                pause.filter(|(position, _)| *position == at)
            {
                tokio::time::sleep(sleep).await;
            }
            Some((event, (events, delay, pause)))
        },
    )
    .boxed()
}

/// Splits `text` into up to 3 deltas, deterministically. Concatenating the
/// result always reproduces `text`.
fn chunk_text(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    let chunk_size = chars.len().div_ceil(3);
    chars
        .chunks(chunk_size)
        .map(|chunk| chunk.iter().collect())
        .collect()
}

/// `ceil(chars / 4)`, pi's `estimateTokens` (`packages/ai/src/providers/faux.ts`),
/// counting Unicode scalar values rather than UTF-16 code units.
fn estimate_tokens(text: &str) -> u64 {
    (text.chars().count() as u64).div_ceil(4)
}

/// The longest common prefix of `previous` and `current`, and the rest of
/// `current` after it, split at char boundaries (pi's `commonPrefixLength`).
fn common_prefix_split(previous: &str, current: &str) -> (String, String) {
    let previous: Vec<char> = previous.chars().collect();
    let current: Vec<char> = current.chars().collect();
    let common = previous
        .iter()
        .zip(current.iter())
        .take_while(|(a, b)| a == b)
        .count();
    (
        previous[..common].iter().collect(),
        current[common..].iter().collect(),
    )
}

fn input_block_text(block: &InputBlock) -> String {
    match block {
        InputBlock::Text(content) => content.text.clone(),
        InputBlock::Image(image) => {
            format!("[image:{}:{}]", image.mime_type, image.data.len())
        }
    }
}

fn user_content_text(content: &UserContent) -> String {
    match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => blocks
            .iter()
            .map(input_block_text)
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn assistant_content_text(blocks: &[AssistantBlock]) -> String {
    blocks
        .iter()
        .map(|block| match block {
            AssistantBlock::Text(content) => content.text.clone(),
            AssistantBlock::Thinking(content) => content.thinking.clone(),
            AssistantBlock::ToolCall(call) => format!(
                "{}:{}",
                call.name,
                serde_json::to_string(&call.arguments).unwrap_or_default()
            ),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool_result_text(message: &ToolResultMessage) -> String {
    std::iter::once(message.tool_name.clone())
        .chain(message.content.iter().map(input_block_text))
        .collect::<Vec<_>>()
        .join("\n")
}

fn message_text(message: &Message) -> String {
    match message {
        Message::User(user) => user_content_text(&user.content),
        Message::Assistant(assistant) => {
            assistant_content_text(&assistant.content)
        }
        Message::ToolResult(result) => tool_result_text(result),
    }
}

/// Ported from pi's `serializeContext` (`packages/ai/src/providers/faux.ts`):
/// `"{role}:{text}"` per message, joined by a blank line.
fn serialize_transcript(transcript: &[Message]) -> String {
    transcript
        .iter()
        .map(|message| format!("{}:{}", message.role(), message_text(message)))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Builds one scripted turn. See [`ScriptedModel::turn`]. The last
/// explicit ending wins, so a failure can replace a scripted stop.
pub struct TurnBuilder {
    blocks: Vec<AssistantBlock>,
    end: Ending,
    usage: Option<(u64, u64)>,
    cost: f64,
    delay: Option<Duration>,
    stall: Option<Stall>,
    tool_call_ids: Arc<AtomicU64>,
}

enum Ending {
    Infer,
    AfterOutput(Terminal),
    BeforeOutput(String, Class),
}

impl TurnBuilder {
    fn new(tool_call_ids: Arc<AtomicU64>) -> Self {
        Self {
            blocks: Vec::new(),
            end: Ending::Infer,
            usage: None,
            cost: 0.0,
            delay: None,
            stall: None,
            tool_call_ids,
        }
    }

    /// Appends a text block.
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(AssistantBlock::Text(TextContent {
            text: text.into(),
            text_signature: None,
        }));
        self
    }

    /// Appends a thinking block.
    pub fn thinking(mut self, thinking: impl Into<String>) -> Self {
        self.blocks.push(AssistantBlock::Thinking(ThinkingContent {
            thinking: thinking.into(),
            thinking_signature: None,
            redacted: None,
        }));
        self
    }

    /// Appends a tool call. Its id is `call_<n>|fc_<n>`, unique across
    /// every turn built from the same [`ScriptedModel`]. `arguments` must
    /// be a JSON object.
    pub fn tool_call(self, name: impl Into<String>, arguments: Value) -> Self {
        let Value::Object(arguments) = arguments else {
            panic!(
                "ScriptedModel: tool_call arguments must be a JSON object, got {arguments}"
            );
        };
        let n = self.tool_call_ids.fetch_add(1, Ordering::Relaxed);
        self.received_call(ToolCall {
            id: format!("call_{n}|fc_{n}"),
            name: name.into(),
            arguments,
            arguments_error: None,
        })
    }

    /// Preserve a provider's parsed call, including malformed arguments
    /// or a repeated ID. Use [`Self::tool_call`] for ordinary calls.
    pub fn received_call(mut self, call: ToolCall) -> Self {
        self.blocks.push(AssistantBlock::ToolCall(call));
        self
    }

    /// Overrides the turn's `(input, output)` token counts. Without this,
    /// they are estimated as `chars / 4` of the serialized transcript and
    /// of the turn's own content, as pi's faux provider does.
    /// `cache_read`/`cache_write` are always computed separately from the
    /// transcript (see the module docs' "Cache simulation") and layered on
    /// top of whichever `input` this gives.
    pub fn usage(mut self, input: u64, output: u64) -> Self {
        self.usage = Some((input, output));
        self
    }

    /// Sets the turn's cost in USD, reported as `usage.cost.output` and
    /// `usage.cost.total`. Without this, a turn costs nothing.
    pub fn cost(mut self, usd: f64) -> Self {
        self.cost = usd;
        self
    }

    /// Overrides the stop reason. Without this, a turn with at least one
    /// tool call stops with `ToolUse`, and any other turn stops with
    /// `Stop`.
    pub fn stop(mut self, reason: StopReason) -> Self {
        self.end = Ending::AfterOutput(reason.into());
        self
    }

    /// Sleeps for `delay` (via `tokio::time::sleep`) before the stream's
    /// first event.
    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    /// Sleeps for `duration` mid-way through the last block added: after
    /// its first delta, before the rest. A block whose text splits into
    /// one delta stalls before its end.
    pub fn stall(mut self, duration: Duration) -> Self {
        let block = self
            .blocks
            .len()
            .checked_sub(1)
            .expect("ScriptedModel: stall needs a block to stall in");
        self.stall = Some(Stall {
            block,
            for_: duration,
        });
        self
    }

    /// Scripts a failed response: `Start`, then `Error` with message
    /// `"{code}: {message}"`, classified for retries by `code` as
    /// `heiko_ai::retry::classify` does. Any content already added is
    /// discarded.
    pub fn error(
        self,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        let code = code.into();
        let class = classify(&Failure::Api {
            code: Some(&code),
            kind: None,
            status: None,
        });
        self.failure(format!("{code}: {}", message.into()), class)
    }

    /// Scripts a failed response with `message` as it is and `class` as
    /// its retry class, for a failure whose wording does not say what it
    /// is: [`Self::error`] puts the code in the message.
    pub fn failure(mut self, message: impl Into<String>, class: Class) -> Self {
        self.end = Ending::BeforeOutput(message.into(), class);
        self
    }

    /// Emit the configured content before a terminal error, including
    /// failures that a provider would retry in the absence of output.
    pub fn interrupted(
        mut self,
        message: impl Into<String>,
        class: Class,
    ) -> Self {
        self.end = Ending::AfterOutput(Terminal::Error(
            ErrorReason::Error,
            message.into(),
            class,
        ));
        self
    }

    /// Scripts a connection dropped mid-stream: `Start`, then `Error` with
    /// message [`DROPPED_MESSAGE`]. Any content already added is discarded.
    /// It classifies as a transport failure after output began, which is
    /// not retried.
    pub fn dropped(self) -> Self {
        self.failure(DROPPED_MESSAGE, Class::Fatal)
    }

    /// Scripts a connection that never got going: `Start`, then `Error`
    /// with message [`FAILS_BEFORE_START_MESSAGE`], with no content in
    /// between. This still opens with `Start`, so the stream keeps the
    /// grammar in `heiko_ai::event`. It classifies as a transport failure
    /// before any output, which is retried.
    pub fn fails_before_start(self) -> Self {
        self.failure(FAILS_BEFORE_START_MESSAGE, Class::Retryable)
    }

    fn build(mut self) -> ResolvedTurn {
        let terminal = match self.end {
            Ending::Infer => Terminal::Done(
                if self
                    .blocks
                    .iter()
                    .any(|b| matches!(b, AssistantBlock::ToolCall(_)))
                {
                    DoneReason::ToolUse
                } else {
                    DoneReason::Stop
                },
            ),
            Ending::AfterOutput(terminal) => terminal,
            Ending::BeforeOutput(message, class) => {
                self.blocks.clear();
                self.stall = None;
                Terminal::Error(ErrorReason::Error, message, class)
            }
        };
        ResolvedTurn {
            blocks: self.blocks,
            terminal,
            usage: self.usage,
            cost: self.cost,
            delay: self.delay,
            stall: self.stall,
        }
    }
}

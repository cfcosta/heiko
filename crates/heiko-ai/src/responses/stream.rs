//! `response.*` server frames → [`AssistantEvent`]s.
//!
//! Ports pi's `processResponsesStream`
//! (`packages/ai/src/api/openai-responses-shared.ts:434-770`) for the
//! subset heiko-agent speaks: OpenAI direct, WebSocket only, a ChatGPT plan,
//! `store: false`. No custom tools, no grammar-constrained sampling
//! (`custom_tool_call*` items and events are ignored, like any other
//! unsupported item type). Frames outside the protocol are not
//! modelled: any frame this module does not recognize (such as
//! `codex.response.metadata`, which the plan route sends) is ignored
//! rather than rejected.
//!
//! [`StreamProcessor`] is pure: no I/O, no clock. The caller feeds it
//! parsed frames from one lane's socket traffic with
//! [`StreamProcessor::push`], in order, and gets back the
//! [`AssistantEvent`]s to publish. The stream grammar in [`crate::event`]
//! is upheld: the first event is always [`AssistantEvent::Start`], and
//! there is exactly one terminal event ([`AssistantEvent::Done`] or
//! [`AssistantEvent::Error`]), after which every frame is ignored.
//! A frame it does not know (such as `codex.response.metadata`, which
//! can come before `response.created`) is skipped and does not start the stream,
//! so `Start` carries the response id.
//!
//! ## Frame → event mapping
//!
//! | Frame                                                                     | Event(s)                                     |
//! | -------------------------------------------------------------------------- | --------------------------------------------- |
//! | `response.created` (first frame processed)                                 | `Start`, with `response_id` if already known |
//! | `response.output_item.added` (`reasoning`/`message`/`function_call`)       | `*Start`                                     |
//! | `response.reasoning_summary_text.delta`, `response.reasoning_text.delta`   | `ThinkingDelta`                              |
//! | `response.reasoning_summary_part.done`                                     | `ThinkingDelta` with `"\n\n"`                |
//! | `response.output_text.delta`, `response.refusal.delta`                     | `TextDelta`                                  |
//! | `response.function_call_arguments.delta`                                   | `ToolCallDelta`                              |
//! | `response.function_call_arguments.done`                                    | `ToolCallDelta` with the unsent suffix, if the full string extends what was streamed |
//! | `response.output_item.done`                                                | `*End`, with the authoritative block         |
//! | `response.completed`, `response.incomplete`                                | `Done` or `Error` (see below)                |
//! | `response.failed`                                                          | `Error`                                      |
//! | `error`                                                                    | `Error`                                      |
//! | anything else                                                              | ignored                                      |
//!
//! An item type this module does not support (e.g. `custom_tool_call`)
//! never gets a slot, so its later delta/done frames are silently
//! ignored too, the same way pi's `getSlot`/`getOrCreateSlot` skip an
//! absent slot.
//!
//! ## Stop reason mapping
//!
//! Ported from pi's `mapStopReason` (`openai-responses-shared.ts:766`),
//! restricted to the statuses `response.completed`/`response.incomplete`
//! can actually carry in this transport (the `failed`/`cancelled` arms of
//! pi's `mapStopReason` are unreachable here: `response.failed` is a
//! separate frame type, handled directly, and there is no
//! `response.cancelled` frame):
//!
//! | `status`                  | `incomplete_details.reason` | Outcome                                                                                             |
//! | -------------------------- | ----------------------------- | ----------------------------------------------------------------------------------------------------- |
//! | `completed`                 | —                              | `Done(Stop)`                                                                                         |
//! | `incomplete`                | `max_output_tokens`            | `Done(Length)`                                                                                       |
//! | `incomplete`                | `interrupted`                  | `Done(Stop)`: `response.interrupt` stopped it, and what it kept is whole                             |
//! | `incomplete`                | anything else, or absent       | `Error("Response incomplete: {reason}")` / `Error("Response incomplete without a provider reason")` |
//! | absent | — | `Done(Stop)` only on a completed, non-tool response |
//! | any other status string      | —                              | `Error("Unexpected response status: {status}")` — not a status these two frames can actually carry  |
//!
//! `Done(Stop)` is upgraded to `Done(ToolUse)` whenever any
//! `function_call` item was ever seen in this response, matching pi's
//! `output.content.some(toolCall) && stopReason === "stop"` check — this
//! upgrade never applies to `Length` or `Error`.
//!
//! `response.failed` becomes `Error` with `"{code}: {message}"` (pi:
//! `${error.code || "unknown"}: ${error.message || "no message"}`), or,
//! lacking an `error` object, `"incomplete: {reason}"` from
//! `incomplete_details`, or `"Unknown error (no error details in
//! response)"`. A top-level `error` frame becomes `Error` with `"Error
//! Code {code}: {message}"` (pi throws exactly this string). Either way,
//! [`StreamProcessor::error_code`] exposes the raw `code`, so the lane
//! can recognize `previous_response_not_found` and
//! `websocket_connection_limit_reached` without parsing the message
//! text.
//!
//! [`StreamProcessor::close`] models the raw WebSocket frame reader
//! ending without a terminal frame (pi's `parseWebSocket`,
//! `openai-codex-responses.ts:1414`): it is a no-op once a terminal event
//! was already produced, and otherwise emits one `Error` with pi's exact
//! message, `"WebSocket stream closed before response.completed"`.
//!
//! ## Usage mapping
//!
//! Token mapping follows `finalizeResponse`
//! (`openai-responses-shared.ts:596-612`): `usage.input_tokens` counts
//! cached and cache-write tokens too, so both are subtracted to get
//! [`Usage::input`] (new tokens only). [`Usage::cache_read`] and
//! [`Usage::cache_write`] default to 0 when
//! `usage.input_tokens_details` is absent. [`Usage::reasoning`] is `Some`
//! only when `usage.output_tokens_details.reasoning_tokens` is actually
//! present in the frame (`None` means unreported).
//! [`Usage::total_tokens`] is `usage.total_tokens`,
//! defaulting to 0. Each nonempty report replaces the earlier snapshot.
//! A failed stream keeps the last observed report. No report leaves
//! all counters at zero. The public processor leaves pricing to
//! `heiko_ai::cost`. OpenRouter's SSE adapter reads reported charges.
//!
//! ## Tool call arguments
//!
//! The raw JSON text is accumulated verbatim as it streams (matching
//! pi's `partialJson` scratch field), but that scratch text is never
//! exposed as the authoritative arguments: at `response.output_item.done`
//! the *complete* text is parsed. A malformed or absent argument value
//! or one containing duplicate JSON fields is marked with `arguments_error` so even optional-argument tools can
//! distinguish it from a valid empty object. Function arguments must
//! match the active call. A changed or duplicate call identity stops
//! the turn without dispatching its tools.
//!
//! ## Deviations from pi
//!
//! - No Azure `encrypted_content` backfill (`backfillReasoningSignatures`,
//!   `openai-responses-shared.ts:592`): that back-fills a gap specific to
//!   Azure OpenAI's Responses implementation, out of scope for the direct
//!   OpenAI API this module speaks.
//! - No message "phase" stop-reason tracking
//!   (`applyMessagePhaseStopReason`): pi uses it only to show a
//!   provisional `stopReason` on the *partial* message while streaming,
//!   always overwritten by the terminal event before the final message
//!   is observed; heiko-ai's [`AssistantEvent`] has no equivalent
//!   mid-stream field to update. The `phase` value itself is still
//!   preserved, round-tripped into `text_signature` via
//!   [`encode_text_signature_v1`], since a resend must replay it.
//! - `redacted` on [`ThinkingContent`] is always `None`: it exists for
//!   Anthropic/Bedrock's redacted-thinking blocks, which this API family
//!   never produces.
//! - Blocks are assumed not to overlap on the wire (one open
//!   `output_index` slot at a time), matching how heiko-agent's own
//!   requests are built and how OpenAI emits items in practice;
//!   [`crate::event::Accumulator`] enforces this as a hard grammar rule,
//!   unlike pi's independently-indexed slot map, which would tolerate
//!   genuine interleaving. An item opened while another is open ends the
//!   response with an error, so the events always keep the grammar.
//! - A completed response that includes a final `output` array must
//!   confirm the calls at their original indices. A change in identity,
//!   status or argument values makes the response unusable for dispatch.
//!   Omitted arrays remain compatible with item-only streams.
//! - A `function_call` item with no `id` falls back to a bare `call_id`
//!   (no `|`), rather than pi's unconditional `${call_id}|${id}`; this
//!   only matters for malformed server data, since OpenAI always sends
//!   both.

mod calls;

use serde::{Deserialize, Deserializer, Serialize, de::IgnoredAny};
use serde_json::{Map, Value};

use crate::{
    chatgpt::{refuses_model, unavailable_model},
    event::{AssistantEvent, DoneReason, response::Response},
    message::{
        TextContent,
        ThinkingContent,
        Timestamp,
        ToolCall,
        Usage,
        UsageCost,
    },
    retry::{Class, Failure, classify},
};

#[derive(Default)]
enum FieldPresence<T> {
    #[default]
    Absent,
    Present(T),
}

fn deserialize_present<'de, D, T>(
    deserializer: D,
) -> Result<FieldPresence<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(FieldPresence::Present)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeStr<'a> {
    Str(&'a str),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for MaybeStr<'_> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl<'a> MaybeStr<'a> {
    fn as_str(&self) -> Option<&'a str> {
        match self {
            Self::Str(s) => Some(s),
            Self::Other(_) => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeU64 {
    Num(u64),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for MaybeU64 {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl MaybeU64 {
    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) => Some(*n),
            Self::Other(_) => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeObj<T> {
    Obj(T),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl<T> Default for MaybeObj<T> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl<T> MaybeObj<T> {
    fn as_ref(&self) -> Option<&T> {
        match self {
            Self::Obj(value) => Some(value),
            Self::Other(_) => None,
        }
    }
}

#[derive(Deserialize, Default)]
struct WireEnvelope<'a> {
    #[serde(default, borrow, rename = "type")]
    kind: MaybeStr<'a>,
    #[serde(default, borrow)]
    response: MaybeObj<WireResponseId<'a>>,
}

#[derive(Deserialize, Default)]
struct WireResponseId<'a> {
    #[serde(default, borrow)]
    id: MaybeStr<'a>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum WireFrame<'a> {
    #[serde(rename = "response.created")]
    Created,
    #[serde(rename = "response.queued")]
    Queued,
    #[serde(rename = "response.in_progress")]
    InProgress,
    #[serde(rename = "response.output_item.added")]
    OutputItemAdded {
        #[serde(default)]
        output_index: MaybeU64,
    },
    #[serde(rename = "response.output_item.done")]
    OutputItemDone {
        #[serde(default)]
        output_index: MaybeU64,
    },
    #[serde(rename = "response.reasoning_summary_text.delta")]
    ReasoningSummaryTextDelta {
        #[serde(default)]
        output_index: MaybeU64,
        #[serde(default, borrow)]
        delta: MaybeStr<'a>,
    },
    #[serde(rename = "response.reasoning_text.delta")]
    ReasoningTextDelta {
        #[serde(default)]
        output_index: MaybeU64,
        #[serde(default, borrow)]
        delta: MaybeStr<'a>,
    },
    #[serde(rename = "response.reasoning_summary_part.done")]
    ReasoningSummaryPartDone {
        #[serde(default)]
        output_index: MaybeU64,
    },
    #[serde(rename = "response.output_text.delta")]
    OutputTextDelta {
        #[serde(default)]
        output_index: MaybeU64,
        #[serde(default, borrow)]
        delta: MaybeStr<'a>,
    },
    #[serde(rename = "response.refusal.delta")]
    RefusalDelta {
        #[serde(default)]
        output_index: MaybeU64,
        #[serde(default, borrow)]
        delta: MaybeStr<'a>,
    },
    #[serde(rename = "response.function_call_arguments.delta")]
    FunctionCallArgumentsDelta,
    #[serde(rename = "response.function_call_arguments.done")]
    FunctionCallArgumentsDone,
    #[serde(rename = "response.completed")]
    Completed {
        #[serde(default, borrow)]
        response: MaybeObj<WireTerminalResponse<'a>>,
    },
    #[serde(rename = "response.incomplete")]
    Incomplete {
        #[serde(default, borrow)]
        response: MaybeObj<WireTerminalResponse<'a>>,
    },
    #[serde(rename = "response.failed")]
    Failed {
        #[serde(default)]
        status: MaybeU64,
        #[serde(default, borrow)]
        response: MaybeObj<WireFailedResponse<'a>>,
    },
    #[serde(rename = "error")]
    Error {
        #[serde(default)]
        status: MaybeU64,
        #[serde(default, borrow)]
        error: MaybeObj<WireErrorDetails<'a>>,
        #[serde(default, borrow)]
        code: MaybeStr<'a>,
        #[serde(default, borrow)]
        message: MaybeStr<'a>,
        #[serde(default, borrow)]
        detail: MaybeStr<'a>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize, Default)]
struct WireTerminalResponse<'a> {
    #[serde(default, borrow, deserialize_with = "deserialize_present")]
    status: FieldPresence<MaybeStr<'a>>,
    #[serde(default, borrow)]
    incomplete_details: MaybeObj<WireIncompleteDetails<'a>>,
}

#[derive(Deserialize, Default)]
struct WireFailedResponse<'a> {
    #[serde(default, borrow, deserialize_with = "deserialize_present")]
    error: FieldPresence<MaybeObj<WireErrorDetails<'a>>>,
    #[serde(default, borrow)]
    incomplete_details: MaybeObj<WireIncompleteDetails<'a>>,
}

#[derive(Deserialize, Default)]
struct WireIncompleteDetails<'a> {
    #[serde(default, borrow)]
    reason: MaybeStr<'a>,
}

#[derive(Deserialize, Default)]
struct WireErrorDetails<'a> {
    #[serde(default, borrow)]
    code: MaybeStr<'a>,
    #[serde(default, borrow)]
    message: MaybeStr<'a>,
    #[serde(default, borrow)]
    detail: MaybeStr<'a>,
    #[serde(default, borrow, rename = "type")]
    kind: MaybeStr<'a>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireTextPart<'a> {
    Obj {
        #[serde(default, borrow)]
        text: MaybeStr<'a>,
    },
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for WireTextPart<'_> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireTextParts<'a> {
    List(#[serde(borrow)] Vec<WireTextPart<'a>>),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for WireTextParts<'_> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl WireTextParts<'_> {
    fn join_texts(&self) -> String {
        match self {
            Self::List(items) => items
                .iter()
                .filter_map(|item| match item {
                    WireTextPart::Obj { text } => text.as_str(),
                    WireTextPart::Other(_) => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n"),
            Self::Other(_) => String::new(),
        }
    }
}

#[derive(Deserialize, Default)]
struct WireMessagePart<'a> {
    #[serde(default, borrow, rename = "type")]
    kind: MaybeStr<'a>,
    #[serde(default, borrow)]
    text: MaybeStr<'a>,
    #[serde(default, borrow)]
    refusal: MaybeStr<'a>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireMessageContent<'a> {
    List(#[serde(borrow)] Vec<MaybeObj<WireMessagePart<'a>>>),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for WireMessageContent<'_> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl WireMessageContent<'_> {
    fn join_content(&self) -> String {
        match self {
            Self::List(items) => items
                .iter()
                .filter_map(MaybeObj::as_ref)
                .map(|part| {
                    if part.kind.as_str() == Some("output_text") {
                        part.text.as_str().unwrap_or("")
                    } else {
                        part.refusal.as_str().unwrap_or("")
                    }
                })
                .collect(),
            Self::Other(_) => String::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum WireOutputItem<'a> {
    #[serde(rename = "reasoning")]
    Reasoning {
        #[serde(default, borrow)]
        summary: WireTextParts<'a>,
        #[serde(default, borrow)]
        content: WireTextParts<'a>,
    },
    #[serde(rename = "message")]
    Message {
        #[serde(default, borrow)]
        id: MaybeStr<'a>,
        #[serde(default, borrow)]
        phase: MaybeStr<'a>,
        #[serde(default, borrow)]
        content: WireMessageContent<'a>,
    },
    #[serde(rename = "function_call")]
    FunctionCall {
        #[serde(default, borrow)]
        call_id: MaybeStr<'a>,
        #[serde(default, borrow)]
        id: MaybeStr<'a>,
        #[serde(default, borrow)]
        name: MaybeStr<'a>,
        #[serde(default, deserialize_with = "deserialize_present")]
        arguments: FieldPresence<Value>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize, Default)]
struct WireOutputIndex {
    #[serde(default)]
    output_index: MaybeU64,
}

#[derive(Deserialize, Default)]
struct WireUsage {
    #[serde(default)]
    input_tokens: MaybeU64,
    #[serde(default)]
    output_tokens: MaybeU64,
    #[serde(default)]
    total_tokens: MaybeU64,
    #[serde(default)]
    input_tokens_details: MaybeObj<WireInputTokensDetails>,
    #[serde(default)]
    output_tokens_details: MaybeObj<WireOutputTokensDetails>,
}

#[derive(Deserialize, Default)]
struct WireInputTokensDetails {
    #[serde(default)]
    cached_tokens: MaybeU64,
    #[serde(default)]
    cache_write_tokens: MaybeU64,
}

#[derive(Deserialize, Default)]
struct WireOutputTokensDetails {
    #[serde(default)]
    reasoning_tokens: MaybeU64,
}

#[derive(Serialize)]
struct TextSignatureV1<'a> {
    v: u8,
    id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    phase: Option<&'a str>,
}

/// Turns one lane's `response.*` server frames into [`AssistantEvent`]s.
///
/// See the [module documentation](self) for the full frame-to-event
/// mapping.
#[derive(Debug)]
pub struct StreamProcessor {
    response: Response,
    pub(crate) error_status: Option<u16>,
    active: Option<(u64, Slot)>,
    calls: calls::Calls,
}

/// The active item has a provider index and a contiguous local block
/// index. Only one block may be open at any point in the event grammar.
#[derive(Debug)]
enum Slot {
    Thinking {
        index: usize,
        /// Text streamed via delta events, used only as a fallback when
        /// the closing item carries neither a summary nor content array.
        accumulated: String,
    },
    Text {
        index: usize,
    },
    ToolCall {
        index: usize,
        id: String,
        name: String,
        /// Raw JSON text streamed so far, verbatim.
        raw_args: String,
    },
}

/// How a `response.completed`/`response.incomplete` frame's `status`
/// resolves, before the tool-use upgrade.
enum TerminalOutcome {
    Done(DoneReason),
    Error(String),
}

impl StreamProcessor {
    /// Creates a processor for one response. `model` and `timestamp` seed
    /// the `Start` event; heiko-ai has no clock of its own, so the caller
    /// supplies the timestamp.
    pub fn new(model: String, timestamp: Timestamp) -> Self {
        Self {
            response: Response::new(model, timestamp),
            error_status: None,
            active: None,
            calls: calls::Calls::default(),
        }
    }

    /// Feeds one parsed server frame. Returns the events it produces, in
    /// order. A no-op once a terminal event has already been produced.
    pub fn push(&mut self, frame: &Value) -> Vec<AssistantEvent> {
        let mut events = Vec::new();
        self.append(frame, parse_usage, &mut events);
        events
    }

    pub(crate) fn usage(&self) -> Usage {
        self.response.usage.clone()
    }

    /// Append directly into the caller's batch. Price each usage snapshot
    /// with its own provider, including snapshots followed by a read error.
    pub(crate) fn append(
        &mut self,
        frame: &Value,
        parse: impl FnOnce(&Value) -> Usage,
        events: &mut Vec<AssistantEvent>,
    ) {
        if self.is_finished() {
            return;
        }
        let response = frame.get("response");
        self.response.report(frame, response, parse);
        let envelope = WireEnvelope::deserialize(frame).unwrap_or_default();
        let Some(frame_type) = envelope.kind.as_str() else {
            return;
        };
        let wire_frame =
            WireFrame::deserialize(frame).unwrap_or(WireFrame::Other);
        // Even an unfamiliar progress frame can acknowledge a generation.
        // Keep it out of the event grammar while forbidding replay.
        self.response.accepted |= matches!(
            wire_frame,
            WireFrame::Created | WireFrame::Queued | WireFrame::InProgress
        ) || envelope
            .response
            .as_ref()
            .is_some_and(|r| r.id.as_str().is_some());
        // A progress frame can carry the first generation ID.
        if frame_type.starts_with("response.")
            && let Err(reason) = self.response.bind(
                response.and_then(|r| r.get("id")),
                frame.get("response_id"),
            )
        {
            return self.response.fail(reason, Class::Fatal, events);
        }
        match wire_frame {
            WireFrame::Created => self.response.start(events),
            WireFrame::OutputItemAdded { output_index } => {
                self.response.start(events);
                if let Err(reason) =
                    self.item(frame, output_index.as_u64(), false, events)
                {
                    self.response.fail(reason, Class::Fatal, events);
                }
            }
            WireFrame::OutputItemDone { output_index } => {
                self.response.start(events);
                if let Err(reason) =
                    self.item(frame, output_index.as_u64(), true, events)
                {
                    self.response.fail(reason, Class::Fatal, events);
                }
            }
            WireFrame::ReasoningSummaryTextDelta {
                output_index,
                delta,
            }
            | WireFrame::ReasoningTextDelta {
                output_index,
                delta,
            } => self.content(
                output_index.as_u64(),
                true,
                delta.as_str(),
                events,
            ),
            WireFrame::ReasoningSummaryPartDone { output_index } => {
                self.content(output_index.as_u64(), true, Some("\n\n"), events)
            }
            WireFrame::OutputTextDelta {
                output_index,
                delta,
            }
            | WireFrame::RefusalDelta {
                output_index,
                delta,
            } => self.content(
                output_index.as_u64(),
                false,
                delta.as_str(),
                events,
            ),
            WireFrame::FunctionCallArgumentsDelta => {
                self.response.start(events);
                if let Err(reason) = self.arguments(frame, false, events) {
                    self.response.fail(reason, Class::Fatal, events);
                }
            }
            WireFrame::FunctionCallArgumentsDone => {
                self.response.start(events);
                if let Err(reason) = self.arguments(frame, true, events) {
                    self.response.fail(reason, Class::Fatal, events);
                }
            }
            WireFrame::Completed { response: wire } => {
                self.handle_terminal(frame, false, wire.as_ref(), events)
            }
            WireFrame::Incomplete { response: wire } => {
                self.handle_terminal(frame, true, wire.as_ref(), events)
            }
            WireFrame::Failed { status, response } => {
                self.error_status =
                    status.as_u64().and_then(|n| n.try_into().ok());
                self.handle_failed(response.as_ref(), events);
            }
            WireFrame::Error {
                status,
                error,
                code,
                message,
                detail,
            } => {
                self.error_status =
                    status.as_u64().and_then(|n| n.try_into().ok());
                self.handle_error(
                    error.as_ref(),
                    code.as_str(),
                    message.as_str(),
                    detail.as_str(),
                    events,
                );
            }
            // Unknown metadata may acknowledge a request without
            // producing any public events.
            WireFrame::Queued | WireFrame::InProgress | WireFrame::Other => {}
        }
    }

    /// The socket closed, or the caller gave up, before a terminal event
    /// was seen. A no-op if one already was; otherwise ends the stream
    /// with the `Error` pi's raw frame reader raises in the same
    /// situation (`openai-codex-responses.ts:1414`).
    pub fn close(&mut self) -> Vec<AssistantEvent> {
        self.fail("WebSocket stream closed before response.completed")
    }

    /// Fail a corrupt or interrupted stream without authorizing replay.
    pub(crate) fn fail(
        &mut self,
        reason: impl Into<String>,
    ) -> Vec<AssistantEvent> {
        let mut events = Vec::new();
        self.response.fail(reason, Class::Fatal, &mut events);
        events
    }

    /// Whether a terminal event has been produced.
    pub fn is_finished(&self) -> bool {
        self.response.finished()
    }

    /// The server has identified, billed or begun emitting a generation.
    pub(crate) fn accepted(&self) -> bool {
        self.response.accepted
    }

    /// The response id, once known. Reliable after a successful
    /// `response.completed` (for the next turn's continuation); it may
    /// also be set earlier, from `response.created`.
    pub fn response_id(&self) -> Option<&str> {
        self.response.id.as_deref()
    }

    /// The raw `code` of the frame that produced the terminal `Error`
    /// event, when there was one (an `error` frame, or a
    /// `response.failed` with an `error` object). The lane uses this to
    /// recognize `previous_response_not_found` and
    /// `websocket_connection_limit_reached` without parsing
    /// [`AssistantEvent::Error`]'s message.
    pub fn error_code(&self) -> Option<&str> {
        self.response.error_code.as_deref()
    }

    /// Each item may arrive as added followed by done, or as done alone.
    fn item(
        &mut self,
        frame: &Value,
        output_index: Option<u64>,
        closing: bool,
        events: &mut Vec<AssistantEvent>,
    ) -> Result<(), &'static str> {
        let raw_item = &frame["item"];
        let Ok(wire_item) = WireOutputItem::deserialize(raw_item) else {
            return Ok(());
        };
        if matches!(wire_item, WireOutputItem::Other) {
            return Ok(());
        }
        if matches!(wire_item, WireOutputItem::FunctionCall { .. }) {
            self.validate_call(frame, closing)?;
        }
        let Some(output_index) = output_index else {
            return Ok(());
        };
        if let Some((active, _)) = &self.active {
            if *active != output_index {
                return Err(
                    "The response opened an output item while another was still open",
                );
            }
        } else {
            let index = self.response.block();
            let slot = match &wire_item {
                WireOutputItem::Reasoning { .. } => {
                    events.push(AssistantEvent::ThinkingStart { index });
                    Slot::Thinking {
                        index,
                        accumulated: String::new(),
                    }
                }
                WireOutputItem::Message { .. } => {
                    events.push(AssistantEvent::TextStart { index });
                    Slot::Text { index }
                }
                WireOutputItem::FunctionCall {
                    call_id,
                    id,
                    name,
                    arguments,
                } => {
                    // validate_call has bound both IDs and the name.
                    let call_id = call_id.as_str().expect("validated");
                    let id = match id.as_str() {
                        Some(item_id) => format!("{call_id}|{item_id}"),
                        None => call_id.to_owned(),
                    };
                    let name = name.as_str().expect("validated").to_owned();
                    events.push(AssistantEvent::ToolCallStart {
                        index,
                        id: id.clone(),
                        name: name.clone(),
                    });
                    let raw_args = match arguments {
                        FieldPresence::Present(Value::String(text)) => {
                            text.clone()
                        }
                        _ => String::new(),
                    };
                    if !raw_args.is_empty() {
                        events.push(AssistantEvent::ToolCallDelta {
                            index,
                            delta: raw_args.clone(),
                        });
                    }
                    Slot::ToolCall {
                        index,
                        id,
                        name,
                        raw_args,
                    }
                }
                WireOutputItem::Other => unreachable!(),
            };
            self.active = Some((output_index, slot));
        }
        if closing {
            self.close_item(wire_item, raw_item, events);
        }
        Ok(())
    }

    fn content(
        &mut self,
        output_index: Option<u64>,
        thinking: bool,
        text: Option<&str>,
        events: &mut Vec<AssistantEvent>,
    ) {
        self.response.start(events);
        let Some((wire, slot)) = &mut self.active else {
            return;
        };
        if output_index != Some(*wire) {
            return;
        }
        let Some(text) = text else {
            return;
        };
        match slot {
            Slot::Thinking { index, accumulated } if thinking => {
                accumulated.push_str(text);
                events.push(AssistantEvent::ThinkingDelta {
                    index: *index,
                    delta: text.to_owned(),
                });
            }
            Slot::Text { index } if !thinking => {
                events.push(AssistantEvent::TextDelta {
                    index: *index,
                    delta: text.to_owned(),
                });
            }
            _ => {}
        }
    }

    fn close_item(
        &mut self,
        wire_item: WireOutputItem<'_>,
        raw_item: &Value,
        events: &mut Vec<AssistantEvent>,
    ) {
        let (output_index, slot) = self.active.take().expect("open item");
        match (wire_item, slot) {
            (
                WireOutputItem::Reasoning { summary, content },
                Slot::Thinking { index, accumulated },
            ) => {
                let summary_text = summary.join_texts();
                let content_text = content.join_texts();
                let thinking = if !summary_text.is_empty() {
                    summary_text
                } else if !content_text.is_empty() {
                    content_text
                } else {
                    accumulated
                };
                events.push(AssistantEvent::ThinkingEnd {
                    index,
                    content: ThinkingContent {
                        thinking,
                        thinking_signature: serde_json::to_string(raw_item)
                            .ok(),
                        redacted: None,
                    },
                });
            }
            (
                WireOutputItem::Message { id, phase, content },
                Slot::Text { index },
            ) => {
                let text = content.join_content();
                let item_id = id.as_str().unwrap_or("");
                let phase = phase.as_str();
                events.push(AssistantEvent::TextEnd {
                    index,
                    content: TextContent {
                        text,
                        text_signature: Some(encode_text_signature_v1(
                            item_id, phase,
                        )),
                    },
                });
            }
            (
                WireOutputItem::FunctionCall { arguments, .. },
                Slot::ToolCall {
                    index,
                    id,
                    name,
                    raw_args,
                },
            ) => {
                let (arguments, arguments_error) = match arguments {
                    FieldPresence::Present(Value::String(text)) => {
                        crate::wire_json::arguments(&text)
                    }
                    FieldPresence::Present(_) => (
                        Map::new(),
                        Some(
                            "Tool call arguments must be a JSON string."
                                .to_owned(),
                        ),
                    ),
                    FieldPresence::Absent => {
                        crate::wire_json::arguments(&raw_args)
                    }
                };
                let tool_call = ToolCall {
                    id,
                    name,
                    arguments,
                    arguments_error,
                };
                self.calls
                    .record(output_index, &tool_call, raw_args, raw_item);
                events.push(AssistantEvent::ToolCallEnd { index, tool_call });
            }
            // Item type does not match the slot's kind: nothing sensible
            // to close it with, so it stays open, and the response ends
            // in an error. Should not happen with real server data.
            (_, slot) => {
                self.active = Some((output_index, slot));
            }
        }
    }

    fn handle_terminal(
        &mut self,
        frame: &Value,
        incomplete: bool,
        wire_response: Option<&WireTerminalResponse<'_>>,
        events: &mut Vec<AssistantEvent>,
    ) {
        let response = frame.get("response");
        let status = wire_response.and_then(|r| match &r.status {
            FieldPresence::Present(value) => value.as_str(),
            FieldPresence::Absent => None,
        });
        let status_absent = wire_response
            .is_some_and(|r| matches!(r.status, FieldPresence::Absent));
        let incomplete_reason = wire_response
            .and_then(|r| r.incomplete_details.as_ref())
            .and_then(|d| d.reason.as_str());
        let tool_call = self.calls.has_calls();
        let outcome = match status {
            // A block the stream opened and never closed would leave the
            // message unfinished: the response cannot be `Done`.
            _ if self.active.is_some() => TerminalOutcome::Error(
                "The response ended with an output item still open".to_owned(),
            ),
            _ if !incomplete
                && (crate::wire_json::has_failure_details(frame)
                    || response.is_some_and(
                        crate::wire_json::has_failure_details,
                    )) =>
            {
                TerminalOutcome::Error(
                    "Successful response included failure details".to_owned(),
                )
            }
            _ if incomplete != (status == Some("incomplete")) => {
                TerminalOutcome::Error(
                    "Response event and status disagree".to_owned(),
                )
            }
            _ if !incomplete
                && !self
                    .calls
                    .matches_output(response.and_then(|r| r.get("output"))) =>
            {
                TerminalOutcome::Error(
                    "Completed response disagrees with streamed function calls"
                        .to_owned(),
                )
            }
            Some("completed") => TerminalOutcome::Done(DoneReason::Stop),
            Some("incomplete")
                if tool_call && incomplete_reason == Some("interrupted") =>
            {
                TerminalOutcome::Error("Interrupted function call".to_owned())
            }
            Some("incomplete") => map_incomplete(incomplete_reason),
            // Older providers omit status on a completed text response.
            None if !tool_call && status_absent => {
                TerminalOutcome::Done(DoneReason::Stop)
            }
            None => {
                TerminalOutcome::Error("Missing response status".to_owned())
            }
            Some(other) => TerminalOutcome::Error(format!(
                "Unexpected response status: {other}"
            )),
        };
        match outcome {
            TerminalOutcome::Done(reason) => {
                self.response.done(reason, tool_call, events)
            }
            TerminalOutcome::Error(message) => {
                self.response.fail(message, Class::Fatal, events);
            }
        }
    }

    fn handle_failed(
        &mut self,
        response: Option<&WireFailedResponse<'_>>,
        events: &mut Vec<AssistantEvent>,
    ) {
        let error_details = response.and_then(|r| match &r.error {
            FieldPresence::Present(details) => Some(details.as_ref()),
            FieldPresence::Absent => None,
        });
        self.response.error_code = error_details
            .flatten()
            .and_then(|e| e.code.as_str())
            .map(str::to_owned);
        let message = if let Some(details) = error_details {
            let code =
                details.and_then(|e| e.code.as_str()).unwrap_or("unknown");
            let msg = details
                .and_then(|e| e.message.as_str())
                .unwrap_or("no message");
            if refuses_model(msg, &self.response.model) {
                unavailable_model(&self.response.model)
            } else {
                format!("{code}: {msg}")
            }
        } else if let Some(reason) = response
            .and_then(|r| r.incomplete_details.as_ref())
            .and_then(|d| d.reason.as_str())
        {
            format!("incomplete: {reason}")
        } else {
            "Unknown error (no error details in response)".to_owned()
        };
        let class = classify(&Failure::Api {
            code: self.response.error_code.as_deref(),
            kind: error_details.flatten().and_then(|e| e.kind.as_str()),
            status: None,
        });
        self.response.fail(message, class, events);
    }

    fn handle_error(
        &mut self,
        nested_error: Option<&WireErrorDetails<'_>>,
        top_code: Option<&str>,
        top_message: Option<&str>,
        top_detail: Option<&str>,
        events: &mut Vec<AssistantEvent>,
    ) {
        // The server nests the details in `error`; pi's frames carry
        // them at the top.
        let (code, message, kind) = match nested_error {
            Some(details) => (
                details.code.as_str(),
                details
                    .message
                    .as_str()
                    .or_else(|| details.detail.as_str())
                    .or(top_detail)
                    .unwrap_or(""),
                details.kind.as_str(),
            ),
            None => (
                top_code,
                top_message.or(top_detail).unwrap_or(""),
                Some("error"),
            ),
        };
        self.response.error_code = code.map(str::to_owned);
        let code_text = code.unwrap_or("unknown");
        let class = classify(&Failure::Api {
            code,
            kind,
            status: self.error_status,
        });
        let message = if refuses_model(message, &self.response.model) {
            unavailable_model(&self.response.model)
        } else {
            format!("Error Code {code_text}: {message}")
        };
        self.response.fail(message, class, events);
    }
}

fn output_index(frame: &Value) -> Option<u64> {
    WireOutputIndex::deserialize(frame)
        .ok()
        .and_then(|wire| wire.output_index.as_u64())
}

/// `incomplete_details.reason` → the terminal outcome, per pi's
/// `mapStopReason`'s `"incomplete"` arm.
fn map_incomplete(reason: Option<&str>) -> TerminalOutcome {
    match reason {
        Some("max_output_tokens") => TerminalOutcome::Done(DoneReason::Length),
        // `response.interrupt` stopped it: what it kept is whole, as
        // Codex reads it (`codex-api/src/sse/responses.rs`).
        Some("interrupted") => TerminalOutcome::Done(DoneReason::Stop),
        Some(reason) => {
            TerminalOutcome::Error(format!("Response incomplete: {reason}"))
        }
        None => TerminalOutcome::Error(
            "Response incomplete without a provider reason".to_owned(),
        ),
    }
}

/// Encodes pi's `TextSignatureV1` (`encodeTextSignatureV1`,
/// `openai-responses-shared.ts:52`): the message item's id, and its
/// `phase` when the item has one. This is what a resend replays as the
/// item's `id` (see `responses::input::parse_text_signature`).
pub fn encode_text_signature_v1(item_id: &str, phase: Option<&str>) -> String {
    serde_json::to_string(&TextSignatureV1 {
        v: 1,
        id: item_id,
        phase,
    })
    .expect("a JSON object always serializes")
}

/// `finalizeResponse`'s usage mapping
/// (`openai-responses-shared.ts:596-612`); see the "Usage mapping"
/// section of the [module documentation](self).
pub(crate) fn parse_usage(usage: &Value) -> Usage {
    let wire = WireUsage::deserialize(usage).unwrap_or_default();
    let details = wire.input_tokens_details.as_ref();
    let cache_read =
        details.and_then(|d| d.cached_tokens.as_u64()).unwrap_or(0);
    let cache_write = details
        .and_then(|d| d.cache_write_tokens.as_u64())
        .unwrap_or(0);
    let input_tokens = wire.input_tokens.as_u64().unwrap_or(0);
    let reasoning = wire
        .output_tokens_details
        .as_ref()
        .and_then(|d| d.reasoning_tokens.as_u64());
    Usage {
        input: input_tokens
            .saturating_sub(cache_read)
            .saturating_sub(cache_write),
        output: wire.output_tokens.as_u64().unwrap_or(0),
        cache_read,
        cache_write,
        reasoning,
        total_tokens: wire.total_tokens.as_u64().unwrap_or(0),
        cost: UsageCost::default(),
    }
}

//! Streaming events for one assistant response, and the accumulator that
//! rebuilds the final message from them.
//!
//! This mirrors pi's `AssistantMessageEvent` (`packages/ai/src/types.ts`),
//! with one deliberate difference: pi attaches a shared, mutable `partial`
//! message to every event. Here each event owns only its delta, and
//! [`Accumulator`] rebuilds the message.
//!
//! A valid stream is `Start`, then any number of blocks, then exactly one
//! terminal event (`Done` or `Error`). A block is `*Start`, its `*Delta`s,
//! then `*End`, and blocks never overlap. Block indices count up from 0 in
//! the order blocks start.

pub(crate) mod response;

use crate::{
    message::{
        AssistantBlock,
        AssistantMessage,
        StopReason,
        TextContent,
        ThinkingContent,
        Timestamp,
        ToolCall,
        Usage,
    },
    retry::Class,
};

#[derive(Debug, Clone, PartialEq)]
pub enum AssistantEvent {
    Start {
        model: String,
        response_id: Option<String>,
        timestamp: Timestamp,
    },
    TextStart {
        index: usize,
    },
    TextDelta {
        index: usize,
        delta: String,
    },
    /// Carries the authoritative block, including its signature.
    TextEnd {
        index: usize,
        content: TextContent,
    },
    ThinkingStart {
        index: usize,
    },
    ThinkingDelta {
        index: usize,
        delta: String,
    },
    /// Carries the authoritative block, including the encrypted reasoning.
    ThinkingEnd {
        index: usize,
        content: ThinkingContent,
    },
    ToolCallStart {
        index: usize,
        id: String,
        name: String,
    },
    /// A fragment of the tool call's JSON arguments.
    ToolCallDelta {
        index: usize,
        delta: String,
    },
    /// Carries the authoritative tool call with its parsed arguments.
    ToolCallEnd {
        index: usize,
        tool_call: ToolCall,
    },
    Done {
        reason: DoneReason,
        usage: Usage,
        response_id: Option<String>,
    },
    Error {
        reason: ErrorReason,
        message: String,
        usage: Usage,
        /// Whether the turn may be retried, decided where the failure's
        /// code and timing are known (see [`crate::retry::classify`]).
        class: Class,
    },
}

impl AssistantEvent {
    /// Materialize a failure only once the route has been decided.
    pub(crate) fn failure(
        model: String,
        timestamp: Timestamp,
        class: Class,
        message: String,
        usage: Usage,
    ) -> [Self; 2] {
        [
            Self::Start {
                model,
                timestamp,
                response_id: None,
            },
            Self::Error {
                reason: ErrorReason::Error,
                message,
                usage,
                class,
            },
        ]
    }
}

/// How a successful response ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DoneReason {
    Stop,
    Length,
    ToolUse,
}

/// How a failed response ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorReason {
    Error,
    Aborted,
}

impl From<DoneReason> for StopReason {
    fn from(reason: DoneReason) -> Self {
        match reason {
            DoneReason::Stop => Self::Stop,
            DoneReason::Length => Self::Length,
            DoneReason::ToolUse => Self::ToolUse,
        }
    }
}

impl From<ErrorReason> for StopReason {
    fn from(reason: ErrorReason) -> Self {
        match reason {
            ErrorReason::Error => Self::Error,
            ErrorReason::Aborted => Self::Aborted,
        }
    }
}

/// An accepted fragment to forward after updating an [`Accumulator`].
/// Each string is the original delta. A tool call borrows its id from
/// the open block until the next update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delta<'a> {
    Text {
        index: usize,
        delta: String,
    },
    Thinking {
        index: usize,
        delta: String,
    },
    ToolCall {
        index: usize,
        id: &'a str,
        delta: String,
    },
}

/// Only a validated provider error can ask for recovery.
pub(crate) enum Update<'a> {
    Boundary,
    Fragment(Delta<'a>),
    Terminal,
    Failure(&'a AssistantMessage, Class),
}

/// An event that breaks the stream grammar.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("event {position}: {reason}")]
pub struct GrammarError {
    /// Position of the offending event in the stream, from 0.
    pub position: usize,
    pub reason: &'static str,
}

/// Rebuilds an [`AssistantMessage`] from a stream of events, checking the
/// stream grammar as it goes.
#[derive(Debug, Default)]
pub struct Accumulator {
    position: usize,
    message: Option<AssistantMessage>,
    open: Option<OpenBlock>,
    /// Raw JSON of the open tool call's arguments, as streamed so far.
    arguments: String,
    finished: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenBlock {
    Text(usize),
    Thinking(usize),
    ToolCall(usize),
}

impl Accumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies one event.
    pub fn push(&mut self, event: AssistantEvent) -> Result<(), GrammarError> {
        self.apply(event).map(drop)
    }

    /// The message so far. Blocks that are still open show the text
    /// streamed so far; an open tool call shows empty arguments.
    pub fn partial(&self) -> Option<&AssistantMessage> {
        self.message.as_ref()
    }

    /// Take the message so far, including an unfinished block. A caller
    /// keeping it after interruption must mark it failed before use.
    pub fn into_partial(self) -> Option<AssistantMessage> {
        self.message
    }

    /// The raw JSON arguments streamed so far for the open tool call.
    pub fn partial_arguments(&self) -> Option<&str> {
        matches!(self.open, Some(OpenBlock::ToolCall(_)))
            .then_some(self.arguments.as_str())
    }

    /// Whether a terminal event has been applied.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// What a response cut off mid-stream leaves to keep: its finished
    /// blocks, and the text of an open text block as streamed. An open
    /// thinking block (its reasoning comes at its end) or tool call (its
    /// arguments are partial) is dropped. It stops for its tool calls if
    /// it has any, and has no response id: nothing continues from a
    /// response that did not end. `None` when nothing is left.
    pub fn cut(self) -> Option<AssistantMessage> {
        let mut message = self.message?;
        match self.open {
            Some(OpenBlock::Thinking(index) | OpenBlock::ToolCall(index)) => {
                message.content.truncate(index);
            }
            Some(OpenBlock::Text(index)) => {
                if let Some(AssistantBlock::Text(text)) =
                    message.content.get(index)
                    && text.text.is_empty()
                {
                    message.content.truncate(index);
                }
            }
            None => {}
        }
        if message.content.is_empty() {
            return None;
        }
        message.stop_reason = if message
            .content
            .iter()
            .any(|block| matches!(block, AssistantBlock::ToolCall(_)))
        {
            StopReason::ToolUse
        } else {
            StopReason::Stop
        };
        message.response_id = None;
        message.error_message = None;
        Some(message)
    }

    /// The final message, once a terminal event has been applied.
    pub fn finish(self) -> Result<AssistantMessage, GrammarError> {
        match self.message {
            Some(message) if self.finished => Ok(message),
            _ => Err(GrammarError {
                position: self.position,
                reason: "stream ended without a terminal event",
            }),
        }
    }

    /// Apply an event and return its original delta for live subscribers.
    /// Block boundaries and terminal events return `None`. They transfer
    /// their data directly into the accumulated message.
    pub fn push_with_delta(
        &mut self,
        event: AssistantEvent,
    ) -> Result<Option<Delta<'_>>, GrammarError> {
        Ok(match self.apply(event)? {
            Update::Fragment(delta) => Some(delta),
            _ => None,
        })
    }

    pub(crate) fn apply(
        &mut self,
        event: AssistantEvent,
    ) -> Result<Update<'_>, GrammarError> {
        let position = self.position;
        self.position += 1;
        let fail = |reason| Err(GrammarError { position, reason });
        if self.finished {
            return fail("event after the terminal event");
        }
        let message = match &mut self.message {
            Some(message) => message,
            empty @ None => {
                let AssistantEvent::Start {
                    model,
                    response_id,
                    timestamp,
                } = event
                else {
                    return fail("stream must begin with Start");
                };
                *empty = Some(AssistantMessage {
                    content: Vec::new(),
                    model,
                    response_id,
                    usage: Usage::default(),
                    stop_reason: StopReason::Stop,
                    error_message: None,
                    timestamp,
                });
                return Ok(Update::Boundary);
            }
        };
        let next = message.content.len();

        match event {
            AssistantEvent::Start { .. } => fail("second Start"),

            AssistantEvent::TextStart { index } => {
                if self.open.is_some() || index != next {
                    return fail("TextStart out of sequence");
                }
                message.content.push(AssistantBlock::Text(TextContent {
                    text: String::new(),
                    text_signature: None,
                }));
                self.open = Some(OpenBlock::Text(index));
                Ok(Update::Boundary)
            }
            AssistantEvent::TextDelta { index, delta } => {
                if self.open != Some(OpenBlock::Text(index)) {
                    return fail("TextDelta for a block that is not open");
                }
                if let Some(AssistantBlock::Text(block)) =
                    message.content.last_mut()
                {
                    block.text.push_str(&delta);
                }
                Ok(Update::Fragment(Delta::Text { index, delta }))
            }
            AssistantEvent::TextEnd { index, content } => {
                if self.open != Some(OpenBlock::Text(index)) {
                    return fail("TextEnd for a block that is not open");
                }
                message.content[index] = AssistantBlock::Text(content);
                self.open = None;
                Ok(Update::Boundary)
            }

            AssistantEvent::ThinkingStart { index } => {
                if self.open.is_some() || index != next {
                    return fail("ThinkingStart out of sequence");
                }
                message.content.push(AssistantBlock::Thinking(
                    ThinkingContent {
                        thinking: String::new(),
                        thinking_signature: None,
                        redacted: None,
                    },
                ));
                self.open = Some(OpenBlock::Thinking(index));
                Ok(Update::Boundary)
            }
            AssistantEvent::ThinkingDelta { index, delta } => {
                if self.open != Some(OpenBlock::Thinking(index)) {
                    return fail("ThinkingDelta for a block that is not open");
                }
                if let Some(AssistantBlock::Thinking(block)) =
                    message.content.last_mut()
                {
                    block.thinking.push_str(&delta);
                }
                Ok(Update::Fragment(Delta::Thinking { index, delta }))
            }
            AssistantEvent::ThinkingEnd { index, content } => {
                if self.open != Some(OpenBlock::Thinking(index)) {
                    return fail("ThinkingEnd for a block that is not open");
                }
                message.content[index] = AssistantBlock::Thinking(content);
                self.open = None;
                Ok(Update::Boundary)
            }

            AssistantEvent::ToolCallStart { index, id, name } => {
                if self.open.is_some() || index != next {
                    return fail("ToolCallStart out of sequence");
                }
                message.content.push(AssistantBlock::ToolCall(ToolCall {
                    id,
                    name,
                    arguments: Default::default(),
                    arguments_error: None,
                }));
                self.arguments.clear();
                self.open = Some(OpenBlock::ToolCall(index));
                Ok(Update::Boundary)
            }
            AssistantEvent::ToolCallDelta { index, delta } => {
                if self.open != Some(OpenBlock::ToolCall(index)) {
                    return fail("ToolCallDelta for a block that is not open");
                }
                let Some(AssistantBlock::ToolCall(call)) =
                    message.content.last()
                else {
                    return fail("missing open tool call");
                };
                self.arguments.push_str(&delta);
                Ok(Update::Fragment(Delta::ToolCall {
                    index,
                    id: &call.id,
                    delta,
                }))
            }
            AssistantEvent::ToolCallEnd { index, tool_call } => {
                if self.open != Some(OpenBlock::ToolCall(index)) {
                    return fail("ToolCallEnd for a block that is not open");
                }
                message.content[index] = AssistantBlock::ToolCall(tool_call);
                self.arguments.clear();
                self.open = None;
                Ok(Update::Boundary)
            }

            AssistantEvent::Done {
                reason,
                usage,
                response_id,
            } => {
                if self.open.is_some() {
                    return fail("Done while a block is open");
                }
                message.stop_reason = reason.into();
                message.usage = usage;
                if response_id.is_some() {
                    message.response_id = response_id;
                }
                self.finished = true;
                Ok(Update::Terminal)
            }
            AssistantEvent::Error {
                reason,
                message: error,
                usage,
                class,
            } => {
                // An error may cut a block off mid-stream; the partial block
                // stays in the message, as it does in pi. It stays open, so
                // that `cut` still drops it.
                message.stop_reason = reason.into();
                message.error_message = Some(error);
                message.usage = usage;
                self.finished = true;
                Ok(match reason {
                    ErrorReason::Error => Update::Failure(message, class),
                    ErrorReason::Aborted => Update::Terminal,
                })
            }
        }
    }
}

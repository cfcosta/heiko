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
    /// A provider can report usage even on a terminal that breaks the grammar.
    pub(crate) fn terminal_usage(&self) -> Option<&Usage> {
        match self {
            Self::Done { usage, .. } | Self::Error { usage, .. } => Some(usage),
            _ => None,
        }
    }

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
    grammar: Grammar,
    message: Option<AssistantMessage>,
    /// Reuse the streamed preview after an authoritative block replaces it.
    /// While a tool call is open this holds its raw argument fragments.
    buffer: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenBlock {
    Text(usize),
    Thinking(usize),
    ToolCall(usize),
}

/// Borrowed validation is shared by live assembly and socket continuation.
/// Only accepted events can change the current block.
#[derive(Debug, Default)]
pub(crate) struct Grammar {
    position: usize,
    pub(crate) phase: response::Phase,
    next: usize,
    open: Option<OpenBlock>,
}

impl Grammar {
    #[inline]
    pub(crate) fn check(
        &mut self,
        event: &AssistantEvent,
    ) -> Result<(), GrammarError> {
        use AssistantEvent::*;
        use OpenBlock::*;
        use response::Phase::*;

        let position = self.position;
        self.position += 1;
        let fail = |reason| Err(GrammarError { position, reason });
        let opening = |index| self.open.is_none() && index == self.next;
        match *event {
            _ if self.phase == Finished => {
                return fail("event after the terminal event");
            }
            Start { .. } if self.phase == Opening => self.phase = Streaming,
            _ if self.phase == Opening => {
                return fail("stream must begin with Start");
            }
            Start { .. } => return fail("second Start"),
            TextStart { index } if opening(index) => {
                self.open = Some(Text(index))
            }
            ThinkingStart { index } if opening(index) => {
                self.open = Some(Thinking(index))
            }
            ToolCallStart { index, .. } if opening(index) => {
                self.open = Some(ToolCall(index))
            }
            TextStart { .. } => return fail("TextStart out of sequence"),
            ThinkingStart { .. } => {
                return fail("ThinkingStart out of sequence");
            }
            ToolCallStart { .. } => {
                return fail("ToolCallStart out of sequence");
            }
            TextDelta { index, .. } if self.open != Some(Text(index)) => {
                return fail("TextDelta for a block that is not open");
            }
            ThinkingDelta { index, .. }
                if self.open != Some(Thinking(index)) =>
            {
                return fail("ThinkingDelta for a block that is not open");
            }
            ToolCallDelta { index, .. }
                if self.open != Some(ToolCall(index)) =>
            {
                return fail("ToolCallDelta for a block that is not open");
            }
            TextDelta { .. } | ThinkingDelta { .. } | ToolCallDelta { .. } => {}
            TextEnd { index, .. } if self.open != Some(Text(index)) => {
                return fail("TextEnd for a block that is not open");
            }
            ThinkingEnd { index, .. } if self.open != Some(Thinking(index)) => {
                return fail("ThinkingEnd for a block that is not open");
            }
            ToolCallEnd { index, .. } if self.open != Some(ToolCall(index)) => {
                return fail("ToolCallEnd for a block that is not open");
            }
            TextEnd { .. } | ThinkingEnd { .. } | ToolCallEnd { .. } => {
                self.open = None;
                self.next += 1;
            }
            Done { .. } if self.open.is_some() => {
                return fail("Done while a block is open");
            }
            Done { .. } | Error { .. } => self.phase = Finished,
        }
        Ok(())
    }
}

impl Accumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies one event.
    pub fn push(&mut self, event: AssistantEvent) -> Result<(), GrammarError> {
        self.push_with_delta(event).map(drop)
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
        matches!(self.grammar.open, Some(OpenBlock::ToolCall(_)))
            .then_some(self.buffer.as_str())
    }

    /// Whether a terminal event has been applied.
    pub fn is_finished(&self) -> bool {
        self.grammar.phase == response::Phase::Finished
    }

    /// What a response cut off mid-stream leaves to keep: its finished
    /// blocks, and the text of an open text block as streamed. An open
    /// thinking block (its reasoning comes at its end) or tool call (its
    /// arguments are partial) is dropped. It stops for its tool calls if
    /// it has any, and has no response id: nothing continues from a
    /// response that did not end. `None` when nothing is left.
    pub fn cut(self) -> Option<AssistantMessage> {
        let mut message = self.message?;
        match self.grammar.open {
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
            Some(message)
                if self.grammar.phase == response::Phase::Finished =>
            {
                Ok(message)
            }
            _ => Err(GrammarError {
                position: self.grammar.position,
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
        Ok(match self.apply(event, |error, _| error)? {
            Update::Fragment(delta) => Some(delta),
            _ => None,
        })
    }

    pub(crate) fn apply<E>(
        &mut self,
        event: AssistantEvent,
        invalid: impl FnOnce(GrammarError, &AssistantEvent) -> E,
    ) -> Result<Update<'_>, E> {
        self.grammar
            .check(&event)
            .map_err(|error| invalid(error, &event))?;
        if let AssistantEvent::Start {
            model,
            response_id,
            timestamp,
        } = event
        {
            self.message = Some(AssistantMessage {
                model,
                timestamp,
                response_id,
                content: Vec::new(),
                usage: Usage::default(),
                stop_reason: StopReason::Stop,
                error_message: None,
            });
            return Ok(Update::Boundary);
        }
        let message = self.message.as_mut().expect("validated Start");
        let mut close = |index: usize, block| {
            let slot = &mut message.content[index];
            match slot {
                AssistantBlock::Text(text) => {
                    self.buffer = std::mem::take(&mut text.text)
                }
                AssistantBlock::Thinking(text) => {
                    self.buffer = std::mem::take(&mut text.thinking)
                }
                AssistantBlock::ToolCall(_) => {}
            }
            // A large preview must not pin its entire allocation if a
            // later, much shorter block is interrupted and kept.
            if self.buffer.capacity() > 64 * 1024 {
                self.buffer = String::new();
            } else {
                self.buffer.clear();
            }
            *slot = block;
            Ok(Update::Boundary)
        };
        match event {
            AssistantEvent::Start { .. } => unreachable!("handled above"),
            AssistantEvent::TextStart { .. } => {
                message.content.push(AssistantBlock::Text(TextContent {
                    text: std::mem::take(&mut self.buffer),
                    text_signature: None,
                }));
                Ok(Update::Boundary)
            }
            AssistantEvent::TextDelta { index, delta } => {
                if let Some(AssistantBlock::Text(block)) =
                    message.content.last_mut()
                {
                    block.text.push_str(&delta);
                }
                Ok(Update::Fragment(Delta::Text { index, delta }))
            }
            AssistantEvent::TextEnd { index, content } => {
                close(index, AssistantBlock::Text(content))
            }

            AssistantEvent::ThinkingStart { .. } => {
                message.content.push(AssistantBlock::Thinking(
                    ThinkingContent {
                        thinking: std::mem::take(&mut self.buffer),
                        thinking_signature: None,
                        redacted: None,
                    },
                ));
                Ok(Update::Boundary)
            }
            AssistantEvent::ThinkingDelta { index, delta } => {
                if let Some(AssistantBlock::Thinking(block)) =
                    message.content.last_mut()
                {
                    block.thinking.push_str(&delta);
                }
                Ok(Update::Fragment(Delta::Thinking { index, delta }))
            }
            AssistantEvent::ThinkingEnd { index, content } => {
                close(index, AssistantBlock::Thinking(content))
            }

            AssistantEvent::ToolCallStart { id, name, .. } => {
                message.content.push(AssistantBlock::ToolCall(ToolCall {
                    id,
                    name,
                    arguments: Default::default(),
                    arguments_error: None,
                }));
                Ok(Update::Boundary)
            }
            AssistantEvent::ToolCallDelta { index, delta } => {
                let Some(AssistantBlock::ToolCall(call)) =
                    message.content.last()
                else {
                    unreachable!("validated tool call");
                };
                self.buffer.push_str(&delta);
                Ok(Update::Fragment(Delta::ToolCall {
                    index,
                    id: &call.id,
                    delta,
                }))
            }
            AssistantEvent::ToolCallEnd { index, tool_call } => {
                close(index, AssistantBlock::ToolCall(tool_call))
            }

            AssistantEvent::Done {
                reason,
                usage,
                response_id,
            } => {
                message.stop_reason = reason.into();
                message.usage = usage;
                if response_id.is_some() {
                    message.response_id = response_id;
                }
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
                Ok(match reason {
                    ErrorReason::Error => Update::Failure(message, class),
                    ErrorReason::Aborted => Update::Terminal,
                })
            }
        }
    }
}

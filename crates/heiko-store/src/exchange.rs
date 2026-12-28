//! Parse the call/result grammar at the log and plugin boundaries.
//! A session stores the resulting associations alongside its flat rows.
//! Borrowing a message slice for a provider never requires flattening it again.

use std::{borrow::Borrow, collections::BTreeMap, ops::Range};

use heiko_messages::{
    AssistantMessage,
    Message,
    StopReason,
    ToolCall,
    ToolResultMessage,
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExchangeError {
    #[error("it is empty")]
    Empty,
    #[error("duplicate tool call {0} in one assistant message")]
    Duplicate(String),
    #[error("tool batch expected {expected} outcomes, received {found}")]
    Outcomes { expected: usize, found: usize },
    #[error("tool call {0} has no result")]
    Missing(String),
    #[error("tool result {0} has no call before it")]
    Orphan(String),
    #[error(
        "tool result {id} came from {found} but the call was for {expected}"
    )]
    WrongTool {
        id: String,
        found: String,
        expected: String,
    },
}

/// A failed response can contain streamed call fragments that never ran,
/// or a complete batch whose external runtime was interrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangeKind {
    User,
    Reply,
    Tools,
    Interrupted,
}

/// Result offsets in call order. The log keeps arrival order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Group {
    pub rows: Range<usize>,
    pub kind: ExchangeKind,
    results: Box<[usize]>,
}

/// One immutable exchange in the session that owns it.
#[derive(Clone, Copy, Debug)]
pub struct Exchange<'a> {
    pub(crate) group: &'a Group,
    pub(crate) messages: &'a [Message],
}

/// A call and the result that closed it, within one assistant response.
#[derive(Clone, Copy, Debug)]
pub struct CompletedCall<'a> {
    call: &'a ToolCall,
    result: &'a ToolResultMessage,
}

impl<'a> CompletedCall<'a> {
    pub fn call(self) -> &'a ToolCall {
        self.call
    }

    pub fn result(self) -> &'a ToolResultMessage {
        self.result
    }

    /// Pair the calls in the first exchange of a raw timeline. Only the
    /// immediately following results can answer them. This also works on
    /// borrowed rows interleaved with plugin records in the source log.
    pub fn parse<M: Borrow<Message>>(
        rows: &'a [M],
    ) -> Result<Vec<Self>, ExchangeError> {
        let group = Group::parse(rows, 0)?;
        Ok(group.completed(rows).collect())
    }
}

impl<'a> Exchange<'a> {
    pub fn kind(self) -> ExchangeKind {
        self.group.kind
    }

    pub fn rows(self) -> Range<usize> {
        self.group.rows.clone()
    }

    pub fn messages(self) -> &'a [Message] {
        &self.messages[self.rows()]
    }

    pub fn head(self) -> &'a Message {
        &self.messages[self.group.rows.start]
    }

    /// Only calls that actually have outcomes. The reply and results
    /// remain in their original order in `messages()`.
    pub fn calls(self) -> impl Iterator<Item = CompletedCall<'a>> {
        self.group.completed(self.messages)
    }
}

impl Group {
    pub(crate) fn at(&self, start: usize) -> Self {
        Self {
            rows: start..start + self.rows.len(),
            ..self.clone()
        }
    }

    fn completed<'a, 'b: 'a, M: Borrow<Message>>(
        &'a self,
        rows: &'b [M],
    ) -> impl Iterator<Item = CompletedCall<'b>> + 'a {
        self.calls(rows).map(move |(call, row)| {
            let Message::ToolResult(result) = rows[row].borrow() else {
                unreachable!("a parsed result belongs to this call")
            };
            CompletedCall { call, result }
        })
    }

    pub(crate) fn calls<'a, 'b: 'a, M: Borrow<Message>>(
        &'a self,
        rows: &'b [M],
    ) -> impl Iterator<Item = (&'b ToolCall, usize)> + 'a {
        let answer = match rows[self.rows.start].borrow() {
            Message::Assistant(answer) => Some(answer),
            _ => None,
        };
        answer
            .into_iter()
            .flat_map(AssistantMessage::tool_calls)
            .zip(self.results.iter().map(|offset| self.rows.start + offset))
    }

    pub(crate) fn parse<M: Borrow<Message>>(
        rows: &[M],
        start: usize,
    ) -> Result<Self, ExchangeError> {
        let mut end = start + 1;
        let first = rows.get(start).ok_or(ExchangeError::Empty)?.borrow();
        let mut results = Vec::new();
        let kind = match first {
            Message::User(_) => ExchangeKind::User,
            Message::ToolResult(result) => {
                return Err(ExchangeError::Orphan(result.tool_call_id.clone()));
            }
            Message::Assistant(answer) => {
                let interrupted = answer.interrupted();
                // On native cancellation the provider may have emitted
                // incomplete blocks. None of those calls was dispatched.
                // External tools can already have run. Then every start,
                // including a cancelled one, owns a result.
                if !interrupted
                    || matches!(
                        rows.get(end).map(Borrow::borrow),
                        Some(Message::ToolResult(_))
                    )
                {
                    let mut open = calls(answer)?;
                    results.resize(open.len(), 0);
                    while let Some(Message::ToolResult(result)) =
                        rows.get(end).map(Borrow::borrow)
                    {
                        let id = &result.tool_call_id;
                        let (nth, expected) = open
                            .remove(id)
                            .ok_or_else(|| ExchangeError::Orphan(id.clone()))?;
                        if &result.tool_name != expected {
                            return Err(ExchangeError::WrongTool {
                                id: id.clone(),
                                found: result.tool_name.clone(),
                                expected: expected.clone(),
                            });
                        }
                        results[nth] = end - start;
                        end += 1;
                    }
                    if let Some((id, _)) = open.first_key_value() {
                        return Err(ExchangeError::Missing((*id).clone()));
                    }
                }
                if interrupted {
                    ExchangeKind::Interrupted
                } else if results.is_empty() {
                    ExchangeKind::Reply
                } else {
                    ExchangeKind::Tools
                }
            }
        };
        Ok(Self {
            rows: start..end,
            kind,
            results: results.into_boxed_slice(),
        })
    }

    pub(crate) fn user(start: usize) -> Self {
        Self {
            rows: start..start + 1,
            kind: ExchangeKind::User,
            results: Box::default(),
        }
    }

    pub(crate) fn parse_from<M: Borrow<Message>>(
        rows: &[M],
        mut start: usize,
        groups: &mut Vec<Self>,
    ) -> Result<(), ExchangeError> {
        while start < rows.len() {
            let group = Self::parse(rows, start)?;
            start = group.rows.end;
            groups.push(group);
        }
        Ok(())
    }
}

/// Call IDs are local to one answer. Parse them before running any tool,
/// and use the same rule for rows restored from the log.
fn calls(
    answer: &AssistantMessage,
) -> Result<BTreeMap<&String, (usize, &String)>, ExchangeError> {
    let mut open = BTreeMap::new();
    for (nth, call) in answer.tool_calls().enumerate() {
        if open.insert(&call.id, (nth, &call.name)).is_some() {
            return Err(ExchangeError::Duplicate(call.id.clone()));
        }
    }
    Ok(open)
}

/// A native response can be committed immediately or owns a nonempty
/// batch. Interrupted responses, including malformed provider output,
/// never grant permission to execute the calls in their partial blocks.
pub enum Turn {
    Closed(ClosedTurn),
    Tools(PendingTools),
}

impl Turn {
    pub fn from_response(mut answer: AssistantMessage) -> Self {
        if !answer.interrupted() {
            match calls(&answer) {
                Ok(open) if !open.is_empty() => {
                    let count = open.len();
                    return Self::Tools(PendingTools { answer, count });
                }
                Ok(_) => {}
                Err(error) => {
                    answer.stop_reason = StopReason::Error;
                    answer.error_message = Some(error.to_string());
                }
            }
        }
        let kind = if answer.interrupted() {
            ExchangeKind::Interrupted
        } else {
            ExchangeKind::Reply
        };
        Self::Closed(ClosedTurn {
            messages: vec![Message::Assistant(answer)],
            group: Group {
                rows: 0..1,
                kind,
                results: Box::default(),
            },
        })
    }
}

/// A batch owns the answer it came from. Its outcomes carry no caller-
/// supplied IDs or names. The corresponding request provides both.
pub struct PendingTools {
    answer: AssistantMessage,
    count: usize,
}

/// One tool's contribution to the log, before binding it to its call.
pub struct ToolOutcome {
    pub content: Vec<heiko_messages::InputBlock>,
    pub details: Option<serde_json::Value>,
    pub is_error: bool,
    pub timestamp: heiko_messages::Timestamp,
}

impl ToolOutcome {
    fn for_call(self, call: &ToolCall) -> ToolResultMessage {
        ToolResultMessage {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            content: self.content,
            details: self.details,
            meter: None,
            is_error: self.is_error,
            timestamp: self.timestamp,
        }
    }
}

impl PendingTools {
    pub fn answer(&self) -> &AssistantMessage {
        &self.answer
    }

    pub fn count(&self) -> usize {
        self.count
    }

    /// The native scheduler returns outcomes in submission order.
    pub fn close(
        self,
        outcomes: Vec<ToolOutcome>,
    ) -> Result<ClosedTurn, ExchangeError> {
        if outcomes.len() != self.count {
            return Err(ExchangeError::Outcomes {
                expected: self.count,
                found: outcomes.len(),
            });
        }
        let mut messages = Vec::with_capacity(1 + self.count);
        messages.extend(self.answer.tool_calls().zip(outcomes).map(
            |(call, outcome)| Message::ToolResult(outcome.for_call(call)),
        ));
        messages.insert(0, Message::Assistant(self.answer));
        let group = Group {
            rows: 0..messages.len(),
            kind: ExchangeKind::Tools,
            results: (1..messages.len()).collect(),
        };
        Ok(ClosedTurn { messages, group })
    }
}

/// An assistant response closed for persistence. There is no standalone
/// result append. A cut with no finished blocks can charge a turn without
/// adding an exchange.
#[derive(Debug)]
pub struct ClosedTurn {
    pub(crate) messages: Vec<Message>,
    pub(crate) group: Group,
}

impl ClosedTurn {
    pub fn close(
        answer: AssistantMessage,
        results: Vec<ToolResultMessage>,
    ) -> Result<Self, ExchangeError> {
        let mut messages = Vec::with_capacity(1 + results.len());
        messages.push(Message::Assistant(answer));
        messages.extend(results.into_iter().map(Message::ToolResult));
        let group = Group::parse(&messages, 0)?;
        Ok(Self { messages, group })
    }

    pub fn exchange(&self) -> Exchange<'_> {
        Exchange {
            messages: &self.messages,
            group: &self.group,
        }
    }

    pub fn answer(&self) -> &AssistantMessage {
        let Message::Assistant(answer) = &self.messages[0] else {
            unreachable!("a closed turn starts with its assistant")
        };
        answer
    }

    /// Metering is the only decoration added after closure.
    pub fn set_meter(&mut self, meter: String) {
        if let Some(Message::ToolResult(last)) = self.messages.last_mut() {
            last.meter = Some(meter);
        }
    }
}

/// A nonempty slice of raw rows, parsed at an interface boundary.
/// For a restored session use [`crate::Transcript::exchanges`] directly.
#[derive(Debug)]
pub struct Exchanges {
    groups: Vec<Group>,
}

impl Exchanges {
    pub fn parse<M: Borrow<Message>>(
        messages: &[M],
    ) -> Result<Self, ExchangeError> {
        if messages.is_empty() {
            return Err(ExchangeError::Empty);
        }
        let mut groups = Vec::new();
        Group::parse_from(messages, 0, &mut groups)?;
        Ok(Self { groups })
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = Range<usize>> + '_ {
        self.groups.iter().map(|group| group.rows.clone())
    }

    pub fn last(&self) -> Range<usize> {
        self.groups.last().expect("nonempty exchanges").rows.clone()
    }
}

#[cfg(test)]
mod tests;

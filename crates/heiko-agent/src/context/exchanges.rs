use std::{borrow::Borrow, collections::BTreeMap, ops::Range};

use heiko_ai::message::{Message, StopReason};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExchangeError {
    #[error("it is empty")]
    Empty,
    #[error("duplicate tool call {0} in one assistant message")]
    Duplicate(String),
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

/// Closed units of a working transcript. A user message or a plain
/// assistant reply occupies one row. A completed assistant request owns
/// its entire batch of results, irrespective of their arrival order.
#[derive(Debug)]
pub struct Exchanges {
    earlier: Vec<Range<usize>>,
    last: Range<usize>,
}

impl Exchanges {
    pub fn parse<M: Borrow<Message>>(
        messages: &[M],
    ) -> Result<Self, ExchangeError> {
        let mut earlier = Vec::new();
        let mut start = 0;
        loop {
            let mut open = BTreeMap::new();
            match messages.get(start).ok_or(ExchangeError::Empty)?.borrow() {
                Message::Assistant(answer)
                    if !matches!(
                        answer.stop_reason,
                        StopReason::Error | StopReason::Aborted
                    ) =>
                {
                    for call in answer.tool_calls() {
                        if open.insert(&call.id, &call.name).is_some() {
                            return Err(ExchangeError::Duplicate(
                                call.id.clone(),
                            ));
                        }
                    }
                }
                Message::ToolResult(result) => {
                    return Err(ExchangeError::Orphan(
                        result.tool_call_id.clone(),
                    ));
                }
                _ => {}
            }
            let mut end = start + 1;
            while let Some(Message::ToolResult(result)) =
                messages.get(end).map(Borrow::borrow)
            {
                let id = &result.tool_call_id;
                let expected = open
                    .remove(id)
                    .ok_or_else(|| ExchangeError::Orphan(id.clone()))?;
                if &result.tool_name != expected {
                    return Err(ExchangeError::WrongTool {
                        id: id.clone(),
                        found: result.tool_name.clone(),
                        expected: expected.clone(),
                    });
                }
                end += 1;
            }
            if let Some((id, _)) = open.first_key_value() {
                return Err(ExchangeError::Missing((*id).clone()));
            }
            if end == messages.len() {
                return Ok(Self {
                    earlier,
                    last: start..end,
                });
            }
            earlier.push(start..end);
            start = end;
        }
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = Range<usize>> + '_ {
        self.earlier
            .iter()
            .cloned()
            .chain(std::iter::once(self.last.clone()))
    }

    pub fn last(&self) -> Range<usize> {
        self.last.clone()
    }
}

//! Projection of the append-only log. Private plugin rows never advance the
//! context revision. A retained message keeps its original ID across edits.

use std::ops::Deref;

use serde::{Deserialize, Serialize};

use crate::{Entry, Message, Result, Slot, StoreError, Trigger};

#[derive(
    Debug, Copy, Clone, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Revision(pub usize);

#[derive(
    Debug,
    Copy,
    Clone,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct MessageId(pub usize);

/// The session-local identities of the messages in a working view. The
/// high-water mark includes every message that was subsequently removed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Positions {
    revision: Revision,
    issued: usize,
    ids: Vec<MessageId>,
}

impl Positions {
    pub fn revision(&self) -> Revision {
        self.revision
    }

    pub fn ids(&self) -> &[MessageId] {
        &self.ids
    }

    pub fn append(&mut self, count: usize) {
        self.revision.0 += count;
        self.ids
            .extend((1..=count).map(|n| MessageId(self.issued + n)));
        self.issued += count;
    }

    pub fn revised(&self, slots: &[Slot]) -> Result<Self> {
        let mut issued = self.issued;
        let ids = project(slots, self.ids.iter().copied(), |_| {
            issued += 1;
            MessageId(issued)
        })?;
        Ok(Self {
            revision: Revision(self.revision.0 + 1),
            issued,
            ids,
        })
    }
}

/// Retained indices must move forward. The same operation selects
/// message identities, model input and the origins of composed edits.
pub fn project<'a, T>(
    slots: &'a [Slot],
    mut before: impl Iterator<Item = T>,
    mut insert: impl FnMut(&'a Message) -> T,
) -> Result<Vec<T>> {
    let mut first = 0;
    let mut next = Vec::with_capacity(slots.len());
    for slot in slots {
        match slot {
            Slot::Keep(index) => {
                let message = index
                    .checked_sub(first)
                    .and_then(|skip| before.nth(skip))
                    .ok_or_else(|| {
                    StoreError::CorruptHistory(format!(
                        "rewrite cannot keep message {index} starting at {first}"
                    ))
                })?;
                first = *index + 1;
                next.push(message);
            }
            Slot::Insert(message) => next.push(insert(message)),
        }
    }
    Ok(next)
}

#[derive(Debug, Clone, PartialEq)]
pub struct LastEdit {
    pub plugin: String,
    pub details: serde_json::Value,
    pub trigger: Trigger,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transcript {
    messages: Vec<Message>,
    positions: Positions,
    latest: Option<LastEdit>,
}

impl Transcript {
    pub fn replay(entries: impl IntoIterator<Item = Entry>) -> Result<Self> {
        let mut view = Self::default();
        for entry in entries {
            match entry {
                Entry::Plugin { .. } => {}
                Entry::Message(message) => {
                    view.positions.append(1);
                    view.messages.push(message);
                }
                Entry::Context { plugin, edit } => {
                    if edit.base != view.positions.revision() {
                        return Err(StoreError::CorruptHistory(
                            "context edit targets a different revision".into(),
                        ));
                    }
                    view.positions = view.positions.revised(&edit.slots)?;
                    view.messages = project(
                        &edit.slots,
                        view.messages.into_iter(),
                        Message::clone,
                    )?;
                    view.latest = Some(LastEdit {
                        plugin,
                        details: edit.details,
                        trigger: edit.trigger,
                    });
                }
            }
        }
        Ok(view)
    }

    pub fn positions(&self) -> &Positions {
        &self.positions
    }
    pub fn latest(&self) -> Option<&LastEdit> {
        self.latest.as_ref()
    }
    pub fn into_parts(self) -> (Vec<Message>, Positions, Option<LastEdit>) {
        (self.messages, self.positions, self.latest)
    }
    pub fn into_messages(self) -> Vec<Message> {
        self.messages
    }
}

impl Deref for Transcript {
    type Target = [Message];
    fn deref(&self) -> &Self::Target {
        &self.messages
    }
}

#[cfg(test)]
mod tests {
    use heiko_messages::{UserContent, UserMessage};

    use super::*;
    use crate::ContextEdit;

    fn message() -> Message {
        Message::User(UserMessage {
            content: UserContent::Text("same".into()),
            timestamp: 42,
        })
    }

    #[test]
    fn identical_messages_keep_distinct_ids_across_edits() {
        let edit = |base, slots| Entry::Context {
            plugin: "tools".into(),
            edit: ContextEdit {
                base: Revision(base),
                slots,
                details: serde_json::Value::Null,
                tokens_before: 1,
                tokens_after: 1,
                trigger: Trigger::Model,
            },
        };
        let view = Transcript::replay([
            Entry::Message(message()),
            Entry::Message(message()),
            Entry::Plugin {
                plugin: "effort".into(),
                body: "{}".into(),
            },
            edit(2, vec![Slot::Keep(1), Slot::insert(message())]),
            edit(3, vec![Slot::insert(message()), Slot::Keep(0)]),
            Entry::Message(message()),
        ])
        .unwrap();
        assert_eq!(
            view.positions().ids(),
            [MessageId(4), MessageId(2), MessageId(5)]
        );
        assert_eq!(view.positions().revision(), Revision(5));
        assert_eq!(&view[..], vec![message(); 3]);
    }

    #[test]
    fn a_retained_index_can_only_move_forward() {
        let mut pos = Positions::default();
        pos.append(2);
        for indices in [vec![0, 0], vec![1, 0], vec![2], vec![usize::MAX]] {
            let slots = indices.into_iter().map(Slot::Keep).collect::<Vec<_>>();
            assert!(pos.revised(&slots).is_err());
            assert_eq!(pos.ids(), [MessageId(1), MessageId(2)]);
        }
    }
}

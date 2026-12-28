//! Projection of the append-only log. Private plugin rows never advance the
//! context revision. A retained message keeps its original ID across edits.

use std::ops::Deref;

use heiko_messages::{
    AssistantBlock,
    UserMessage,
    history::Transcript as Buffer,
};
use serde::{Deserialize, Serialize};

use crate::{
    Entry,
    Message,
    Result,
    Slot,
    StoreError,
    Trigger,
    exchange::{ClosedTurn, Exchange, Group},
};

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

    fn append(&mut self, count: usize) {
        self.revision.0 += count;
        self.ids
            .extend((1..=count).map(|n| MessageId(self.issued + n)));
        self.issued += count;
    }

    fn revised(&self, slots: &[Slot]) -> Result<Self> {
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

/// The effective session history. Only user messages and closed turns
/// can be appended. Every edit carries the result of parsing its new
/// exchanges, including the original identity of retained rows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transcript {
    messages: Buffer,
    groups: Vec<Group>,
    positions: Positions,
    latest: Option<LastEdit>,
}

/// Compile a row proposal against the actual exchanges it was offered.
/// Matching by provider ID after dropping rows can silently splice the
/// result of a later call onto an earlier call with the same ID.
fn layout(
    before: &Transcript,
    rows: &[&Message],
    slots: &[Slot],
) -> Result<Vec<Group>> {
    let source = |row| {
        &before.groups[before.groups.partition_point(|g| g.rows.end <= row)]
    };
    let mut groups = Vec::new();
    let mut at = 0;
    while at < slots.len() {
        // Whole retained exchanges already have their call associations.
        if let Slot::Keep(row) = slots[at] {
            let old = source(row);
            let end = at + old.rows.len();
            if row == old.rows.start
                && slots.get(at..end).is_some_and(|kept| {
                    kept.iter()
                        .zip(old.rows.clone())
                        .all(|(slot, i)| *slot == Slot::Keep(i))
                })
            {
                groups.push(old.at(at));
                at = end;
                continue;
            }
        }
        let group = Group::parse(rows, at)?;
        let mut kept =
            slots[group.rows.clone()]
                .iter()
                .filter_map(|slot| match slot {
                    Slot::Keep(row) => Some(*row),
                    Slot::Insert(_) => None,
                });
        if let Some(first) = kept.next() {
            let old = source(first);
            if kept.any(|row| !old.rows.contains(&row)) {
                return Err(StoreError::CorruptHistory(
                    "rewrite combines rows from different tool exchanges"
                        .into(),
                ));
            }
            // Replacing the assistant to prune calls must not turn an
            // interrupted result into model input, or hide a completed one.
            if old.kind != group.kind {
                return Err(StoreError::CorruptHistory(
                    "rewrite changed the interruption status of a retained result".into(),
                ));
            }
            match &slots[at] {
                Slot::Keep(_) if old.rows.len() != group.rows.len() => {
                    return Err(StoreError::CorruptHistory(
                        "rewrite changed whether an interrupted call ran"
                            .into(),
                    ));
                }
                // Pruning may replace an assistant to omit selected calls.
                // Every retained result must still answer its original call.
                Slot::Insert(_) => {
                    let calls = old
                        .calls(before)
                        .map(|(call, row)| (row, call))
                        .collect::<std::collections::BTreeMap<_, _>>();
                    for (call, row) in group.calls(rows) {
                        if let Slot::Keep(i) = slots[row]
                            && calls.get(&i) != Some(&call)
                        {
                            return Err(StoreError::CorruptHistory(format!(
                                "rewrite changed the call for retained result {}",
                                call.id
                            )));
                        }
                    }
                }
                _ => {}
            }
        }
        at = group.rows.end;
        groups.push(group);
    }
    Ok(groups)
}

/// An edit bound to the exact transcript and slots that were parsed.
/// Retained bodies stay borrowed until the caller needs the next view.
pub struct Projection<'a> {
    rows: Vec<&'a Message>,
    groups: Vec<Group>,
    positions: Positions,
}

impl Projection<'_> {
    /// Every slot and association is already resolved. The original rows
    /// remain available to the plugins observing the committed rewrite.
    /// Supply the metadata being stored with the edit, or None for a preview.
    pub fn materialize(self, latest: Option<LastEdit>) -> Transcript {
        Transcript {
            messages: self.rows.into_iter().cloned().collect::<Vec<_>>().into(),
            groups: self.groups,
            positions: self.positions,
            latest,
        }
    }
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
                    view.parse_tail()?;
                    let Projection {
                        groups, positions, ..
                    } = view.projection(&edit.slots)?;
                    view.groups = groups;
                    view.positions = positions;
                    view.messages = project(
                        &edit.slots,
                        view.messages.into_messages().into_iter(),
                        Message::clone,
                    )?
                    .into();
                    view.latest = Some(LastEdit {
                        plugin,
                        details: edit.details,
                        trigger: edit.trigger,
                    });
                }
            }
        }
        view.parse_tail()?;
        Ok(view)
    }

    fn parse_tail(&mut self) -> Result<()> {
        let start = self.groups.last().map_or(0, |group| group.rows.end);
        Ok(Group::parse_from(&self.messages, start, &mut self.groups)?)
    }

    /// Reject a malformed proposal before copying retained message bodies
    /// or publishing any archive it would require.
    pub fn projection<'a>(
        &'a self,
        slots: &'a [Slot],
    ) -> Result<Projection<'a>> {
        // The ID selection proves every kept row is in range and strictly
        // increasing. The message buffer has exactly one row per ID.
        let positions = self.positions.revised(slots)?;
        let rows = slots
            .iter()
            .map(|slot| match slot {
                Slot::Keep(index) => &self.messages[*index],
                Slot::Insert(row) => row.as_ref(),
            })
            .collect::<Vec<_>>();
        let groups = layout(self, &rows, slots)?;
        Ok(Projection {
            rows,
            positions,
            groups,
        })
    }

    pub fn projected(&self, slots: &[Slot]) -> Result<Self> {
        Ok(self.projection(slots)?.materialize(None))
    }

    pub fn exchanges(
        &self,
    ) -> impl DoubleEndedIterator<Item = Exchange<'_>> + ExactSizeIterator {
        self.groups.iter().map(|group| Exchange {
            group,
            messages: &self.messages,
        })
    }

    /// Resolve a row to its entire exchange, including out-of-order results.
    pub fn exchange_at(&self, row: usize) -> Option<Exchange<'_>> {
        let index = self.groups.partition_point(|group| group.rows.end <= row);
        self.groups.get(index).map(|group| Exchange {
            group,
            messages: &self.messages,
        })
    }

    /// Only the current, complete reply is eligible for a stop hook.
    pub fn last_reply(&self) -> Option<&heiko_messages::AssistantMessage> {
        let last = self.exchanges().next_back()?;
        match last.head() {
            Message::Assistant(answer)
                if last.kind() == crate::ExchangeKind::Reply =>
            {
                Some(answer)
            }
            _ => None,
        }
    }

    pub fn push_user(&mut self, user: UserMessage) -> MessageId {
        self.groups.push(Group::user(self.messages.len()));
        self.messages.push(Message::User(user));
        self.positions.append(1);
        MessageId(self.positions.issued)
    }

    pub fn append_turn(&mut self, mut turn: ClosedTurn) {
        let start = self.messages.len();
        self.positions.append(turn.messages.len());
        turn.group.rows = start..start + turn.messages.len();
        self.groups.push(turn.group);
        self.messages.extend(turn.messages);
    }

    /// Reasoning is private to the model that generated it. Removing it
    /// changes the input prefix but preserves every row and call identity.
    pub fn keep_reasoning_of(&mut self, model: &str) {
        let mut messages = std::mem::take(&mut self.messages).into_messages();
        for message in &mut messages {
            if let Message::Assistant(assistant) = message
                && assistant.model != model
            {
                assistant.content.retain(|block| {
                    !matches!(block, AssistantBlock::Thinking(_))
                });
            }
        }
        self.messages = messages.into();
    }

    pub fn buffer(&self) -> &Buffer {
        &self.messages
    }
    pub fn positions(&self) -> &Positions {
        &self.positions
    }
    pub fn latest(&self) -> Option<&LastEdit> {
        self.latest.as_ref()
    }
    pub fn into_messages(self) -> Vec<Message> {
        self.messages.into_messages()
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

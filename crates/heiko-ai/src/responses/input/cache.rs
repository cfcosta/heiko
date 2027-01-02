//! Incrementally pair tool calls and outputs. The reference converter in
//! the parent module recomputes selection independently on every call.

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use serde_json::Value;

use super::{ConvertedItem, InputItems, build_group};
use crate::{
    history::{Revision, Transcript},
    message::Message,
};

/// Work done by the most recent lookup. Counts are in messages.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct InputWork {
    pub compared: usize,
    pub converted: usize,
    pub reselected: usize,
}

#[derive(Debug)]
struct Group {
    items: Vec<ConvertedItem>,
    keep: Vec<bool>,
    start: usize,
}

impl Group {
    fn new(message: &Message, reader: Option<&str>) -> Self {
        let items = build_group(message, reader);
        let keep = vec![false; items.len()];
        Self {
            items,
            keep,
            start: 0,
        }
    }

    /// Reasoning survives exactly when there is a surviving output
    /// after it in this message. A late tool result can change that.
    fn locate(&mut self, start: usize) -> usize {
        self.start = start;
        let mut count = 0;
        for (item, keep) in self.items.iter().zip(&mut self.keep).rev() {
            if matches!(item, ConvertedItem::Reasoning(_)) {
                *keep = count > 0;
            }
            count += usize::from(*keep);
        }
        start + count
    }
}

/// Reuses verified message conversions, the pending call queues and
/// selected input. Unrelated or mutable slices are compared by value.
/// A [`Transcript`] proves the old prefix by ownership.
#[derive(Debug, Default)]
pub struct InputCache {
    /// The model that will read the input, when what others wrote for
    /// themselves has to be left out.
    reader: Option<String>,
    revision: Option<Arc<Revision>>,
    exact: Vec<Message>,
    groups: Vec<Group>,
    pending: HashMap<String, VecDeque<(usize, usize)>>,
    selected: InputItems,
    work: InputWork,
}

impl InputCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Input for `model`, without what only another seller can read.
    pub fn for_model(model: impl Into<String>) -> Self {
        Self {
            reader: Some(model.into()),
            ..Self::default()
        }
    }

    pub fn work(&self) -> InputWork {
        self.work
    }

    /// The original vector API. Use [`Self::items`] to share the snapshot.
    pub fn input(&mut self, messages: &[Message]) -> Vec<Arc<Value>> {
        self.items(messages).iter().cloned().collect()
    }

    /// Value-checked compatibility path for an arbitrary slice.
    pub fn items(&mut self, messages: &[Message]) -> InputItems {
        self.revision = None;
        let mut compared = 0;
        let same = self
            .exact
            .iter()
            .zip(messages)
            .take_while(|(a, b)| {
                compared += 1;
                a == b
            })
            .count();
        self.exact.truncate(same);
        self.exact.extend_from_slice(&messages[same..]);
        self.update(same, &messages[same..], compared)
    }

    /// Only appended messages need conversion on the same revision.
    /// A branch switch, truncation or replacement starts a fresh cache.
    pub fn input_history(&mut self, history: &Transcript) -> InputItems {
        let same = if self
            .revision
            .as_ref()
            .is_some_and(|id| Arc::ptr_eq(id, history.revision()))
        {
            self.groups.len()
        } else {
            self.exact.clear();
            self.revision = Some(history.revision().clone());
            0
        };
        self.update(same, &history[same..], 0)
    }

    fn update(
        &mut self,
        same: usize,
        tail: &[Message],
        compared: usize,
    ) -> InputItems {
        self.work = InputWork {
            compared,
            converted: tail.len(),
            reselected: 0,
        };
        let previous = self.groups.len();
        if same == previous && tail.is_empty() {
            return self.selected.clone();
        }

        // Rollback can revoke a result paired anywhere in the prefix.
        // Keep verified conversions but replay the pairing decisions.
        let changed = same < previous;
        let begin = if changed {
            self.groups.truncate(same);
            self.pending.clear();
            0
        } else {
            previous
        };
        let reader = self.reader.as_deref();
        self.groups
            .extend(tail.iter().map(|message| Group::new(message, reader)));
        let mut first = begin;
        for i in begin..self.groups.len() {
            let (before, new) = self.groups.split_at_mut(i);
            let group = &mut new[0];
            for (j, item) in group.items.iter().enumerate() {
                group.keep[j] = match item {
                    ConvertedItem::Plain(_) => true,
                    ConvertedItem::Reasoning(_) => false,
                    ConvertedItem::FunctionCall { call_id, .. } => {
                        self.pending
                            .entry(call_id.clone())
                            .or_default()
                            .push_back((i, j));
                        false
                    }
                    ConvertedItem::ToolOutput { call_id, .. } => {
                        if let Some(queue) = self.pending.get_mut(call_id) {
                            let (caller, index) =
                                queue.pop_front().expect("pending call");
                            if queue.is_empty() {
                                self.pending.remove(call_id);
                            }
                            // Tool outputs are separate messages, always
                            // after the assistant group they complete.
                            before[caller].keep[index] = true;
                            first = first.min(caller);
                            true
                        } else {
                            false
                        }
                    }
                };
            }
        }

        let at = if changed {
            0
        } else if first == previous {
            self.selected.len()
        } else {
            self.groups[first].start
        };
        let groups = &mut self.groups[first..];
        self.work.reselected = groups.len();
        let mut next = at;
        for group in &mut *groups {
            next = group.locate(next);
        }
        self.selected.rewrite(
            at,
            groups.iter().flat_map(|group| {
                group
                    .items
                    .iter()
                    .zip(&group.keep)
                    .filter(|(_, keep)| **keep)
                    .map(|(item, _)| item.value().clone())
            }),
        );
        debug_assert_eq!(self.selected.len(), next);
        self.selected.clone()
    }
}

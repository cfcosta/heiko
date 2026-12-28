//! An immutable prefix with an append-only interface. Arbitrary changes
//! start a fresh revision, even if the replacement has the same length.

use std::{ops::Deref, sync::Arc};

use crate::Message;

/// A transcript whose previous contents remain unchanged on append.
/// A revision and length identify an exact prefix. No hash, caller-supplied
/// key or address of a recyclable vector is used to establish equality.
///
/// Use [`Self::replace`] after editing, restoring a branch or compacting.
/// Cloning starts an independent branch.
#[derive(Debug, Default, PartialEq)]
pub struct Transcript {
    messages: Vec<Message>,
    revision: Arc<Revision>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Revision;

impl From<Vec<Message>> for Transcript {
    fn from(messages: Vec<Message>) -> Self {
        Self {
            messages,
            revision: Arc::default(),
        }
    }
}

impl Clone for Transcript {
    fn clone(&self) -> Self {
        Self::from(self.messages.clone())
    }
}

impl Deref for Transcript {
    type Target = [Message];

    fn deref(&self) -> &Self::Target {
        &self.messages
    }
}

impl Extend<Message> for Transcript {
    fn extend<I: IntoIterator<Item = Message>>(&mut self, iter: I) {
        self.messages.extend(iter);
    }
}

impl Transcript {
    /// The identity of this append-only prefix. Compare with `Arc::ptr_eq`.
    pub fn revision(&self) -> &Arc<Revision> {
        &self.revision
    }

    pub fn push(&mut self, message: Message) {
        self.messages.push(message);
    }

    pub fn truncate(&mut self, len: usize) {
        if len < self.len() {
            self.revision = Arc::default();
            self.messages.truncate(len);
        }
    }

    /// Replace the history, returning the previous messages without copying.
    pub fn replace(&mut self, messages: Vec<Message>) -> Vec<Message> {
        self.revision = Arc::default();
        std::mem::replace(&mut self.messages, messages)
    }

    pub fn into_messages(self) -> Vec<Message> {
        self.messages
    }
}

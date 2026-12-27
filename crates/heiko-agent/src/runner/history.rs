//! The meter compares the previous request with the current transcript.
//! Appends prove that prefix unchanged. On the first rewrite, keep the
//! displaced vector to preserve exactly what the previous request saw.

use std::ops::Deref;

use heiko_ai::{history::Transcript, message::Message};

use super::prefix_invalidated_tokens;

pub(super) struct History {
    current: Transcript,
    previous: Previous,
}

enum Previous {
    None,
    Prefix(usize),
    Rewritten(Vec<Message>),
}

impl From<Vec<Message>> for History {
    fn from(messages: Vec<Message>) -> Self {
        Self {
            current: messages.into(),
            previous: Previous::None,
        }
    }
}

impl Deref for History {
    type Target = Transcript;
    fn deref(&self) -> &Self::Target {
        &self.current
    }
}

impl History {
    pub(super) fn push(&mut self, message: Message) {
        self.current.push(message);
    }

    pub(super) fn extend(&mut self, messages: Vec<Message>) {
        self.current.extend(messages);
    }

    pub(super) fn checkpoint(&mut self) {
        self.previous = Previous::Prefix(self.len());
    }

    pub(super) fn replace(&mut self, messages: Vec<Message>) {
        let mut displaced = self.current.replace(messages);
        if let Previous::Prefix(len) = self.previous {
            displaced.truncate(len);
            self.previous = Previous::Rewritten(displaced);
        }
    }

    pub(super) fn invalidated(&self) -> Option<u64> {
        let Previous::Rewritten(previous) = &self.previous else {
            return None;
        };
        let tokens = prefix_invalidated_tokens(previous, self);
        (tokens > 0).then_some(tokens)
    }

    pub(super) fn into_messages(self) -> Vec<Message> {
        self.current.into_messages()
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_ai::message::{UserContent, UserMessage};

    use super::*;

    fn user(n: u8) -> Message {
        Message::User(UserMessage {
            content: UserContent::Text(format!("message number {n}")),
            timestamp: n.into(),
        })
    }

    /// Compare to cloning the actual request at each checkpoint, even if
    /// several plugins rewrite the history before the next request.
    #[hegel::test(test_cases = 200)]
    fn invalidation_matches_full_request_snapshots(tc: TestCase) {
        let mut history = History::from(vec![user(1)]);
        let mut previous = Vec::new();
        let mut current = vec![user(1)];
        for op in tc.draw(
            gs::vecs(gs::integers::<u8>().max_value(6))
                .min_size(5)
                .max_size(45),
        ) {
            match op {
                0 => {
                    previous.clone_from(&current);
                    history.checkpoint();
                }
                1 => {
                    current.reverse();
                    history.replace(current.clone());
                }
                2 => {
                    current.pop();
                    history.replace(current.clone());
                }
                3 => {
                    current = vec![user(1), user(2)];
                    history.replace(current.clone());
                }
                n => {
                    current.push(user(n));
                    history.push(user(n));
                }
            }
            assert_eq!(&history[..], &current);
            assert_eq!(
                history.invalidated().unwrap_or(0),
                prefix_invalidated_tokens(&previous, &current)
            );
        }
        assert_eq!(history.into_messages(), current);
    }
}

//! Session history plus the last model input used for cache metering.

use std::ops::Deref;

use heiko_ai::message::{Message, UserMessage};
use heiko_store::{ClosedTurn, MessageId, Transcript};

use super::prefix_invalidated_tokens;

#[derive(Default)]
pub(crate) struct History {
    pub(super) active: Option<MessageId>,
    current: Transcript,
    previous: Previous,
}

#[derive(Default)]
enum Previous {
    #[default]
    None,
    Prefix(usize),
    Rewritten(Vec<Message>),
}

impl Deref for History {
    type Target = Transcript;

    fn deref(&self) -> &Transcript {
        &self.current
    }
}

impl History {
    pub(crate) fn load(
        mut view: Transcript,
        model: &str,
    ) -> (Self, Option<heiko_store::LastEdit>) {
        view.keep_reasoning_of(model);
        let latest = view.latest().cloned();
        (
            Self {
                current: view,
                ..Self::default()
            },
            latest,
        )
    }

    /// A user prompt is protected from context edits.
    pub(super) fn push_prompt(&mut self, user: UserMessage) {
        self.active = Some(self.current.push_user(user));
    }

    /// A continuation leaves the most recent real prompt protected.
    pub(super) fn push_continuation(&mut self, user: UserMessage) {
        self.current.push_user(user);
    }

    pub(super) fn append_turn(&mut self, turn: ClosedTurn) {
        self.current.append_turn(turn);
    }

    pub(super) fn checkpoint(&mut self) {
        self.previous = Previous::Prefix(self.len());
    }

    pub(super) fn replace(&mut self, next: Transcript) {
        let old = std::mem::replace(&mut self.current, next);
        if let Previous::Prefix(len) = self.previous {
            let mut displaced = old.into_messages();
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
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_ai::message::{UserContent, UserMessage};

    use super::*;

    fn user(n: u8) -> UserMessage {
        UserMessage {
            content: UserContent::Text(format!("message number {n}")),
            timestamp: n.into(),
        }
    }

    /// Compare to cloning the actual request at each checkpoint, even if
    /// several plugins rewrite the history before the next request.
    #[hegel::test(test_cases = 200)]
    fn invalidation_matches_full_request_snapshots(tc: TestCase) {
        let mut history = History::default();
        history.push_prompt(user(1));
        let mut previous = Vec::new();
        let mut current = vec![Message::User(user(1))];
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
                1..=3 => {
                    if op == 1 {
                        current.reverse();
                    } else if op == 2 {
                        current.pop();
                    } else {
                        current = vec![
                            Message::User(user(1)),
                            Message::User(user(2)),
                        ];
                    }
                    let slots = current
                        .iter()
                        .cloned()
                        .map(heiko_store::Slot::insert)
                        .collect::<Vec<_>>();
                    history.replace(history.projected(&slots).unwrap());
                }
                n => {
                    current.push(Message::User(user(n)));
                    history.push_prompt(user(n));
                }
            }
            assert_eq!(&history[..], &current);
            assert_eq!(
                history.invalidated().unwrap_or(0),
                prefix_invalidated_tokens(&previous, &current)
            );
        }
        assert_eq!(history.current.into_messages(), current);
    }
}

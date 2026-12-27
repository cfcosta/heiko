//! The meter compares the previous request with the current transcript.
//! Appends prove that prefix unchanged. On the first rewrite, keep the
//! displaced vector to preserve exactly what the previous request saw.

use std::ops::Deref;

use heiko_ai::{
    history::Transcript,
    message::{AssistantBlock, Message},
};

use super::prefix_invalidated_tokens;

#[derive(Default)]
pub(crate) struct History {
    pub(super) positions: heiko_store::Positions,
    pub(super) active: Option<heiko_store::MessageId>,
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

/// Only the model that generated reasoning can receive it on resume.
fn keep_own_reasoning(messages: &mut [Message], model: &str) {
    for message in messages {
        if let Message::Assistant(assistant) = message
            && assistant.model != model
        {
            assistant
                .content
                .retain(|block| !matches!(block, AssistantBlock::Thinking(_)));
        }
    }
}

impl History {
    pub(crate) fn load(
        view: heiko_store::Transcript,
        model: &str,
    ) -> (Self, Option<heiko_store::LastEdit>) {
        let (mut messages, positions, latest) = view.into_parts();
        keep_own_reasoning(&mut messages, model);
        (
            Self {
                current: messages.into(),
                positions,
                active: None,
                previous: Previous::None,
            },
            latest,
        )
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
        self.positions.append(1);
        self.active = self.positions.ids().last().copied();
        self.current.push(message);
    }

    pub(super) fn extend(&mut self, messages: Vec<Message>) {
        self.positions.append(messages.len());
        self.current.extend(messages);
    }

    pub(super) fn checkpoint(&mut self) {
        self.previous = Previous::Prefix(self.len());
    }

    pub(super) fn replace(
        &mut self,
        messages: Vec<Message>,
        positions: heiko_store::Positions,
    ) {
        self.positions = positions;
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

    pub(crate) fn into_messages(self) -> Vec<Message> {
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
        let mut history = History::default();
        history.push(user(1));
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
                1..=3 => {
                    if op == 1 {
                        current.reverse();
                    } else if op == 2 {
                        current.pop();
                    } else {
                        current = vec![user(1), user(2)];
                    }
                    let slots = current
                        .iter()
                        .cloned()
                        .map(heiko_store::Slot::insert)
                        .collect::<Vec<_>>();
                    history.replace(
                        current.clone(),
                        history.positions.revised(&slots).unwrap(),
                    );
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

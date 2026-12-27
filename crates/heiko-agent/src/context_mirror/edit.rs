use heiko_ai::message::{Message, UserContent, UserMessage};
use heiko_store::{MessageId, Revision, Slot};
use serde::Deserialize;
use serde_json::json;

use super::{Rewrite, View};

#[derive(Deserialize)]
#[serde(try_from = "String")]
pub(super) struct Note(String);

impl TryFrom<String> for Note {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.trim().is_empty() || value.len() > 8192 {
            return Err(
                "text must contain a nonblank note of at most 8192 bytes",
            );
        }
        Ok(Self(value))
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Request {
    Read {
        #[serde(default)]
        offset: usize,
        #[serde(default)]
        trace_id: Option<uuid::Uuid>,
    },
    Note {
        revision: Revision,
        text: Note,
    },
    Prune {
        revision: Revision,
        ids: Vec<MessageId>,
    },
    Summarize {
        revision: Revision,
        ids: Vec<MessageId>,
        text: Note,
    },
    Rewind {
        revision: Revision,
        after: MessageId,
        text: Note,
    },
}

/// The edit addresses only the prefix that was visible to the request.
/// The assistant call and all its tool results are retained together.
pub(super) struct Queued {
    prefix: usize,
    rewrite: Rewrite,
}

impl Queued {
    pub(super) fn finish(mut self, length: usize) -> Rewrite {
        self.rewrite
            .slots
            .extend((self.prefix..length).map(Slot::Keep));
        self.rewrite
    }
}

pub(super) enum Action {
    Page(usize),
    Trace(uuid::Uuid, usize),
    Queue(Queued),
}

#[derive(serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Note,
    Prune,
    Summarize,
    Rewind,
}

impl View {
    pub(super) fn compile(
        &self,
        request: Request,
        now: u64,
    ) -> Result<Action, String> {
        let (op, revision, ids, note) = match request {
            Request::Read { offset, trace_id } => {
                return Ok(match trace_id {
                    None => Action::Page(offset),
                    Some(id) => Action::Trace(id, offset),
                });
            }
            Request::Note { revision, text } => {
                (Kind::Note, revision, Vec::new(), Some(text))
            }
            Request::Prune { revision, ids } => {
                (Kind::Prune, revision, ids, None)
            }
            Request::Summarize {
                revision,
                ids,
                text,
            } => (Kind::Summarize, revision, ids, Some(text)),
            Request::Rewind {
                revision,
                after,
                text,
            } => {
                let at = self
                    .groups
                    .iter()
                    .position(|item| item.id == after)
                    .ok_or_else(|| {
                    format!("unknown exchange {}", after.0)
                })?;
                let ids =
                    self.groups[at + 1..].iter().map(|item| item.id).collect();
                (Kind::Rewind, revision, ids, Some(text))
            }
        };
        if revision != self.revision {
            return Err(
                "stale context revision. Read the current view before editing."
                    .into(),
            );
        }
        if op != Kind::Note && ids.is_empty() {
            return Err("select at least one exchange".into());
        }
        let mut selected = ids.iter().copied().peekable();
        let mut slots = Vec::new();
        let mut place = None;
        let mut prefix = 0;
        for group in &self.groups {
            prefix = group.rows.end;
            if selected.next_if_eq(&group.id).is_some() {
                if group.protected {
                    return Err("the current request is protected".into());
                }
                if op == Kind::Summarize
                    && place.is_some_and(|i| i != slots.len())
                {
                    return Err(
                        "summarize requires consecutive exchanges".into()
                    );
                }
                place.get_or_insert(slots.len());
            } else {
                slots.extend(group.rows.clone().map(Slot::Keep));
            }
        }
        if let Some(id) = selected.next() {
            return Err(format!(
                "exchange {} is unknown, repeated or out of order",
                id.0
            ));
        }
        if let Some(Note(text)) = note {
            let message = Message::User(UserMessage {
                content: UserContent::Text(format!("[Working note]\n{text}")),
                timestamp: now,
            });
            slots.insert(place.unwrap_or(slots.len()), Slot::insert(message));
        }
        Ok(Action::Queue(Queued {
            prefix,
            rewrite: Rewrite {
                slots,
                drops_conversation: !ids.is_empty(),
                details: json!({"op":op,"revision":revision,"exchanges":ids}),
            },
        }))
    }
}

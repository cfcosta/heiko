//! Restore one plugin mailbox per run. A successful start replaces the
//! saved input with the live VM. Failed starts leave it available for retry.

use std::{collections::HashMap, sync::Arc};

use heiko_agent::{error::PluginError, plugin::PluginCtx};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;

use super::{Inner, Mailbox, Record, RunState};
use crate::actor::Message;

pub(super) type Slot = Arc<Mutex<Session>>;

#[derive(Debug)]
pub(super) enum Session {
    Pending(Saved),
    Live {
        digest: String,
        mailbox: Arc<Mailbox>,
    },
}

#[derive(Debug, Default)]
pub(super) struct Saved {
    pub model: Option<Value>,
    pub journal: Option<Journal>,
}

#[derive(Debug)]
pub(super) struct Journal {
    pub model: Value,
    pub digest: String,
    messages: Vec<Value>,
}

impl Journal {
    /// A partial sequence cannot recreate the suspended hook.
    pub fn messages(&self) -> Result<Vec<Message>, String> {
        self.messages
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                Message::deserialize(entry).map_err(|e| {
                    format!("invalid journal message {}: {e}", i + 1)
                })
            })
            .collect()
    }
}

fn decode(value: &Value) -> Result<Record, String> {
    Record::deserialize(value).map_err(|e| format!("invalid Luau record: {e}"))
}

/// An idle action can commit after the run was prepared. Read the latest
/// state under the registry lock before handing the model to a new actor.
pub(crate) fn last_model(
    records: &[Value],
    name: &str,
) -> Result<Option<Value>, String> {
    for value in records.iter().rev() {
        if let Record::State { plugin, state } = decode(value)?
            && plugin == name
        {
            return Ok(Some(state));
        }
    }
    Ok(None)
}

impl Saved {
    fn slot(self) -> Slot {
        Arc::new(Mutex::new(Session::Pending(self)))
    }
}

impl RunState {
    pub(super) fn turn(&self) -> u32 {
        self.live_turn.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn read(records: &[Value]) -> Result<Self, String> {
        let mut saved = HashMap::<String, Saved>::new();
        let mut views = HashMap::new();
        for value in records {
            match decode(value)? {
                Record::State { plugin, state } => {
                    saved.entry(plugin).or_default().model = Some(state)
                }
                Record::View { plugin, view } => {
                    views.insert(plugin, view);
                }
                Record::Checkpoint {
                    plugin,
                    model,
                    digest,
                } => {
                    saved.entry(plugin).or_default().journal = Some(Journal {
                        model,
                        digest,
                        messages: Vec::new(),
                    });
                }
                Record::Taken { plugin, message } => {
                    let journal = saved
                        .get_mut(&plugin)
                        .and_then(|s| s.journal.as_mut())
                        .ok_or_else(|| {
                            format!(
                                "{plugin} has a message without a checkpoint"
                            )
                        })?;
                    journal.messages.push(message);
                }
                Record::Quiet { plugin } => {
                    saved.entry(plugin).or_default().journal = None
                }
                _ => {}
            }
        }
        Ok(Self {
            mailboxes: std::sync::Mutex::new(
                saved
                    .into_iter()
                    .map(|(name, start)| (name, start.slot()))
                    .collect(),
            ),
            last_views: Arc::new(std::sync::Mutex::new(views)),
            ..Self::default()
        })
    }

    pub(super) fn slot(&self, plugin: &str) -> Slot {
        self.mailboxes
            .lock()
            .expect("not poisoned")
            .entry(plugin.to_owned())
            .or_insert_with(|| Saved::default().slot())
            .clone()
    }
}

impl Inner {
    pub(super) fn begin(
        &self,
        ctx: &PluginCtx,
        records: &[Value],
    ) -> Result<Arc<RunState>, PluginError> {
        let state =
            Arc::new(RunState::read(records).map_err(PluginError::Message)?);
        let mut runs = self.runs.lock().expect("not poisoned");
        runs.retain(|_, run| run.strong_count() != 0);
        runs.insert(ctx.run.clone(), Arc::downgrade(&state));
        Ok(state)
    }
}

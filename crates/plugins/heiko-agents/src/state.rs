//! What heiko keeps of each agent across restarts (ADR 0037): the events
//! waiting for its next turn, when its schedules and polls are due,
//! what it scheduled for itself,
//! what each poll saw, where each stream was, what each watched resource
//! read last, what its day's use is counted from, and the chat it talks in.
//!
//! Each agent's is a JSON file of its own in heiko-agents' directory,
//! written whole each time it changes. An agent's queue is short: a
//! turn takes every event that waits.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::Context;
use heiko_ui_plugin::agents::AgentId;
use serde::{Deserialize, Serialize};

use crate::{Last, Notice, ScheduleCadence, Scheduled, event::Event};

/// One agent's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    /// Selection and a rejected candidate's notification commit together.
    pub(crate) definition: crate::registry::Selection,
    /// Events waiting for a turn, oldest first.
    pub queue: Vec<Event>,
    pub(crate) transfers: crate::agents::outbox::Transfers,
    /// Each schedule's next due time, by trigger.
    pub schedules: BTreeMap<String, Due>,
    /// When each trigger last fired, by trigger.
    pub fired: BTreeMap<String, i64>,
    pub(crate) delivery: Delivery,
    pub(crate) allowance: Option<Allowance>,
    pub last: Option<Last>,
    /// Each poll's keys and when it polls next, by trigger.
    pub polls: BTreeMap<String, crate::poll::Polled>,
    /// Its notes and questions the person has not dealt with yet,
    /// oldest first.
    pub notices: Vec<Notice>,
    /// How many notices it ever left: the next one's id.
    pub noticed: u64,
    /// Monotonic counter for command and agent-message event ids so distinct
    /// events within the same second never collide across restarts.
    pub event_seq: u64,
    /// Each stream's last id, the ids it fired and its `parse`'s state,
    /// by trigger.
    pub streams: BTreeMap<String, crate::stream::Streamed>,
    /// What each `mcp` trigger read last, by trigger.
    pub resources: BTreeMap<String, crate::resource::Watched>,
    /// What it scheduled for itself from its conversation, by name.
    pub scheduled: BTreeMap<String, Scheduled>,
    /// The id of the chat it talks in, once its first turn made it: each
    /// turn after goes there while it takes messages.
    pub chat: Option<String>,
}

/// Day and grant are written as one fact and never come from preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Allowance {
    day: String,
    tokens: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Delivery {
    #[default]
    Open,
    Paused,
    RetryAt(i64),
}

impl Kept {
    pub(crate) fn paused(&self) -> bool {
        matches!(self.delivery, Delivery::Paused)
    }

    /// A late outcome cannot unpause an agent.
    pub(crate) fn record(&mut self, next: Delivery) {
        if !self.paused() {
            self.delivery = next;
        }
    }

    fn extra(&self, day: &str) -> u64 {
        self.allowance
            .as_ref()
            .filter(|grant| grant.day == day)
            .map_or(0, |grant| grant.tokens)
    }
    pub(crate) fn cap(&self, day: &str, base: u64) -> u64 {
        base.saturating_add(self.extra(day))
    }
    pub(crate) fn allow_more(&mut self, day: String, amount: u64) {
        self.allowance = Some(Allowance {
            tokens: self.extra(&day).saturating_add(amount),
            day,
        });
    }
    pub(crate) fn status(
        &self,
        running: bool,
        used: u64,
        cap: u64,
    ) -> crate::Status {
        if self.paused() {
            crate::Status::Paused
        } else if running {
            crate::Status::Working
        } else if used >= cap {
            crate::Status::AtCap
        } else {
            crate::Status::Waiting
        }
    }
}

/// When a schedule is due next, and what it was when that was worked
/// out: a schedule that changes starts over.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Due {
    pub cadence: ScheduleCadence,
    pub next: i64,
}

/// Serialized, per-agent snapshots. Readers share a loaded snapshot, and
/// unrelated agents never wait for each other's file I/O.
#[derive(Default, Debug)]
pub(crate) struct Slot {
    snapshot: tokio::sync::OnceCell<Arc<tokio::sync::Mutex<Snapshot>>>,
    pub(crate) opening: tokio::sync::Mutex<()>,
    pub(crate) publishing: tokio::sync::Mutex<()>,
}

#[derive(Debug)]
pub struct Store {
    dir: PathBuf,
    slots: std::sync::Mutex<BTreeMap<AgentId, Arc<Slot>>>,
    writes: Arc<AtomicU64>,
}

#[derive(Debug, PartialEq, Eq)]
enum Flush {
    Clean,
    Scheduled,
    Retry,
}

#[derive(Debug)]
struct Snapshot {
    path: PathBuf,
    data: Kept,
    flush: Flush,
    writes: Arc<AtomicU64>,
}

impl Store {
    pub fn at(dir: PathBuf) -> Self {
        Self {
            dir,
            slots: Default::default(),
            writes: Arc::default(),
        }
    }

    pub fn writes(&self) -> u64 {
        self.writes.load(Ordering::Relaxed)
    }

    pub(crate) fn slot(&self, agent: AgentId) -> Arc<Slot> {
        self.slots
            .lock()
            .expect("not poisoned")
            .entry(agent)
            .or_default()
            .clone()
    }

    async fn open(
        &self,
        agent: AgentId,
    ) -> anyhow::Result<Arc<tokio::sync::Mutex<Snapshot>>> {
        let slot = self.slot(agent);
        let state = slot
            .snapshot
            .get_or_try_init(|| async {
                let path = self.dir.join(format!("{agent}.json"));
                let data = match tokio::fs::read(&path).await {
                    Ok(bytes) => {
                        serde_json::from_slice(&bytes).with_context(|| {
                            format!("Cannot decode {agent}'s inbox")
                        })?
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        Kept::default()
                    }
                    Err(e) => {
                        return Err(anyhow::Error::new(e)
                            .context(format!("Cannot read {agent}'s inbox")));
                    }
                };
                Ok(Arc::new(tokio::sync::Mutex::new(Snapshot {
                    path,
                    data,
                    flush: Flush::Clean,
                    writes: self.writes.clone(),
                })))
            })
            .await?;
        Ok(state.clone())
    }

    pub async fn read<T>(
        &self,
        agent: AgentId,
        read: impl FnOnce(&Kept) -> T,
    ) -> anyhow::Result<T> {
        let state = self.open(agent).await?;
        let current = state.lock().await;
        Ok(read(&current.data))
    }

    /// Publish a change only after it has been written. Dropping a caller
    /// during the blocking rename cannot leave the cache behind the file.
    pub async fn update<T>(
        &self,
        agent: AgentId,
        change: impl FnOnce(&mut Kept) -> T,
    ) -> anyhow::Result<T> {
        self.transact(agent, |state| Ok(change(state))).await
    }

    pub(crate) async fn transact<T>(
        &self,
        agent: AgentId,
        change: impl FnOnce(&mut Kept) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        self.commit(agent, change).await.map(|(out, _)| out)
    }

    /// Only the store can tell whether the transaction changed durable state.
    pub(crate) async fn commit<T>(
        &self,
        agent: AgentId,
        change: impl FnOnce(&mut Kept) -> anyhow::Result<T>,
    ) -> anyhow::Result<(T, bool)> {
        let current = self.open(agent).await?.lock_owned().await;
        let mut next = current.data.clone();
        let result = change(&mut next)?;
        let changed = next != current.data;
        if changed {
            Self::write(current, Some(next)).await?;
        }
        Ok((result, changed))
    }

    /// Only replayable stream frames may wait. The cursor and its events
    /// always travel in the same write, including a subsequent update.
    pub(crate) async fn frame(
        &self,
        agent: AgentId,
        change: impl FnOnce(&mut Kept),
    ) -> anyhow::Result<()> {
        let state = self.open(agent).await?;
        let mut current = state.lock().await;
        change(&mut current.data);
        if current.flush != Flush::Scheduled {
            current.flush = Flush::Scheduled;
            drop(current);
            tokio::spawn(async move {
                tokio::time::sleep(crate::SAVE_SOON).await;
                if let Err(e) = Self::flush_one(state).await {
                    eprintln!("{}: {e:#}", crate::NAME);
                }
            });
        }
        Ok(())
    }

    async fn write(
        mut current: tokio::sync::OwnedMutexGuard<Snapshot>,
        next: Option<Kept>,
    ) -> anyhow::Result<()> {
        tokio::task::spawn_blocking(move || {
            let bytes =
                serde_json::to_vec(next.as_ref().unwrap_or(&current.data))?;
            heiko_ai::files::write_private(&current.path, &bytes)
                .with_context(|| {
                    format!("Cannot save {}", current.path.display())
                })?;
            if let Some(next) = next {
                current.data = next;
            }
            current.flush = Flush::Clean;
            current.writes.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
        .await?
    }

    async fn flush_one(
        state: Arc<tokio::sync::Mutex<Snapshot>>,
    ) -> anyhow::Result<()> {
        let mut current = state.lock_owned().await;
        if current.flush == Flush::Clean {
            return Ok(());
        }
        current.flush = Flush::Retry;
        Self::write(current, None).await
    }

    pub async fn flush(&self) -> anyhow::Result<()> {
        let states: Vec<_> = self
            .slots
            .lock()
            .expect("not poisoned")
            .values()
            .filter_map(|slot| slot.snapshot.get().cloned())
            .collect();
        let results = futures_util::future::join_all(
            states.into_iter().map(Self::flush_one),
        )
        .await;
        results.into_iter().collect()
    }
}

impl Kept {
    pub(crate) fn enqueue(&mut self, event: Event) {
        if !self.queue.iter().any(|queued| {
            queued.trigger == event.trigger && queued.id == event.id
        }) {
            self.fired.insert(event.trigger.clone(), event.at);
            self.queue.push(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn failed_stream_flush_can_be_retried_without_another_frame() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().to_owned());
        let reader = AgentId::allocate();
        let path = dir.path().join(format!("{reader}.json"));
        store
            .frame(reader, |state| state.event_seq = 54)
            .await
            .unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(store.flush().await.is_err());
        std::fs::remove_dir(&path).unwrap();
        store.flush().await.unwrap();
        let fresh = Store::at(dir.path().to_owned());
        assert_eq!(fresh.read(reader, |s| s.event_seq).await.unwrap(), 54);
    }

    #[tokio::test]
    async fn one_agent_cannot_hold_another_agents_inbox_lock() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().to_owned());
        let second = AgentId::allocate();
        let _first = store
            .open(AgentId::allocate())
            .await
            .unwrap()
            .lock_owned()
            .await;
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            store.update(second, |s| s.delivery = Delivery::Paused),
        )
        .await
        .expect("waiting for an unrelated agent")
        .unwrap();
        assert!(store.read(second, Kept::paused).await.unwrap());
    }
}

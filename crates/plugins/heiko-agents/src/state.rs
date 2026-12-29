//! What heiko keeps of each agent across restarts (ADR 0037): the events
//! waiting for its next turn, when its schedules and polls are due,
//! what it scheduled for itself,
//! what each poll saw, where each stream was, what each watched resource
//! read last, what its day's use is counted from, and the chat it talks in.
//!
//! Each agent's is a JSON file of its own in heiko-agents' directory,
//! written whole each time it changes. Before calling the host, freeze
//! one batch and its destination. New events wait behind that batch.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::Context;
use heiko_ui_plugin::{
    Waking,
    agents::{AgentId, authored::Edition, work::Checkout},
    host::RequestId,
};
use serde::{Deserialize, Serialize};

use crate::{
    Last,
    Notice,
    Scheduled,
    event::{Batch, Event},
};

/// One agent's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    /// Selection and a rejected candidate's notification commit together.
    pub(crate) definition: crate::registry::Selection,
    /// Events that have yet to be offered, oldest first.
    pub waiting: Vec<Event>,
    /// Until acknowledged, a delivery always targets the original chat.
    offered: Option<Box<Offer>>,
    /// Each checkout waits here until its outcome joins the Inbox.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) checkouts: Vec<Checkout>,
    pub(crate) transfers: crate::agents::outbox::Transfers,
    pub(crate) cursors: crate::registry::Cursors,
    /// When each trigger last fired, by trigger.
    pub fired: BTreeMap<String, i64>,
    pub(crate) delivery: Delivery,
    grant: Option<crate::DailyGrant>,
    pub last: Option<Last>,
    /// Its notes and questions the person has not dealt with yet,
    /// oldest first.
    pub notices: Vec<Notice>,
    /// Monotonic counter for command and agent-message event ids so distinct
    /// events within the same second never collide across restarts.
    pub event_seq: u64,
    /// What it scheduled for itself from its conversation, by name.
    pub scheduled: BTreeMap<String, Scheduled>,
    /// The id of the chat it talks in, once its first turn made it: each
    /// turn after goes there while it takes messages.
    pub chat: Option<String>,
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

    pub(crate) fn allowance(
        &self,
        since: i64,
        daily_cap: u64,
    ) -> crate::Allowance {
        let grant = self
            .grant
            .filter(|grant| grant.since == since)
            .unwrap_or(crate::DailyGrant { since, tokens: 0 });
        crate::Allowance { daily_cap, grant }
    }

    pub(crate) fn allow_more(
        &mut self,
        since: i64,
        daily_cap: u64,
        expected: crate::Allowance,
    ) -> anyhow::Result<()> {
        let current = self.allowance(since, daily_cap);
        anyhow::ensure!(current == expected, "the daily allowance changed");
        self.grant = Some(
            current
                .increased()
                .context("cannot extend this allowance")?,
        );
        Ok(())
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

pub type Store = Documents<Kept>;

/// Serialized, per-agent snapshots. Readers share a loaded snapshot, and
/// unrelated agents never wait for each other's file I/O.
#[derive(Default, Debug)]
pub(crate) struct Slot<D> {
    snapshot: tokio::sync::OnceCell<Arc<tokio::sync::Mutex<Snapshot<D>>>>,
    pub(crate) opening: tokio::sync::Mutex<()>,
    pub(crate) publishing: tokio::sync::Mutex<()>,
}

impl<D: Send + Sync + 'static> Slot<D> {
    /// A caller can close its chat at any await. Keep the publication lock
    /// with the task that finishes writing the draft and live selection.
    pub(crate) async fn publish<T: Send + 'static>(
        self: Arc<Self>,
        work: impl Future<Output = anyhow::Result<T>> + Send + 'static,
    ) -> anyhow::Result<T> {
        tokio::spawn(async move {
            let _guard = self.publishing.lock().await;
            work.await
        })
        .await?
    }
}

#[derive(Debug)]
pub struct Documents<D> {
    dir: PathBuf,
    slots: std::sync::Mutex<BTreeMap<AgentId, Arc<Slot<D>>>>,
    writes: Arc<AtomicU64>,
}

#[derive(Debug, PartialEq, Eq)]
enum Flush {
    Clean,
    Scheduled,
    Retry,
}

#[derive(Debug)]
struct Snapshot<D> {
    path: PathBuf,
    data: Arc<D>,
    flush: Flush,
    writes: Arc<AtomicU64>,
}

impl<D> Documents<D>
where
    D: Default
        + Clone
        + PartialEq
        + Serialize
        + serde::de::DeserializeOwned
        + Send
        + Sync
        + 'static,
{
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

    pub(crate) fn slot(&self, agent: AgentId) -> Arc<Slot<D>> {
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
    ) -> anyhow::Result<Arc<tokio::sync::Mutex<Snapshot<D>>>> {
        let slot = self.slot(agent);
        let state =
            slot.snapshot
                .get_or_try_init(|| async {
                    let path = self.dir.join(format!("{agent}.json"));
                    let data = match tokio::fs::read(&path).await {
                        Ok(bytes) => serde_json::from_slice(&bytes)
                            .with_context(|| {
                                format!("Cannot decode {}", path.display())
                            })?,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            D::default()
                        }
                        Err(e) => {
                            return Err(anyhow::Error::new(e).context(
                                format!("Cannot read {}", path.display()),
                            ));
                        }
                    };
                    Ok(Arc::new(tokio::sync::Mutex::new(Snapshot {
                        path,
                        data: Arc::new(data),
                        flush: Flush::Clean,
                        writes: self.writes.clone(),
                    })))
                })
                .await?;
        Ok(state.clone())
    }

    /// One coherent read across await points without copying the durable
    /// poll history or holding a lock while assembling a client catalog.
    pub(crate) async fn snapshot(
        &self,
        agent: AgentId,
    ) -> anyhow::Result<Arc<D>> {
        Ok(self.open(agent).await?.lock().await.data.clone())
    }

    pub async fn read<T>(
        &self,
        agent: AgentId,
        read: impl FnOnce(&D) -> T,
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
        change: impl FnOnce(&mut D) -> T,
    ) -> anyhow::Result<T> {
        self.transact(agent, |state| Ok(change(state))).await
    }

    pub(crate) async fn transact<T>(
        &self,
        agent: AgentId,
        change: impl FnOnce(&mut D) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        self.commit(agent, change).await.map(|(out, _)| out)
    }

    /// Only the store can tell whether the transaction changed durable state.
    pub(crate) async fn commit<T>(
        &self,
        agent: AgentId,
        change: impl FnOnce(&mut D) -> anyhow::Result<T>,
    ) -> anyhow::Result<(T, bool)> {
        self.stage(agent, |data| {
            Ok((change(data)?, std::future::ready(Ok(()))))
        })
        .await
    }

    /// After selecting a valid transition, prepare its external files
    /// while the same snapshot is locked. Only then make it visible.
    pub(crate) async fn stage<T, F: Future<Output = anyhow::Result<()>>>(
        &self,
        agent: AgentId,
        change: impl FnOnce(&mut D) -> anyhow::Result<(T, F)>,
    ) -> anyhow::Result<(T, bool)> {
        let current = self.open(agent).await?.lock_owned().await;
        let mut next = (*current.data).clone();
        let (result, prepare) = change(&mut next)?;
        let changed = next != *current.data;
        if changed {
            prepare.await?;
            Self::write(current, Some(next)).await?;
        }
        Ok((result, changed))
    }

    async fn write(
        mut current: tokio::sync::OwnedMutexGuard<Snapshot<D>>,
        next: Option<D>,
    ) -> anyhow::Result<()> {
        tokio::task::spawn_blocking(move || {
            let bytes =
                serde_json::to_vec(next.as_ref().unwrap_or(&current.data))?;
            heiko_ai::files::write_private(&current.path, &bytes)
                .with_context(|| {
                    format!("Cannot save {}", current.path.display())
                })?;
            if let Some(next) = next {
                current.data = Arc::new(next);
            }
            current.flush = Flush::Clean;
            current.writes.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
        .await?
    }
}

impl Store {
    /// A successful poll with no durable effects only advances its local
    /// deadline. Decide and commit against the same activation and inbox.
    pub(crate) async fn finish_poll<F: FnOnce(&mut Kept)>(
        &self,
        agent: AgentId,
        edition: Edition,
        name: &str,
        now: i64,
        prepare: impl FnOnce(&crate::poll::Polled) -> Option<F>,
    ) -> anyhow::Result<()> {
        let mut current = self.open(agent).await?.lock_owned().await;
        if current.data.definition.active() != Some(edition) {
            return Ok(());
        }
        let Some(cursor) = current.data.cursors.polls.get(name) else {
            return Ok(());
        };
        if let Some(apply) = prepare(cursor) {
            let mut next = (*current.data).clone();
            apply(&mut next);
            if next != *current.data {
                Self::write(current, Some(next)).await?;
            }
        } else {
            Arc::make_mut(&mut current.data)
                .cursors
                .polls
                .get_mut(name)
                .expect("locked poll")
                .reschedule(now);
        }
        Ok(())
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
        change(Arc::make_mut(&mut current.data));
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

    async fn flush_one(
        state: Arc<tokio::sync::Mutex<Snapshot<Kept>>>,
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
/// Keep a retry tied to the same delivery even if the chat or timezone changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Offer {
    pub request: RequestId,
    pub run: String,
    pub offset: i32,
    pub batch: Batch,
}

pub(crate) enum Ready {
    Open,
    Retry(Box<Offer>),
}

impl Kept {
    pub(crate) fn enqueue(&mut self, event: Event) {
        let duplicate = |other: &Event| {
            std::mem::discriminant(&other.kind)
                == std::mem::discriminant(&event.kind)
                && other.trigger == event.trigger
                && other.id == event.id
        };
        if self
            .waiting
            .iter()
            .chain(self.offered.iter().flat_map(|o| o.batch.events()))
            .any(duplicate)
        {
            return;
        }
        if event.kind.records_trigger() {
            self.fired.insert(event.trigger.clone(), event.at);
        }
        self.waiting.push(event);
    }

    pub(crate) fn queued(&self) -> usize {
        self.waiting.len()
            + self
                .offered
                .as_ref()
                .map_or(0, |o| o.batch.events().count())
    }

    pub(crate) fn ready(&self, now: i64, window: u64) -> Option<Ready> {
        if matches!(self.delivery, Delivery::RetryAt(at) if now < at) {
            return None;
        }
        if let Some(offer) = &self.offered {
            return Some(Ready::Retry(offer.clone()));
        }
        let oldest = self.waiting.iter().map(|event| event.at).min()?;
        let elapsed = u64::try_from(now.saturating_sub(oldest)).ok()?;
        (elapsed >= window).then_some(Ready::Open)
    }

    pub(crate) fn offer(
        &mut self,
        run: String,
        offset: i32,
    ) -> Option<Box<Offer>> {
        if self.paused() {
            return None;
        }
        let offer = Box::new(Offer {
            request: RequestId::fresh(),
            run,
            offset,
            batch: Batch::gather(std::mem::take(&mut self.waiting))?,
        });
        self.offered = Some(offer.clone());
        Some(offer)
    }

    /// A single tick consumes the offer. Arrivals and pauses can race
    /// with that tick, but neither may replace the offer.
    pub(crate) fn finish_delivery(&mut self, outcome: Waking, now: i64) {
        let Some(offer) = self.offered.take() else {
            return;
        };
        match outcome {
            Waking::Started => {
                self.last = Some(Last {
                    at: now,
                    line: offer.batch.heard(),
                })
            }
            Waking::Gone => offer.batch.return_to(&mut self.waiting),
            Waking::Busy => {
                self.offered = Some(offer);
                return;
            }
        }
        self.record(Delivery::Open);
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use super::*;

    #[test]
    fn a_checkout_result_cannot_consume_an_identically_named_poll() {
        use crate::event::Kind;
        let mut kept = Kept::default();
        let event = |kind, at| Event {
            trigger: "change".into(),
            kind,
            id: "change:run-1".into(),
            at,
            data: serde_json::Value::Null,
        };
        kept.enqueue(event(Kind::Poll, 20));
        kept.enqueue(event(Kind::Change(None), 21));
        kept.enqueue(event(Kind::Change(None), 22));
        assert_eq!(kept.queued(), 2);
        assert_eq!(kept.fired["change"], 20);
    }

    #[test]
    fn failed_stream_flush_can_be_retried_without_another_frame() {
        heiko_testing::block_on_io(async {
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
        });
    }

    #[test]
    fn one_agent_cannot_hold_another_agents_inbox_lock() {
        heiko_testing::block_on_io(async {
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
        });
    }
}

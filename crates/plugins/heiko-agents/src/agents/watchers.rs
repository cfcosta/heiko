//! A subscription belongs to one agent's current trigger declaration.
//! Replacing it also replaces its connection status and cancels the old
//! task. A late disconnect can only touch the retired status.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::stream;

#[derive(Clone, Default)]
pub(super) struct Status(Arc<AtomicBool>);

impl Status {
    pub fn set(&self, open: bool) {
        self.0.store(open, Ordering::Relaxed);
    }
}

/// A request belongs to one particular activation. A subsequent publish
/// can replace the item's key function without changing any of the
/// declarative parameters of the request.
pub(super) struct Watch<K> {
    pub agent: AgentId,
    pub name: String,
    pub kind: K,
    active: Arc<Live>,
}

impl<K> Watch<K> {
    pub(super) fn bind(
        agent: AgentId,
        name: String,
        kind: K,
        active: &Arc<Live>,
    ) -> Self {
        Self {
            agent,
            name,
            kind,
            active: active.clone(),
        }
    }

    /// A stale result cannot advance the new program's cursor, even if
    /// activation occurred after the request finished but before commit.
    pub(super) fn cursor<'a, C: 'a>(
        &self,
        kept: &'a mut Kept,
        collection: impl FnOnce(&'a mut Kept) -> &'a mut Triggers<C>,
    ) -> Option<&'a mut C> {
        if kept.definition.active() != Some(self.active.edition) {
            return None;
        }
        collection(kept).get_mut(&self.name)
    }

    pub(super) async fn evaluate(
        &self,
        script: &'static str,
        input: Value,
    ) -> Result<Value, String> {
        self.active
            .package
            .evaluate(
                &self.agent.to_string(),
                script,
                input,
                Duration::from_secs(2),
                CancellationToken::new(),
            )
            .await
    }
}

struct Going {
    edition: Edition,
    status: Status,
    task: tokio::task::AbortHandle,
}

impl Drop for Going {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) type Triggers<K> = BTreeMap<String, K>;
type ByAgent = BTreeMap<AgentId, BTreeMap<String, Going>>;

pub(super) struct WatcherPool {
    going: std::sync::Mutex<ByAgent>,
    pub(super) waits: (Duration, Duration),
}

impl Default for WatcherPool {
    fn default() -> Self {
        Self {
            going: Default::default(),
            waits: (stream::FIRST_WAIT, stream::LONGEST_WAIT),
        }
    }
}

impl WatcherPool {
    pub(super) fn open(&self) -> BTreeSet<(AgentId, String)> {
        let going = self.going.lock().expect("not poisoned");
        going
            .iter()
            .flat_map(|(agent, triggers)| {
                triggers
                    .iter()
                    .filter(|(_, task)| task.status.0.load(Ordering::Relaxed))
                    .map(|(name, _)| (*agent, name.clone()))
            })
            .collect()
    }

    pub(super) fn close(&self) {
        self.going.lock().expect("not poisoned").clear();
    }

    pub(super) fn retain_agents(&self, agents: &BTreeMap<AgentId, Read>) {
        self.going
            .lock()
            .expect("not poisoned")
            .retain(|name, _| agents.get(name).and_then(Read::live).is_some());
    }

    pub(super) fn reconcile<K, F: Future<Output = ()> + Send + 'static>(
        &self,
        owner: &Agents,
        agent: AgentId,
        active: &Arc<Live>,
        wanted: Triggers<K>,
        run: fn(Agents, Watch<K>, Status) -> F,
    ) -> bool {
        let mut all = self.going.lock().expect("not poisoned");
        let going = all.entry(agent).or_default();
        let before = going.len();
        going.retain(|name, item| {
            item.edition == active.edition
                && wanted.contains_key(name)
                && !item.task.is_finished()
        });
        let mut changed = before != going.len();
        for (name, kind) in wanted {
            going.entry(name).or_insert_with_key(|name| {
                let status = Status::default();
                let task = run(
                    owner.worker(),
                    Watch::bind(agent, name.clone(), kind, active),
                    status.clone(),
                );
                let task = tokio::spawn(
                    owner.0.shutdown.clone().run_until_cancelled_owned(task),
                );
                changed = true;
                Going {
                    edition: active.edition,
                    status,
                    task: task.abort_handle(),
                }
            });
        }
        changed
    }
}

/// Reuse a cursor only while its declaration is unchanged.
pub(super) fn sync<K: PartialEq + Clone, V>(
    map: &mut BTreeMap<String, V>,
    declared: &Triggers<K>,
    kind_of: impl Fn(&V) -> &K,
    make: impl Fn(K) -> V,
) {
    map.retain(|name, entry| declared.get(name) == Some(kind_of(entry)));
    for (name, kind) in declared {
        map.entry(name.clone())
            .or_insert_with(|| make(kind.clone()));
    }
}

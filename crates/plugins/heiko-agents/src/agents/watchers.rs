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

struct Going<K> {
    kind: K,
    status: Status,
    task: tokio::task::AbortHandle,
}

impl<K> Drop for Going<K> {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) type Triggers<K> = BTreeMap<String, K>;
type ByAgent<K> = BTreeMap<String, BTreeMap<String, Going<K>>>;

pub(super) struct WatcherPool<K> {
    going: std::sync::Mutex<ByAgent<K>>,
    pub(super) waits: (Duration, Duration),
}

impl<K> Default for WatcherPool<K> {
    fn default() -> Self {
        Self {
            going: Default::default(),
            waits: (stream::FIRST_WAIT, stream::LONGEST_WAIT),
        }
    }
}

impl<K: Clone + PartialEq> WatcherPool<K> {
    pub(super) fn open(&self) -> BTreeSet<(String, String)> {
        let going = self.going.lock().expect("not poisoned");
        going
            .iter()
            .flat_map(|(agent, triggers)| {
                triggers
                    .iter()
                    .filter(|(_, task)| task.status.0.load(Ordering::Relaxed))
                    .map(|(name, _)| (agent.clone(), name.clone()))
            })
            .collect()
    }

    pub(super) fn close(&self) {
        self.going.lock().expect("not poisoned").clear();
    }

    pub(super) fn retain_agents(&self, agents: &BTreeMap<String, Read>) {
        self.going
            .lock()
            .expect("not poisoned")
            .retain(|name, _| agents.contains_key(name));
    }

    pub(super) fn reconcile<F: Future<Output = ()> + Send + 'static>(
        &self,
        owner: &Agents,
        agent: &str,
        wanted: Triggers<K>,
        run: fn(Agents, String, String, K, Status) -> F,
    ) -> bool {
        let mut all = self.going.lock().expect("not poisoned");
        let going = all.entry(agent.to_owned()).or_default();
        let before = going.len();
        going.retain(|name, item| {
            wanted.get(name) == Some(&item.kind) && !item.task.is_finished()
        });
        let mut changed = before != going.len();
        for (name, kind) in wanted {
            going.entry(name).or_insert_with_key(|name| {
                let status = Status::default();
                let task = run(
                    owner.worker(),
                    agent.to_owned(),
                    name.clone(),
                    kind.clone(),
                    status.clone(),
                );
                let task = tokio::spawn(
                    owner.0.shutdown.clone().run_until_cancelled_owned(task),
                );
                changed = true;
                Going {
                    kind,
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

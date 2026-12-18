//! Shared lifecycle pool for long-lived agent trigger tasks (streams and
//! MCP resource watches): tracks active tasks, open subscriptions, retry
//! waits, and deduplicated event queueing.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::stream;

/// Active trigger tasks and those currently connected/subscribed.
pub(super) struct WatcherPool {
    going: std::sync::Mutex<BTreeMap<(String, String), Going>>,
    open: std::sync::Mutex<BTreeSet<(String, String)>>,
    /// How long a task waits to start again: after its first failure,
    /// and at most.
    pub(super) waits: (Duration, Duration),
}

impl Default for WatcherPool {
    fn default() -> Self {
        Self {
            going: std::sync::Mutex::default(),
            open: std::sync::Mutex::default(),
            waits: (stream::FIRST_WAIT, stream::LONGEST_WAIT),
        }
    }
}

/// A running watcher task: what it watches, and how to stop it.
struct Going {
    kind: TriggerKind,
    cancel: CancellationToken,
}

impl WatcherPool {
    /// The tasks currently connected/subscribed, by agent and trigger.
    pub(super) async fn open(&self) -> BTreeSet<(String, String)> {
        self.open.lock().expect("not poisoned").clone()
    }

    pub(super) fn mark_open(&self, key: (String, String)) {
        self.open.lock().expect("not poisoned").insert(key);
    }

    pub(super) fn mark_closed(&self, key: &(String, String)) {
        self.open.lock().expect("not poisoned").remove(key);
    }

    /// Cancels every running task and clears the pool.
    pub(super) fn close(&self) {
        let mut going = self.going.lock().expect("not poisoned");
        for going in going.values() {
            going.cancel.cancel();
        }
        going.clear();
    }

    /// Stops tasks removed or changed in `declared`, and spawns new ones
    /// via `spawn`. Returns whether the running set changed.
    pub(super) fn reconcile(
        &self,
        declared: Vec<(String, Vec<(String, TriggerKind)>)>,
        mut spawn: impl FnMut((String, String), TriggerKind, CancellationToken),
    ) -> bool {
        let wanted: BTreeMap<(String, String), TriggerKind> = declared
            .into_iter()
            .flat_map(|(agent, triggers)| {
                triggers
                    .into_iter()
                    .map(move |(name, kind)| ((agent.clone(), name), kind))
            })
            .collect();
        let mut changed = false;
        let mut going = self.going.lock().expect("not poisoned");
        going.retain(|key, going| {
            let keep = wanted.get(key) == Some(&going.kind);
            if !keep {
                going.cancel.cancel();
                changed = true;
            }
            keep
        });
        for (key, kind) in wanted {
            if going.contains_key(&key) {
                continue;
            }
            let cancel = CancellationToken::new();
            going.insert(
                key.clone(),
                Going {
                    kind: kind.clone(),
                    cancel: cancel.clone(),
                },
            );
            spawn(key, kind, cancel);
            changed = true;
        }
        changed
    }
}

impl Agents {
    /// Keeps a task of `pool` going for each trigger `declared` names,
    /// by agent, and only those: one removed or changed stops, one new
    /// starts as `run`. What each agent keeps of them, `kept_of`,
    /// follows. Whether anything changed.
    pub(super) async fn keep_triggers<V, F>(
        &self,
        pool: &WatcherPool,
        declared: Vec<(String, Vec<(String, TriggerKind)>)>,
        kept_of: fn(&mut Kept) -> &mut BTreeMap<String, V>,
        kind_of: fn(&V) -> &TriggerKind,
        make: fn(TriggerKind) -> V,
        run: fn(Agents, String, String, TriggerKind, CancellationToken) -> F,
    ) -> bool
    where
        V: Clone + PartialEq,
        F: Future<Output = ()> + Send + 'static,
    {
        let mut changed = false;
        for (agent, triggers) in &declared {
            changed |= self
                .with_kept(agent, |kept| {
                    reconcile_kept(kept_of(kept), triggers, kind_of, make)
                })
                .await;
        }
        changed |= pool.reconcile(declared, |(agent, trigger), kind, cancel| {
            tokio::spawn(run(self.clone(), agent, trigger, kind, cancel));
        });
        changed
    }
}

/// The triggers `read`'s live version declares that match `keep`.
pub(super) fn declared(
    read: &Read,
    keep: impl Fn(&TriggerKind) -> bool,
) -> Vec<(String, TriggerKind)> {
    read.live
        .iter()
        .flat_map(|live| &live.declared.triggers)
        .filter(|trigger| keep(&trigger.kind))
        .map(|trigger| (trigger.name.clone(), trigger.kind.clone()))
        .collect()
}

/// Reconciles a per-agent kept trigger map against `declared`, returning
/// whether the map changed.
pub(super) fn reconcile_kept<V: Clone + PartialEq>(
    map: &mut BTreeMap<String, V>,
    declared: &[(String, TriggerKind)],
    kind_of: impl Fn(&V) -> &TriggerKind,
    make: impl Fn(TriggerKind) -> V,
) -> bool {
    let before = map.clone();
    map.retain(|name, entry| {
        declared
            .iter()
            .any(|(d, kind)| d == name && *kind == *kind_of(entry))
    });
    for (name, kind) in declared {
        map.entry(name.clone())
            .or_insert_with(|| make(kind.clone()));
    }
    *map != before
}

/// Records `trigger` as fired at `at` and appends `Event` to `kept.queue`
/// unless an event with the same `(trigger, id)` is already queued.
pub(super) fn enqueue_event(
    kept: &mut Kept,
    trigger: &str,
    kind: Kind,
    id: String,
    at: i64,
    data: Value,
) {
    kept.fired.insert(trigger.to_owned(), at);
    let known = kept
        .queue
        .iter()
        .any(|queued| queued.trigger == trigger && queued.id == id);
    if !known {
        kept.queue.push(Event {
            trigger: trigger.to_owned(),
            kind,
            id,
            at,
            data,
        });
    }
}

//! High-level delta-state CRDT types for Heiko (ADR 0072):
//! - [`LwwReg`]: HLC last-writer-wins register (for symmetric toggles like
//!   `closed` and `model.hidden`).
//! - [`CausalLwwMap`]: Tombstone-free causal observed-remove map with
//!   deterministic HLC projection on concurrent writes (for `ui_state`,
//!   per-agent defaults, goals, todo fields).
//! - [`AwSet`]: Tombstone-free observed-remove add-wins set (for
//!   `hidden_repos`).
//! - [`TextLeaf`] + [`LwwText`]: Pluggable draft-text leaf trait (Phase 1
//!   LWW; Phase 2 Eg-walker drop-in).
//! - [`IntentLog`] + [`ExecutedIntents`]: Durable add-only command log with
//!   exactly-once host execution across restarts, clock jumps, and re-pairings.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    dot::{Dot, DotContext, Hlc, ReplicaId},
    store::{Causal, DotFun, DotMap, DotSet, DotStore, JoinSemilattice},
};

/// Pure HLC last-writer-wins register.
///
/// Use for fields that always have a value (such as `closed: bool`,
/// `model_hidden: bool`, or `default_model`) where concurrent updates resolve
/// symmetrically by latest [`Hlc`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LwwReg<T> {
    pub value: T,
    pub stamp: Hlc,
}

impl<T> LwwReg<T> {
    pub const fn new(value: T, stamp: Hlc) -> Self {
        Self { value, stamp }
    }

    /// Updates the register if `stamp > self.stamp`, returning `true` when
    /// the local state changed.
    pub fn set(&mut self, value: T, stamp: Hlc) -> bool {
        if stamp > self.stamp {
            self.value = value;
            self.stamp = stamp;
            true
        } else {
            false
        }
    }
}

impl<T> JoinSemilattice for LwwReg<T> {
    fn join(&mut self, other: Self) {
        if other.stamp > self.stamp {
            *self = other;
        }
    }
}

/// Tombstone-free causal map with HLC projection on concurrent writes.
///
/// Backed by `Causal<DotMap<K, DotFun<(Hlc, V)>>>`:
/// - Removing a key deletes its dots from the map while keeping them
///   compressed inside `DotContext` (`O(0)` permanent tombstone overhead).
/// - Concurrent offline edits to the same key both survive in `DotFun` and
///   project deterministically to the highest [`Hlc`] ("later edit wins");
///   the next edit subsumes all concurrent dots.
/// - `delta_since(&remote_ctx)` extracts the minimal delta needed by a peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound(
    serialize = "K: Ord + Serialize, V: Serialize",
    deserialize = "K: Ord + Deserialize<'de>, V: Deserialize<'de>"
))]
pub struct CausalLwwMap<K: Ord, V> {
    pub inner: Causal<DotMap<K, DotFun<(Hlc, V)>>>,
}

impl<K: Ord, V> Default for CausalLwwMap<K, V> {
    fn default() -> Self {
        Self {
            inner: Causal::default(),
        }
    }
}

/// Delta payload emitted by [`CausalLwwMap`] mutations and `delta_since`.
pub type CausalLwwMapDelta<K, V> = Causal<DotMap<K, DotFun<(Hlc, V)>>>;

impl<K: Ord + Clone, V: Clone + PartialEq> CausalLwwMap<K, V> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn context(&self) -> &DotContext {
        &self.inner.context
    }

    pub fn is_empty(&self) -> bool {
        self.inner.store.is_empty()
    }

    pub fn len(&self) -> usize {
        self.inner.store.0.len()
    }

    /// Sets `key` to `value` at `stamp`, mutating `self` in place and
    /// returning the minimal delta for peers.
    pub fn set(
        &mut self,
        key: K,
        value: V,
        replica: ReplicaId,
        stamp: Hlc,
    ) -> CausalLwwMapDelta<K, V> {
        let dot = self.inner.context.next_dot(replica);
        let mut delta_ctx = DotContext::new();
        delta_ctx.insert(dot);
        if let Some(prev) = self.inner.store.0.remove(&key) {
            prev.collect_dots(&mut delta_ctx);
        }
        let mut fun = DotFun::default();
        fun.insert(dot, (stamp, value));
        self.inner.store.0.insert(key.clone(), fun.clone());
        let mut delta_map = DotMap::default();
        delta_map.0.insert(key, fun);
        Causal {
            store: delta_map,
            context: delta_ctx,
        }
    }

    /// Removes `key`, mutating `self` in place and returning a zero-tombstone
    /// causal delta containing only the removed dots in its `DotContext`.
    pub fn remove(&mut self, key: &K) -> CausalLwwMapDelta<K, V> {
        let mut delta_ctx = DotContext::new();
        if let Some(prev) = self.inner.store.0.remove(key) {
            prev.collect_dots(&mut delta_ctx);
        }
        Causal {
            store: DotMap::default(),
            context: delta_ctx,
        }
    }

    /// Returns the winning value for `key` (highest [`Hlc`] among live dots).
    pub fn get(&self, key: &K) -> Option<&V> {
        self.get_with_stamp(key).map(|(_, v)| v)
    }

    /// Returns the winning `(Hlc, &V)` pair for `key`.
    pub fn get_with_stamp(&self, key: &K) -> Option<(Hlc, &V)> {
        let fun = self.inner.store.0.get(key)?;
        fun.values()
            .max_by_key(|(stamp, _)| *stamp)
            .map(|(stamp, value)| (*stamp, value))
    }

    /// Iterates over `(key, winning_value)` in canonical sorted key order.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.inner.store.0.iter().filter_map(|(k, fun)| {
            fun.values()
                .max_by_key(|(stamp, _)| *stamp)
                .map(|(_, value)| (k, value))
        })
    }

    /// Extracts the optimal delta needed by a peer with `remote_ctx`.
    pub fn delta_since(
        &self,
        remote_ctx: &DotContext,
    ) -> CausalLwwMapDelta<K, V> {
        self.inner.delta_since(remote_ctx)
    }

    /// Returns a minimal delta carrying only the live dots for `key` (empty
    /// if `key` is absent).
    pub fn entry_delta(&self, key: &K) -> CausalLwwMapDelta<K, V> {
        let mut store = DotMap::default();
        let mut context = DotContext::new();
        if let Some(fun) = self.inner.store.0.get(key) {
            fun.collect_dots(&mut context);
            store.0.insert(key.clone(), fun.clone());
        }
        Causal { store, context }
    }

    /// Wraps a delta into a standalone [`CausalLwwMap`] value.
    pub fn from_delta(delta: CausalLwwMapDelta<K, V>) -> Self {
        Self { inner: delta }
    }

    /// Returns the maximum [`Hlc`] timestamp across all live entries, if any.
    pub fn max_hlc(&self) -> Option<Hlc> {
        self.inner
            .store
            .0
            .values()
            .flat_map(|fun| fun.values().map(|(stamp, _)| *stamp))
            .max()
    }

    /// Retains only entries whose key satisfies `keep` (used for stripping
    /// computer-only plugin entries before crossing to phones).
    pub fn retain_keys(&mut self, keep: impl Fn(&K) -> bool) {
        self.inner.store.0.retain(|k, _| keep(k));
    }

    /// Joins an incoming delta (or full state) into `self`.
    pub fn join_delta(&mut self, delta: CausalLwwMapDelta<K, V>) {
        self.inner.join(delta);
    }
}

impl<K: Ord + Clone, V: Clone + PartialEq> JoinSemilattice
    for CausalLwwMap<K, V>
{
    fn join(&mut self, other: Self) {
        self.inner.join(other.inner);
    }
}

/// Tombstone-free observed-remove add-wins set (`Causal<DotMap<T, DotSet>>`).
///
/// Used for sets like `hidden_repos`: concurrent add + remove keeps the
/// element, while causal removals drop all observed dots with zero permanent
/// tombstone entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound(
    serialize = "T: Ord + Serialize",
    deserialize = "T: Ord + Deserialize<'de>"
))]
pub struct AwSet<T: Ord> {
    pub inner: Causal<DotMap<T, DotSet>>,
}

impl<T: Ord> Default for AwSet<T> {
    fn default() -> Self {
        Self {
            inner: Causal::default(),
        }
    }
}

/// Delta payload emitted by [`AwSet`] mutations and `delta_since`.
pub type AwSetDelta<T> = Causal<DotMap<T, DotSet>>;

impl<T: Ord + Clone> AwSet<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn context(&self) -> &DotContext {
        &self.inner.context
    }

    pub fn contains(&self, elem: &T) -> bool {
        self.inner.store.0.contains_key(elem)
    }

    pub fn is_empty(&self) -> bool {
        self.inner.store.is_empty()
    }

    pub fn len(&self) -> usize {
        self.inner.store.0.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.inner.store.0.keys()
    }

    /// Inserts `elem`, returning the minimal delta.
    pub fn insert(&mut self, elem: T, replica: ReplicaId) -> AwSetDelta<T> {
        let dot = self.inner.context.next_dot(replica);
        let mut delta_ctx = DotContext::new();
        delta_ctx.insert(dot);
        if let Some(prev) = self.inner.store.0.remove(&elem) {
            prev.collect_dots(&mut delta_ctx);
        }
        let mut set = DotSet::default();
        set.insert(dot);
        self.inner.store.0.insert(elem.clone(), set.clone());
        let mut delta_map = DotMap::default();
        delta_map.0.insert(elem, set);
        Causal {
            store: delta_map,
            context: delta_ctx,
        }
    }

    /// Removes `elem`, returning a zero-tombstone delta carrying only the
    /// observed dots in `context`.
    pub fn remove(&mut self, elem: &T) -> AwSetDelta<T> {
        let mut delta_ctx = DotContext::new();
        if let Some(prev) = self.inner.store.0.remove(elem) {
            prev.collect_dots(&mut delta_ctx);
        }
        Causal {
            store: DotMap::default(),
            context: delta_ctx,
        }
    }

    /// Wraps a delta into a standalone [`AwSet`] value.
    pub fn from_delta(delta: AwSetDelta<T>) -> Self {
        Self { inner: delta }
    }

    pub fn delta_since(&self, remote_ctx: &DotContext) -> AwSetDelta<T> {
        self.inner.delta_since(remote_ctx)
    }

    pub fn join_delta(&mut self, delta: AwSetDelta<T>) {
        self.inner.join(delta);
    }
}

impl<T: Ord + Clone> JoinSemilattice for AwSet<T> {
    fn join(&mut self, other: Self) {
        self.inner.join(other.inner);
    }
}

/// Pluggable draft-text CRDT leaf trait (ADR 0072).
///
/// Phase 1 implements this with [`LwwText`] (`LwwReg<String>`); Phase 2 can
/// substitute an Eg-walker collaborative text CRDT without altering the sync
/// protocol or Merkle tree.
pub trait TextLeaf: Clone + PartialEq + JoinSemilattice {
    fn text(&self) -> &str;
}

/// Phase 1 draft-text leaf backed by [`LwwReg<String>`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LwwText(pub LwwReg<String>);

impl LwwText {
    pub fn new(text: impl Into<String>, stamp: Hlc) -> Self {
        Self(LwwReg::new(text.into(), stamp))
    }

    pub fn set(&mut self, text: impl Into<String>, stamp: Hlc) -> bool {
        self.0.set(text.into(), stamp)
    }

    pub const fn stamp(&self) -> Hlc {
        self.0.stamp
    }
}

impl JoinSemilattice for LwwText {
    fn join(&mut self, other: Self) {
        self.0.join(other.0);
    }
}

impl TextLeaf for LwwText {
    fn text(&self) -> &str {
        &self.0.value
    }
}

/// One side-effecting command emitted by a device (Class C).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentEntry<I> {
    pub dot: Dot,
    pub payload: I,
}

/// Phone's durable add-only pending intent log.
///
/// Counter is persisted monotonically alongside [`ReplicaId`] — never derived
/// from wall time — so clock rollbacks, restarts, and re-pairings never lose
/// or duplicate commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentLog<I> {
    pub replica: ReplicaId,
    pub next_counter: u64,
    pub pending: BTreeMap<Dot, I>,
}

impl<I: Clone> IntentLog<I> {
    pub fn new(replica: ReplicaId) -> Self {
        Self {
            replica,
            next_counter: 1,
            pending: BTreeMap::new(),
        }
    }

    /// Appends a new command with a strictly monotonic `Dot` and returns it.
    pub fn push(&mut self, payload: I) -> IntentEntry<I> {
        let counter = self.next_counter;
        self.next_counter = self
            .next_counter
            .checked_add(1)
            .expect("intent counter overflow");
        let dot = Dot::new(self.replica, counter);
        self.pending.insert(dot, payload.clone());
        IntentEntry { dot, payload }
    }

    /// Returns all pending intents not yet present in the host's
    /// `executed` context, in causal counter order.
    pub fn pending_for(&self, executed: &DotContext) -> Vec<IntentEntry<I>> {
        self.pending
            .iter()
            .filter(|(dot, _)| !executed.contains(**dot))
            .map(|(&dot, payload)| IntentEntry {
                dot,
                payload: payload.clone(),
            })
            .collect()
    }

    /// Prunes every intent already confirmed executed by the host.
    pub fn acknowledge(&mut self, executed: &DotContext) {
        self.pending.retain(|dot, _| !executed.contains(*dot));
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

/// Host's durable set of already-executed intent dots (`DotContext`).
///
/// Checking and recording a dot atomically before/with execution guarantees
/// at-most-once execution even across retries, restarts, and re-pairings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutedIntents {
    pub context: DotContext,
}

impl ExecutedIntents {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` and records `dot` if this intent has never been executed;
    /// returns `false` if it is a duplicate.
    pub fn take(&mut self, dot: Dot) -> bool {
        if dot.counter == 0 || self.context.contains(dot) {
            return false;
        }
        self.context.insert(dot);
        true
    }

    /// Removes `dot` from the executed set (used strictly to roll back an
    /// unpersisted in-memory `take` when disk persistence fails).
    pub fn remove(&mut self, dot: Dot) {
        self.context.remove(dot);
    }

    pub fn contains(&self, dot: Dot) -> bool {
        self.context.contains(dot)
    }

    /// Returns only the executed dots belonging to `replica`.
    pub fn for_replica(&self, replica: ReplicaId) -> DotContext {
        self.context.for_replica(replica)
    }

    /// Returns the compressed causal context for acknowledging phones.
    pub fn context(&self) -> &DotContext {
        &self.context
    }

    /// Merges another `ExecutedIntents` (semilattice union).
    pub fn join(&mut self, other: &ExecutedIntents) {
        self.context.join(&other.context);
    }

    /// Convenience helper returning all distinct replicas known to the host.
    pub fn replicas(&self) -> BTreeSet<ReplicaId> {
        self.context.replicas()
    }
}

impl JoinSemilattice for ExecutedIntents {
    fn join(&mut self, other: Self) {
        ExecutedIntents::join(self, &other);
    }
}

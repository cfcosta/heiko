//! High-level delta-state CRDT types for Heiko (ADR 0072):
//! - [`CausalLwwMap`]: Tombstone-free causal observed-remove map with
//!   deterministic HLC projection on concurrent writes (for `ui_state`,
//!   `closed`, model defaults/visibility, and plugin records).
//! - [`AwSet`]: Tombstone-free observed-remove add-wins set (for
//!   `hidden_projects`).
//! - [`ExecutedIntents`]: Host's durable set of executed command dots for
//!   at-most-once execution across restarts, clock jumps, and re-pairings.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    dot::{Dot, DotContext, Hlc, ReplicaId},
    store::{Causal, DotFun, DotMap, DotSet, DotStore, JoinSemilattice},
};

/// Tombstone-free causal map with HLC projection on concurrent writes.
///
/// Backed by `Causal<DotMap<K, DotFun<(Hlc, V)>>>`:
/// - Removing a key deletes its dots from the map while keeping them
///   compressed inside `DotContext` (`O(0)` permanent tombstone overhead).
/// - Concurrent offline edits to the same key both survive in `DotFun` and
///   project deterministically to the highest [`Hlc`] ("later edit wins");
///   the next edit subsumes all concurrent dots.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(bound(
    serialize = "K: Ord + Serialize, V: Serialize",
    deserialize = "K: Ord + Deserialize<'de>, V: Deserialize<'de>"
))]
pub struct CausalLwwMap<K: Ord, V> {
    #[n(0)]
    pub inner: Causal<DotMap<K, DotFun<(Hlc, V)>>>,
}

impl<K: Ord, V> Default for CausalLwwMap<K, V> {
    fn default() -> Self {
        Self {
            inner: Causal::default(),
        }
    }
}

/// Delta payload emitted by [`CausalLwwMap`] mutations.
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

    /// Returns a live-entry delta carrying only the currently live dots for
    /// `key` (empty if `key` is absent).
    ///
    /// Note: this is single-key live-entry extraction, not a minimum delta
    /// against a peer's lattice state; use [`Self::delta_against`] or
    /// [`Self::delta_since_state`] for Enes et al. §III.B minimum deltas.
    pub fn entry_delta(&self, key: &K) -> CausalLwwMapDelta<K, V> {
        let mut store = DotMap::default();
        let mut context = DotContext::new();
        if let Some(fun) = self.inner.store.0.get(key) {
            fun.collect_dots(&mut context);
            store.0.insert(key.clone(), fun.clone());
        }
        Causal { store, context }
    }

    /// Computes the Enes et al. §III.B minimum delta against `peer`'s full
    /// lattice state (using both `peer.context()` and `peer`'s live dots).
    pub fn delta_against(&self, peer: &Self) -> CausalLwwMapDelta<K, V> {
        self.inner.delta_against(&peer.inner)
    }

    /// Computes the Enes et al. §III.B minimum delta given a peer's causal
    /// context and live dot set.
    pub fn delta_since_state(
        &self,
        peer_context: &DotContext,
        peer_live: &DotContext,
    ) -> CausalLwwMapDelta<K, V> {
        self.inner.delta_since_state(peer_context, peer_live)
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
    ///
    /// Also removes dropped entries' dots from `context` so the stripped
    /// view is causally unaware of stripped keys instead of fabricating
    /// causal deletions when joined back into the host.
    pub fn retain_keys(&mut self, keep: impl Fn(&K) -> bool) {
        let mut dropped_dots = Vec::new();
        self.inner.store.0.retain(|k, fun| {
            if keep(k) {
                true
            } else {
                dropped_dots.extend(fun.0.keys().copied());
                false
            }
        });
        for dot in dropped_dots {
            self.inner.context.remove(dot);
        }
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
/// Used for sets like `hidden_projects`: concurrent add + remove keeps the
/// element, while causal removals drop all observed dots with zero permanent
/// tombstone entries.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(bound(
    serialize = "T: Ord + Serialize",
    deserialize = "T: Ord + Deserialize<'de>"
))]
pub struct AwSet<T: Ord> {
    #[n(0)]
    pub inner: Causal<DotMap<T, DotSet>>,
}

impl<T: Ord> Default for AwSet<T> {
    fn default() -> Self {
        Self {
            inner: Causal::default(),
        }
    }
}

/// Delta payload emitted by [`AwSet`] mutations.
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

    /// Computes the Enes et al. §III.B minimum delta against `peer`'s full
    /// lattice state (using both `peer.context()` and `peer`'s live dots).
    pub fn delta_against(&self, peer: &Self) -> AwSetDelta<T> {
        self.inner.delta_against(&peer.inner)
    }

    /// Computes the Enes et al. §III.B minimum delta given a peer's causal
    /// context and live dot set.
    pub fn delta_since_state(
        &self,
        peer_context: &DotContext,
        peer_live: &DotContext,
    ) -> AwSetDelta<T> {
        self.inner.delta_since_state(peer_context, peer_live)
    }

    /// Wraps a delta into a standalone [`AwSet`] value.
    pub fn from_delta(delta: AwSetDelta<T>) -> Self {
        Self { inner: delta }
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

/// Host's durable set of already-executed intent dots (`DotContext`).
///
/// Checking and recording a dot atomically before/with execution guarantees
/// at-most-once execution even across retries, restarts, and re-pairings.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ExecutedIntents {
    #[n(0)]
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

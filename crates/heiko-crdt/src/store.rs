//! Causal dot stores for tombstone-free delta-state CRDTs
//! (Almeida–Shoker–Baquero 2018).
//!
//! A causal delta-CRDT pairs a [`DotStore`] with a shared [`DotContext`].
//! Deletions drop dots from the store while retaining them inside the
//! interval-compressed `DotContext`, achieving zero steady-state tombstone
//! overhead.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::dot::{Dot, DotContext};

/// A join-semilattice: commutative, associative, and idempotent merge.
pub trait JoinSemilattice {
    fn join(&mut self, other: Self);
}

/// Composable storage kernel paired with a [`DotContext`].
pub trait DotStore: Default + Clone + PartialEq {
    /// Returns whether this store holds zero live dots.
    fn is_empty(&self) -> bool;

    /// Collects all live dots present in this store into a [`DotContext`].
    fn collect_dots(&self, into: &mut DotContext);

    /// Joins `other` (with `other_ctx`) into `self` (with `self_ctx`),
    /// preserving dots that are either present in both stores or unseen by the
    /// opposite context.
    fn join_with_context(
        &mut self,
        self_ctx: &DotContext,
        other: Self,
        other_ctx: &DotContext,
    );

    /// Returns a store containing only the live dots of `self` that are absent
    /// from `peer_ctx` (the live component of an Enes et al. §III.B minimum
    /// delta).
    fn filter_unseen(&self, peer_ctx: &DotContext) -> Self;
}

/// A set of live dots (building block for [`crate::types::AwSet`]).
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
#[cbor(transparent)]
pub struct DotSet(#[n(0)] pub BTreeSet<Dot>);

impl DotSet {
    pub fn insert(&mut self, dot: Dot) -> bool {
        self.0.insert(dot)
    }
}

impl DotStore for DotSet {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn collect_dots(&self, into: &mut DotContext) {
        for &dot in &self.0 {
            into.insert(dot);
        }
    }

    fn join_with_context(
        &mut self,
        self_ctx: &DotContext,
        other: Self,
        other_ctx: &DotContext,
    ) {
        // Keep dots in `self` that are either also in `other` OR not yet seen
        // by `other_ctx`.
        self.0
            .retain(|dot| other.0.contains(dot) || !other_ctx.contains(*dot));
        // Add dots from `other` that `self_ctx` has not yet seen.
        for dot in other.0 {
            if !self_ctx.contains(dot) {
                self.0.insert(dot);
            }
        }
    }

    fn filter_unseen(&self, peer_ctx: &DotContext) -> Self {
        Self(
            self.0
                .iter()
                .copied()
                .filter(|dot| !peer_ctx.contains(*dot))
                .collect(),
        )
    }
}

/// A map from live dots to immutable payloads (building block for causal
/// multi-value / HLC-projected registers).
///
/// Because each `Dot` is minted once by a single replica for one payload, two
/// replicas storing the same `Dot` always hold equal values `V`.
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
#[cbor(transparent)]
pub struct DotFun<V>(#[n(0)] pub BTreeMap<Dot, V>);

impl<V> Default for DotFun<V> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<V> DotFun<V> {
    pub fn insert(&mut self, dot: Dot, value: V) -> Option<V> {
        self.0.insert(dot, value)
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.0.values()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Dot, &V)> {
        self.0.iter()
    }
}

impl<V: Clone + PartialEq> DotStore for DotFun<V> {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn collect_dots(&self, into: &mut DotContext) {
        for &dot in self.0.keys() {
            into.insert(dot);
        }
    }

    fn join_with_context(
        &mut self,
        self_ctx: &DotContext,
        other: Self,
        other_ctx: &DotContext,
    ) {
        self.0.retain(|dot, _| {
            other.0.contains_key(dot) || !other_ctx.contains(*dot)
        });
        for (dot, value) in other.0 {
            if !self_ctx.contains(dot) {
                self.0.entry(dot).or_insert(value);
            }
        }
    }

    fn filter_unseen(&self, peer_ctx: &DotContext) -> Self {
        Self(
            self.0
                .iter()
                .filter(|(dot, _)| !peer_ctx.contains(**dot))
                .map(|(&dot, value)| (dot, value.clone()))
                .collect(),
        )
    }
}

/// Observed-remove map from key `K` to nested [`DotStore`] `V`.
///
/// Invariant: empty entries are pruned automatically so structural equality
/// (`==`) matches semantic equality and canonical hashing is unique.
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
#[cbor(transparent)]
pub struct DotMap<K: Ord, V>(#[n(0)] pub BTreeMap<K, V>);

impl<K: Ord, V> Default for DotMap<K, V> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<K: Ord + Clone, V: DotStore> DotStore for DotMap<K, V> {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn collect_dots(&self, into: &mut DotContext) {
        for value in self.0.values() {
            value.collect_dots(into);
        }
    }

    fn join_with_context(
        &mut self,
        self_ctx: &DotContext,
        mut other: Self,
        other_ctx: &DotContext,
    ) {
        // Keys present in `self`: join in place with matching entry in `other`
        // (or empty store if absent, dropping dots superseded by `other_ctx`).
        self.0.retain(|key, val| {
            let other_val = other.0.remove(key).unwrap_or_default();
            val.join_with_context(self_ctx, other_val, other_ctx);
            !val.is_empty()
        });
        // Remaining keys only in `other`: join against empty local store.
        for (key, other_val) in other.0 {
            let mut val = V::default();
            val.join_with_context(self_ctx, other_val, other_ctx);
            if !val.is_empty() {
                self.0.insert(key, val);
            }
        }
    }

    fn filter_unseen(&self, peer_ctx: &DotContext) -> Self {
        let mut out = BTreeMap::new();
        for (key, val) in &self.0 {
            let filtered = val.filter_unseen(peer_ctx);
            if !filtered.is_empty() {
                out.insert(key.clone(), filtered);
            }
        }
        Self(out)
    }
}

/// A causal delta-state CRDT: `store` paired with its shared [`DotContext`].
///
/// Both full states and incremental deltas share the exact same type
/// `Causal<S>` and combine via [`JoinSemilattice::join`].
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
pub struct Causal<S> {
    #[n(0)]
    pub store: S,
    #[n(1)]
    pub context: DotContext,
}

impl<S: DotStore> Causal<S> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the interval-compressed set of all live dots currently present
    /// in `self.store`.
    pub fn live_dots(&self) -> DotContext {
        let mut live = DotContext::new();
        self.store.collect_dots(&mut live);
        live
    }

    /// Computes the Enes et al. (2019) §III.B **minimum delta** `Δ(self, peer)`
    /// using both the peer's causal context (`peer_context`) and the peer's
    /// live dot set (`peer_live`).
    ///
    /// Peer `DotContext` alone does not encode liveness: a live dot
    /// `({d}, {d})` and a removed dot `(∅, {d})` have identical `DotContext`
    /// `{d}` yet require different minimum deltas from a removed sender.
    ///
    /// Guarantees:
    /// 1. Join preservation: `peer ⊔ Δ == peer ⊔ self`
    /// 2. Bottom iff subsumed: `Δ == ⊥ ⟺ self ⊑ peer`
    /// 3. Leastness: for every valid candidate `x` with `peer ⊔ x == peer ⊔ self`,
    ///    `Δ ⊑ x`.
    pub fn delta_since_state(
        &self,
        peer_context: &DotContext,
        peer_live: &DotContext,
    ) -> Self {
        let store = self.store.filter_unseen(peer_context);
        let mut context = DotContext::new();
        store.collect_dots(&mut context);

        let self_removed = self.context.difference(&self.live_dots());
        let peer_removed = peer_context.difference(peer_live);
        let needed_removed = self_removed.difference(&peer_removed);
        context.join(&needed_removed);

        Self { store, context }
    }

    /// Computes the Enes et al. (2019) §III.B **minimum delta** against
    /// `peer`'s full lattice state.
    pub fn delta_against(&self, peer: &Self) -> Self {
        self.delta_since_state(&peer.context, &peer.live_dots())
    }
}

impl<S: DotStore> JoinSemilattice for Causal<S> {
    fn join(&mut self, other: Self) {
        self.store.join_with_context(
            &self.context,
            other.store,
            &other.context,
        );
        self.context.join(&other.context);
    }
}

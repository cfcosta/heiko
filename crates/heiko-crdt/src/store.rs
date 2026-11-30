//! Causal dot stores and optimal join-decomposition delta extraction
//! (Almeida–Shoker–Baquero 2018; Enes et al. ICDE 2019).
//!
//! A causal delta-CRDT pairs a [`DotStore`] with a shared [`DotContext`].
//! Deletions drop dots from the store while retaining them inside the
//! interval-compressed `DotContext`, achieving zero steady-state tombstone
//! overhead and provably minimal delta sync (`delta_since`).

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

    /// Collects all live dots present in this store into a `BTreeSet<Dot>`.
    fn collect_live_dots(&self, into: &mut BTreeSet<Dot>);

    /// Joins `other` (with `other_ctx`) into `self` (with `self_ctx`),
    /// preserving dots that are either present in both stores or unseen by the
    /// opposite context.
    fn join_with_context(
        &mut self,
        self_ctx: &DotContext,
        other: Self,
        other_ctx: &DotContext,
    );

    /// Extracts the minimal sub-store containing only entries whose dots are
    /// absent from `remote_ctx` (optimal join-decomposition delta).
    fn delta_since(&self, remote_ctx: &DotContext) -> Self;
}

/// A set of live dots (building block for [`crate::types::AwSet`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DotSet(pub BTreeSet<Dot>);

impl DotSet {
    pub fn insert(&mut self, dot: Dot) -> bool {
        self.0.insert(dot)
    }

    pub fn dots(&self) -> &BTreeSet<Dot> {
        &self.0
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

    fn collect_live_dots(&self, into: &mut BTreeSet<Dot>) {
        into.extend(self.0.iter().copied());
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

    fn delta_since(&self, remote_ctx: &DotContext) -> Self {
        Self(
            self.0
                .iter()
                .copied()
                .filter(|dot| !remote_ctx.contains(*dot))
                .collect(),
        )
    }
}

/// A map from live dots to immutable payloads (building block for causal
/// multi-value / HLC-projected registers).
///
/// Because each `Dot` is minted once by a single replica for one payload, two
/// replicas storing the same `Dot` always hold equal values `V`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DotFun<V>(pub BTreeMap<Dot, V>);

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

    fn collect_live_dots(&self, into: &mut BTreeSet<Dot>) {
        into.extend(self.0.keys().copied());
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

    fn delta_since(&self, remote_ctx: &DotContext) -> Self {
        Self(
            self.0
                .iter()
                .filter(|(dot, _)| !remote_ctx.contains(**dot))
                .map(|(&dot, value)| (dot, value.clone()))
                .collect(),
        )
    }
}

/// Observed-remove map from key `K` to nested [`DotStore`] `V`.
///
/// Invariant: empty entries are pruned automatically so structural equality
/// (`==`) matches semantic equality and canonical hashing is unique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DotMap<K: Ord, V>(pub BTreeMap<K, V>);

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

    fn collect_live_dots(&self, into: &mut BTreeSet<Dot>) {
        for value in self.0.values() {
            value.collect_live_dots(into);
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

    fn delta_since(&self, remote_ctx: &DotContext) -> Self {
        let mut out = BTreeMap::new();
        for (key, value) in &self.0 {
            let sub = value.delta_since(remote_ctx);
            if !sub.is_empty() {
                out.insert(key.clone(), sub);
            }
        }
        Self(out)
    }
}

/// A causal delta-state CRDT: `store` paired with its shared [`DotContext`].
///
/// Both full states and incremental deltas share the exact same type
/// `Causal<S>` and combine via [`JoinSemilattice::join`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Causal<S> {
    pub store: S,
    pub context: DotContext,
}

impl<S: DotStore> Causal<S> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Computes the optimal delta needed by a peer whose causal context is
    /// `remote_ctx` (Enes et al., ICDE 2019):
    ///
    /// - `store`: only live entries whose dots are absent from `remote_ctx`.
    /// - `context`: `self.context` minus dots that are STILL LIVE in
    ///   `self.store` and already in `remote_ctx` (via $O(\log I)$ interval
    ///   splitting, so joining the delta never mistakes a kept live dot for a
    ///   deletion while still propagating every deletion in `self` with zero
    ///   tombstones!).
    ///
    /// Satisfies `B ⊔ Δ(A, C_B) == B ⊔ A` for all causal states `A, B`.
    pub fn delta_since(&self, remote_ctx: &DotContext) -> Self {
        if remote_ctx.is_empty() {
            return self.clone();
        }
        let store = if self.context.is_subset_of(remote_ctx) {
            S::default()
        } else {
            self.store.delta_since(remote_ctx)
        };
        let mut live = BTreeSet::new();
        self.store.collect_live_dots(&mut live);
        let mut context = self.context.clone();
        for dot in live {
            if remote_ctx.contains(dot) {
                context.remove(dot);
            }
        }
        Self { store, context }
    }

    /// Returns whether `self` has any causal information unseen by `remote_ctx`.
    pub fn has_delta_for(&self, remote_ctx: &DotContext) -> bool {
        !self.context.is_subset_of(remote_ctx)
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

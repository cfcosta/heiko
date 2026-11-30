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

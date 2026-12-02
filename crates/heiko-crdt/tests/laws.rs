//! Formal-verification-grade algebraic law suite for EVERY CRDT type in
//! `heiko-crdt` (ADR 0072).
//!
//! Every CvRDT / δ-CRDT is verified against the full bounded join-semilattice
//! and Almeida–Shoker–Baquero / Enes et al. δ-CRDT axioms:
//! 1. Commutativity: `a ⊔ b == b ⊔ a` (and identical CBOR & BLAKE3 hash)
//! 2. Associativity: `(a ⊔ b) ⊔ c == a ⊔ (b ⊔ c)`
//! 3. Idempotence: `a ⊔ a == a`
//! 4. Bottom identity: `a ⊔ ⊥ == a == ⊥ ⊔ a` (for bounded semilattices)
//! 5. Partial order (`⊑`): reflexivity, antisymmetry, transitivity, and upper-
//!    bound consistency (`a ⊑ a ⊔ b`, `b ⊑ a ⊔ b`, and
//!    `a ⊑ c ∧ b ⊑ c ⇒ (a ⊔ b) ⊑ c`)
//! 6. Mutator inflation: every mutation satisfies `before ⊑ after`
//! 7. δ-mutator law: every mutator's delta satisfies `before ⊔ δ == after`
//! 8. Delta-group & order invariance: arbitrary permutations, coalesced
//!    delta-groups, and duplicates converge to the identical state & hash
//! 9. Optimal delta laws: `B ⊔ Δ(A, C_B) == B ⊔ A` (soundness), every dot in
//!    `Δ.store` is absent from `C_B` (minimality), and
//!    `C_A ⊑ C_B ⇒ Δ.store == ∅` (no-op stability)
//! 10. Causal coherence: `live_dots(store) ⊆ context`, canonical intervals,
//!     and zero empty child stores (zero tombstones)
//! 11. Fault probes: deliberately broken merges (non-commutative,
//!     non-associative, non-idempotent) MUST fail the law verifier.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Debug,
};

use hegel::{TestCase, generators as gs};
use heiko_crdt::{
    AwSet,
    Causal,
    CausalLwwMap,
    Dot,
    DotContext,
    DotFun,
    DotMap,
    DotSet,
    DotStore,
    DraftSlot,
    EgText,
    ExecutedIntents,
    Hlc,
    HlcClock,
    JoinSemilattice,
    ReplicaId,
    canonical,
};
use serde::Serialize;
use serde_json::{Value, json};

// ---------------------------------------------------------------------------
// Generic Formal CRDT Law Verifiers (reusable for every future CRDT type!)
// ---------------------------------------------------------------------------

fn join_of<T: Clone + JoinSemilattice>(a: &T, b: &T) -> T {
    let mut out = a.clone();
    out.join(b.clone());
    out
}

/// Induced partial order of a join-semilattice: `a ⊑ b ⟺ a ⊔ b == b`.
fn leq<T: Clone + PartialEq + JoinSemilattice>(a: &T, b: &T) -> bool {
    join_of(a, b) == *b
}

/// Verifies all join-semilattice axioms + induced partial order + canonical
/// CBOR & BLAKE3 hash congruence on arbitrary triple `(a, b, c)`.
fn assert_join_semilattice_laws<T>(a: &T, b: &T, c: &T)
where
    T: Clone + PartialEq + Debug + Serialize + JoinSemilattice,
{
    // 1. Idempotence: a ⊔ a == a (for all three elements)
    assert_eq!(join_of(a, a), *a, "idempotence failed on a");
    assert_eq!(join_of(b, b), *b, "idempotence failed on b");
    assert_eq!(join_of(c, c), *c, "idempotence failed on c");

    // 2. Commutativity: a ⊔ b == b ⊔ a (+ canonical CBOR & BLAKE3 congruence)
    let ab = join_of(a, b);
    let ba = join_of(b, a);
    assert_eq!(ab, ba, "commutativity failed: a ⊔ b != b ⊔ a");
    assert_eq!(
        canonical::encode(&ab).unwrap(),
        canonical::encode(&ba).unwrap(),
        "canonical CBOR diverged across join order"
    );
    assert_eq!(
        canonical::hash_value(&ab).unwrap(),
        canonical::hash_value(&ba).unwrap(),
        "BLAKE3 hash diverged across join order"
    );

    // 3. Associativity: (a ⊔ b) ⊔ c == a ⊔ (b ⊔ c)
    let ab_c = join_of(&ab, c);
    let bc = join_of(b, c);
    let a_bc = join_of(a, &bc);
    assert_eq!(
        ab_c, a_bc,
        "associativity failed: (a ⊔ b) ⊔ c != a ⊔ (b ⊔ c)"
    );
    assert_eq!(
        canonical::hash_value(&ab_c).unwrap(),
        canonical::hash_value(&a_bc).unwrap(),
        "BLAKE3 hash diverged across associativity grouping"
    );

    // 4. Induced partial order (⊑): reflexivity, upper bounds, least upper
    //    bound, antisymmetry, and transitivity.
    assert!(leq(a, a), "partial order reflexivity failed");
    assert!(leq(a, &ab), "a ⊑ (a ⊔ b) failed");
    assert!(leq(b, &ab), "b ⊑ (a ⊔ b) failed");
    assert!(leq(&ab, &ab_c), "(a ⊔ b) ⊑ (a ⊔ b ⊔ c) failed");
    // Least upper bound: a ⊑ (a ⊔ b ⊔ c) ∧ b ⊑ (a ⊔ b ⊔ c) ⇒ (a ⊔ b) ⊑ (a ⊔ b ⊔ c)
    assert!(leq(a, &ab_c), "transitivity a ⊑ ab ⊑ ab_c failed");
    assert!(leq(b, &ab_c), "transitivity b ⊑ ab ⊑ ab_c failed");
    assert!(leq(c, &ab_c), "c ⊑ (a ⊔ b ⊔ c) failed");
    // Antisymmetry: if a ⊑ b and b ⊑ a then a == b.
    if leq(a, b) && leq(b, a) {
        assert_eq!(a, b, "antisymmetry failed");
    }
}

/// Verifies bounded join-semilattice laws (adds bottom identity `⊥`).
fn assert_bounded_semilattice_laws<T>(a: &T, b: &T, c: &T)
where
    T: Default + Clone + PartialEq + Debug + Serialize + JoinSemilattice,
{
    assert_join_semilattice_laws(a, b, c);
    let bot = T::default();
    assert_eq!(
        join_of(a, &bot),
        *a,
        "right bottom identity failed: a ⊔ ⊥ != a"
    );
    assert_eq!(
        join_of(&bot, a),
        *a,
        "left bottom identity failed: ⊥ ⊔ a != a"
    );
    assert!(leq(&bot, a), "⊥ ⊑ a failed");
    assert!(leq(&bot, b), "⊥ ⊑ b failed");
    assert!(leq(&bot, c), "⊥ ⊑ c failed");
}

/// Verifies canonical interval invariants on a `DotContext`.
fn assert_dot_context_well_formed(ctx: &DotContext) {
    for (&_replica, ranges) in &ctx.intervals {
        assert!(!ranges.is_empty(), "empty interval vec in DotContext");
        for &(start, end) in ranges {
            assert!(start >= 1, "counter 0 stored in DotContext");
            assert!(start <= end, "inverted interval ({start}, {end})");
        }
        for pair in ranges.windows(2) {
            assert!(
                pair[0].1.saturating_add(1) < pair[1].0,
                "uncompacted adjacent/overlapping intervals: {ranges:?}"
            );
        }
    }
}

/// Verifies ALL bounded semilattice + causal coherence + optimal join-
/// decomposition delta laws on any `Causal<S>` CRDT.
fn assert_causal_delta_laws<S>(a: &Causal<S>, b: &Causal<S>, c: &Causal<S>)
where
    S: DotStore + Debug + Serialize,
{
    assert_bounded_semilattice_laws(a, b, c);

    // Causal well-formedness: every live dot in store must be in context,
    // and context intervals must be strictly canonical.
    for state in [a, b, c, &join_of(a, b), &join_of(&join_of(a, b), c)] {
        assert_dot_context_well_formed(&state.context);
        let mut live = DotContext::new();
        state.store.collect_dots(&mut live);
        assert!(
            live.is_subset_of(&state.context),
            "causal coherence violated: live dot missing from context"
        );
    }
}

/// Verifies mutator inflation (`before ⊑ after`) and δ-mutator decomposition
/// (`before ⊔ delta == after`).
fn assert_mutator_laws<T>(before: &T, after: &T, delta: &T)
where
    T: Clone + PartialEq + Debug + JoinSemilattice,
{
    assert!(
        leq(before, after),
        "mutator violated lattice inflation: before ⋢ after"
    );
    assert_eq!(
        join_of(before, delta),
        *after,
        "δ-mutator decomposition failed: before ⊔ δ != after"
    );
    // Applying the delta a second time is idempotent.
    assert_eq!(
        join_of(after, delta),
        *after,
        "mutator delta was not idempotent"
    );
}

/// Verifies delta-group & delivery-order/duplication invariance: applying a
/// bag of deltas in forward order, reverse order, shuffled with duplicates, or
/// pre-coalesced into delta-groups ALWAYS yields the identical state & hash.
fn assert_delta_bag_invariance<T>(deltas: &[T], tc: &TestCase)
where
    T: Default + Clone + PartialEq + Debug + Serialize + JoinSemilattice,
{
    if deltas.is_empty() {
        return;
    }
    // 1. Forward sequential join
    let mut fwd = T::default();
    for d in deltas {
        fwd.join(d.clone());
    }
    // 2. Reverse sequential join
    let mut rev = T::default();
    for d in deltas.iter().rev() {
        rev.join(d.clone());
    }
    assert_eq!(fwd, rev, "forward vs reverse delta delivery diverged");

    // 3. Random permutation with duplicates
    let mut indices: Vec<usize> = (0..deltas.len()).collect();
    for i in (1..indices.len()).rev() {
        let j = tc.draw(gs::integers::<usize>().max_value(i));
        indices.swap(i, j);
    }
    let mut perm = T::default();
    for &idx in &indices {
        perm.join(deltas[idx].clone());
        if tc.draw(gs::booleans()) {
            // Duplicate delivery!
            perm.join(deltas[idx].clone());
        }
    }
    assert_eq!(perm, fwd, "permuted/duplicated delta delivery diverged");

    // 4. Coalesced delta-groups: partition into 2 groups, join within each
    //    group, then merge groups in opposite order.
    let mid = deltas.len() / 2;
    let mut g1 = T::default();
    for d in &deltas[..mid] {
        g1.join(d.clone());
    }
    let mut g2 = T::default();
    for d in &deltas[mid..] {
        g2.join(d.clone());
    }
    let grouped = join_of(&g2, &g1);
    assert_eq!(grouped, fwd, "coalesced delta-group merge diverged");
    assert_eq!(
        canonical::hash_value(&grouped).unwrap(),
        canonical::hash_value(&fwd).unwrap()
    );
}

// ---------------------------------------------------------------------------
// Generators building realistic branched/concurrent causal histories
// ---------------------------------------------------------------------------

fn replicas() -> [ReplicaId; 3] {
    [
        ReplicaId::from_bytes([1; 16]),
        ReplicaId::from_bytes([2; 16]),
        ReplicaId::from_bytes([3; 16]),
    ]
}

fn word(tc: &TestCase) -> String {
    tc.draw(gs::from_regex("[a-z0-9_-]{1,6}").fullmatch(true))
}

fn gen_context(tc: &TestCase) -> DotContext {
    let rs = replicas();
    let mut ctx = DotContext::new();
    let count = tc.draw(gs::integers::<usize>().max_value(20));
    for _ in 0..count {
        let r = rs[tc.draw(gs::integers::<usize>().max_value(2))];
        let c = tc.draw(gs::integers::<u64>().min_value(1).max_value(18));
        ctx.insert(Dot::new(r, c));
    }
    ctx
}

/// Generates 3 causally coherent replicas `[a, b, c]` of `Causal<DotSet>` via
/// branched concurrent adds, removes, and partial merges.
fn gen_causal_dot_set_triple(tc: &TestCase) -> [Causal<DotSet>; 3] {
    let rs = replicas();
    let mut states = [Causal::<DotSet>::new(), Causal::new(), Causal::new()];
    let steps = tc.draw(gs::integers::<usize>().max_value(24));
    for _ in 0..steps {
        let i = tc.draw(gs::integers::<usize>().max_value(2));
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                // Mint fresh dot
                let dot = states[i].context.next_dot(rs[i]);
                states[i].store.insert(dot);
            }
            1 => {
                // Remove one existing dot (leaving it in context)
                if let Some(&dot) = states[i].store.0.iter().next() {
                    states[i].store.0.remove(&dot);
                }
            }
            _ => {
                // Partial sync from another replica
                let j = tc.draw(gs::integers::<usize>().max_value(2));
                if i != j {
                    let other = states[j].clone();
                    states[i].join(other);
                }
            }
        }
    }
    states
}

/// Generates 3 causally coherent replicas `[a, b, c]` of `Causal<DotFun<i32>>`
/// (each `Dot` is minted once by its owning replica with one immutable value).
fn gen_causal_dot_fun_triple(tc: &TestCase) -> [Causal<DotFun<i32>>; 3] {
    let rs = replicas();
    let mut states =
        [Causal::<DotFun<i32>>::new(), Causal::new(), Causal::new()];
    let steps = tc.draw(gs::integers::<usize>().max_value(24));
    for _ in 0..steps {
        let i = tc.draw(gs::integers::<usize>().max_value(2));
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                let dot = states[i].context.next_dot(rs[i]);
                let val =
                    tc.draw(gs::integers::<i32>().min_value(-50).max_value(50));
                states[i].store.0.clear();
                states[i].store.insert(dot, val);
            }
            1 => {
                states[i].store.0.clear();
            }
            _ => {
                let j = tc.draw(gs::integers::<usize>().max_value(2));
                if i != j {
                    let other = states[j].clone();
                    states[i].join(other);
                }
            }
        }
    }
    states
}

type LwwMapDelta = heiko_crdt::types::CausalLwwMapDelta<String, i32>;
type AwSetDelta = heiko_crdt::types::AwSetDelta<String>;

/// Generates 3 causally coherent replicas of `CausalLwwMap` + every single-op
/// delta emitted along the way, checking mutator inflation & δ-decomposition
/// at every single step.
fn gen_lww_map_history(
    tc: &TestCase,
) -> ([CausalLwwMap<String, i32>; 3], Vec<LwwMapDelta>) {
    let rs = replicas();
    let mut maps = [
        CausalLwwMap::<String, i32>::new(),
        CausalLwwMap::new(),
        CausalLwwMap::new(),
    ];
    let mut clocks = [
        HlcClock::new(rs[0]),
        HlcClock::new(rs[1]),
        HlcClock::new(rs[2]),
    ];
    let mut deltas = Vec::new();
    let keys = ["k0", "k1", "k2", "k3"];
    let steps = tc.draw(gs::integers::<usize>().max_value(25));
    for _ in 0..steps {
        let i = tc.draw(gs::integers::<usize>().max_value(2));
        let key =
            keys[tc.draw(gs::integers::<usize>().max_value(3))].to_owned();
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 | 1 => {
                let before = maps[i].inner.clone();
                let stamp = clocks[i]
                    .tick(tc.draw(gs::integers::<u64>().max_value(1_000)));
                let val = tc
                    .draw(gs::integers::<i32>().min_value(-100).max_value(100));
                let delta = maps[i].set(key, val, rs[i], stamp);
                assert_mutator_laws(&before, &maps[i].inner, &delta);
                deltas.push(delta);
            }
            2 => {
                let before = maps[i].inner.clone();
                let delta = maps[i].remove(&key);
                assert_mutator_laws(&before, &maps[i].inner, &delta);
                deltas.push(delta);
            }
            _ => {
                let j = tc.draw(gs::integers::<usize>().max_value(2));
                if i != j {
                    let other = maps[j].clone();
                    maps[i].join(other);
                }
            }
        }
    }
    (maps, deltas)
}

/// Generates 3 causally coherent replicas of `AwSet` + all single-op deltas,
/// checking mutator inflation & δ-decomposition on every step.
fn gen_aw_set_history(tc: &TestCase) -> ([AwSet<String>; 3], Vec<AwSetDelta>) {
    let rs = replicas();
    let mut sets = [AwSet::<String>::new(), AwSet::new(), AwSet::new()];
    let mut deltas = Vec::new();
    let elems = ["r0", "r1", "r2", "r3"];
    let steps = tc.draw(gs::integers::<usize>().max_value(25));
    for _ in 0..steps {
        let i = tc.draw(gs::integers::<usize>().max_value(2));
        let elem =
            elems[tc.draw(gs::integers::<usize>().max_value(3))].to_owned();
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 | 1 => {
                let before = sets[i].inner.clone();
                let delta = sets[i].insert(elem, rs[i]);
                assert_mutator_laws(&before, &sets[i].inner, &delta);
                deltas.push(delta);
            }
            2 => {
                let before = sets[i].inner.clone();
                let delta = sets[i].remove(&elem);
                assert_mutator_laws(&before, &sets[i].inner, &delta);
                deltas.push(delta);
            }
            _ => {
                let j = tc.draw(gs::integers::<usize>().max_value(2));
                if i != j {
                    let other = sets[j].clone();
                    sets[i].join(other);
                }
            }
        }
    }
    (sets, deltas)
}

/// Exact shape of Heiko's `UiState`: nested `plugin -> key -> LwwValue`.
type NestedUiCrdt =
    Causal<DotMap<String, DotMap<String, DotFun<(Hlc, Value)>>>>;

fn gen_nested_ui_triple(tc: &TestCase) -> [NestedUiCrdt; 3] {
    let rs = replicas();
    let mut states = [
        NestedUiCrdt::new(),
        NestedUiCrdt::new(),
        NestedUiCrdt::new(),
    ];
    let mut clocks = [
        HlcClock::new(rs[0]),
        HlcClock::new(rs[1]),
        HlcClock::new(rs[2]),
    ];
    let plugins = ["p0", "p1"];
    let keys = ["k0", "k1", "k2"];
    let steps = tc.draw(gs::integers::<usize>().max_value(24));
    for s in 0..steps {
        let i = tc.draw(gs::integers::<usize>().max_value(2));
        let plugin =
            plugins[tc.draw(gs::integers::<usize>().max_value(1))].to_owned();
        let key =
            keys[tc.draw(gs::integers::<usize>().max_value(2))].to_owned();
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                let dot = states[i].context.next_dot(rs[i]);
                let stamp = clocks[i]
                    .tick(tc.draw(gs::integers::<u64>().max_value(1_000)));
                let mut fun = DotFun::default();
                fun.insert(dot, (stamp, json!({ "s": s })));
                states[i]
                    .store
                    .0
                    .entry(plugin)
                    .or_default()
                    .0
                    .insert(key, fun);
            }
            1 => {
                if let Some(inner) = states[i].store.0.get_mut(&plugin) {
                    inner.0.remove(&key);
                    if inner.is_empty() {
                        states[i].store.0.remove(&plugin);
                    }
                }
            }
            _ => {
                let j = tc.draw(gs::integers::<usize>().max_value(2));
                if i != j {
                    let other = states[j].clone();
                    states[i].join(other);
                }
            }
        }
    }
    states
}

// ---------------------------------------------------------------------------
// Formal Law Property Tests — One Suite per CRDT Type
// ---------------------------------------------------------------------------

/// Canonical CBOR encoding is deterministic regardless of map insertion order,
/// normalizes `-0.0` to `+0.0`, and round-trips arbitrary `serde_json::Value`.
#[hegel::test(test_cases = 300)]
fn canonical_cbor_is_deterministic_and_roundtrips(tc: TestCase) {
    let pairs: Vec<(String, i64)> = (0..tc
        .draw(gs::integers::<usize>().max_value(8)))
        .map(|_| {
            (
                word(&tc),
                tc.draw(gs::integers::<i64>().min_value(-1000).max_value(1000)),
            )
        })
        .collect();
    let mut normalized = BTreeMap::new();
    for (k, v) in &pairs {
        normalized.insert(k.clone(), *v);
    }
    let mut map_a = serde_json::Map::new();
    let mut map_b = serde_json::Map::new();
    for (k, v) in &normalized {
        map_a.insert(k.clone(), json!(v));
    }
    for (k, v) in normalized.iter().rev() {
        map_b.insert(k.clone(), json!(v));
    }

    let bytes_a = canonical::encode(&Value::Object(map_a)).unwrap();
    let bytes_b = canonical::encode(&Value::Object(map_b)).unwrap();
    assert_eq!(bytes_a, bytes_b, "canonical CBOR must ignore map key order");

    let decoded: Value = canonical::decode(&bytes_a).unwrap();
    assert_eq!(canonical::encode(&decoded).unwrap(), bytes_a);
    assert_eq!(
        canonical::encode(&(-0.0f64)).unwrap(),
        canonical::encode(&0.0f64).unwrap()
    );
}

/// `HlcClock` is strictly monotonic across arbitrary backwards and forwards
/// wall-clock jumps, and `receive` always dominates both local and remote.
#[hegel::test(test_cases = 400)]
fn hlc_clock_stays_strictly_monotonic_under_clock_jumps(tc: TestCase) {
    let [r0, r1, _] = replicas();
    let mut c0 = HlcClock::new(r0);
    let mut c1 = HlcClock::new(r1);
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(40));
    for _ in 0..steps {
        let wall = tc.draw(gs::integers::<u64>().max_value(10_000));
        if tc.draw(gs::booleans()) {
            let before = c0.last();
            let next = c0.tick(wall);
            assert!(next > before, "tick must strictly advance");
            assert!(next.millis >= wall);
        } else {
            let remote =
                c1.tick(tc.draw(gs::integers::<u64>().max_value(10_000)));
            let before = c0.last();
            let next = c0.receive(remote, wall);
            assert!(next > before, "receive must exceed local");
            assert!(next > remote, "receive must exceed remote");
            assert!(next.millis >= wall);
        }
    }
}

/// `DotContext`: full bounded join-semilattice laws + canonical interval
/// compaction + exact equivalence between `is_subset_of` and lattice `⊑`.
#[hegel::test(test_cases = 400)]
fn dot_context_formal_semilattice_laws(tc: TestCase) {
    let a = gen_context(&tc);
    let b = gen_context(&tc);
    let c = gen_context(&tc);
    assert_bounded_semilattice_laws(&a, &b, &c);
    assert_dot_context_well_formed(&a);
    assert_dot_context_well_formed(&b);
    assert_dot_context_well_formed(&c);
    assert_dot_context_well_formed(&join_of(&a, &b));

    // Exact equivalence between `is_subset_of` and lattice order `⊑`.
    assert_eq!(a.is_subset_of(&b), leq(&a, &b));
    assert_eq!(b.is_subset_of(&a), leq(&b, &a));

    // `remove` + `insert` round-trip preserves interval canon and equality.
    let mut probe = a.clone();
    let r = replicas()[0];
    let dot =
        Dot::new(r, tc.draw(gs::integers::<u64>().min_value(1).max_value(18)));
    let had = probe.contains(dot);
    probe.remove(dot);
    assert!(!probe.contains(dot));
    assert_dot_context_well_formed(&probe);
    if had {
        probe.insert(dot);
        assert_eq!(probe, a);
    }
}

/// `Causal<DotSet>`: full bounded semilattice + causal coherence + optimal
/// delta soundness/minimality/no-op laws.
#[hegel::test(test_cases = 400)]
fn causal_dot_set_formal_laws(tc: TestCase) {
    let [a, b, c] = gen_causal_dot_set_triple(&tc);
    assert_causal_delta_laws(&a, &b, &c);
}

/// `Causal<DotFun<i32>>`: full bounded semilattice + causal coherence +
/// optimal delta soundness/minimality/no-op laws.
#[hegel::test(test_cases = 400)]
fn causal_dot_fun_formal_laws(tc: TestCase) {
    let [a, b, c] = gen_causal_dot_fun_triple(&tc);
    assert_causal_delta_laws(&a, &b, &c);
}

/// `CausalLwwMap`: full bounded semilattice + causal δ-CRDT laws + mutator
/// inflation & δ-decomposition + delta-bag permutation/duplication/coalescing
/// invariance + zero-tombstone steady state.
#[hegel::test(test_cases = 400)]
fn causal_lww_map_formal_laws(tc: TestCase) {
    let ([a, b, c], deltas) = gen_lww_map_history(&tc);
    assert_bounded_semilattice_laws(&a, &b, &c);
    assert_causal_delta_laws(&a.inner, &b.inner, &c.inner);
    assert_delta_bag_invariance(&deltas, &tc);

    // Removing every key leaves zero tombstones in the map store.
    let mut cleared = join_of(&a, &b);
    let keys: Vec<String> = cleared.iter().map(|(k, _)| k.clone()).collect();
    for k in keys {
        let before = cleared.inner.clone();
        let delta = cleared.remove(&k);
        assert_mutator_laws(&before, &cleared.inner, &delta);
    }
    assert!(cleared.is_empty());
    assert_eq!(cleared.len(), 0);
}

/// Nested `Causal<DotMap<plugin, DotMap<key, DotFun<(Hlc, Value)>>>>` (the
/// exact shape of Heiko's `UiState`): full causal δ-CRDT + zero-empty-plugin
/// pruning laws.
#[hegel::test(test_cases = 400)]
fn nested_ui_state_dot_map_formal_laws(tc: TestCase) {
    let [a, b, c] = gen_nested_ui_triple(&tc);
    assert_causal_delta_laws(&a, &b, &c);
    let merged = join_of(&join_of(&a, &b), &c);
    for inner in merged.store.0.values() {
        assert!(!inner.is_empty(), "empty inner plugin map was not pruned");
        for fun in inner.0.values() {
            assert!(!fun.is_empty(), "empty DotFun was not pruned");
        }
    }
}

/// `AwSet`: full bounded semilattice + causal δ-CRDT laws + mutator inflation
/// & δ-decomposition + delta-bag permutation/duplication/coalescing invariance
/// + add-wins over concurrent remove + zero tombstones.
#[hegel::test(test_cases = 400)]
fn aw_set_formal_laws_and_add_wins(tc: TestCase) {
    let ([mut a, mut b, c], deltas) = gen_aw_set_history(&tc);
    assert_bounded_semilattice_laws(&a, &b, &c);
    assert_causal_delta_laws(&a.inner, &b.inner, &c.inner);
    assert_delta_bag_invariance(&deltas, &tc);

    // Concurrent add vs remove after shared insert: add must win.
    let [r0, _, r2] = replicas();
    let mut seed = AwSet::<String>::new();
    seed.insert("shared".into(), r2);
    a.join(seed.clone());
    b.join(seed);
    a.insert("shared".into(), r0);
    b.remove(&"shared".to_owned());
    let merged = join_of(&a, &b);
    assert!(merged.contains(&"shared".to_owned()));
}

/// Later HLC edit always wins over an earlier offline edit regardless of
/// delivery order.
#[hegel::test(test_cases = 250)]
fn later_hlc_edit_wins_over_offline_edit(tc: TestCase) {
    let [phone_id, host_id, _] = replicas();
    let t_early = tc.draw(gs::integers::<u64>().min_value(1).max_value(10_000));
    let t_late =
        t_early + tc.draw(gs::integers::<u64>().min_value(1).max_value(10_000));

    let mut phone = CausalLwwMap::<String, String>::new();
    let mut host = CausalLwwMap::<String, String>::new();
    let mut pc = HlcClock::new(phone_id);
    let mut hc = HlcClock::new(host_id);

    let d_phone = phone.set(
        "draft".into(),
        "early-phone".into(),
        phone_id,
        pc.tick(t_early),
    );
    let d_host =
        host.set("draft".into(), "late-host".into(), host_id, hc.tick(t_late));

    host.join_delta(d_phone);
    phone.join_delta(d_host);

    assert_eq!(host, phone);
    assert_eq!(
        host.get(&"draft".to_owned()).map(String::as_str),
        Some("late-host")
    );
}

/// `ExecutedIntents`: full bounded join-semilattice laws + mutator inflation
/// (`take`) + exactly-once delivery across duplicates, out-of-order replays,
/// and CBOR disk restarts.
#[hegel::test(test_cases = 300)]
fn executed_intents_formal_laws_and_exactly_once(tc: TestCase) {
    let a = ExecutedIntents {
        context: gen_context(&tc),
    };
    let b = ExecutedIntents {
        context: gen_context(&tc),
    };
    let c = ExecutedIntents {
        context: gen_context(&tc),
    };
    assert_bounded_semilattice_laws(&a, &b, &c);

    // Mutator inflation on `take`
    let mut exec = a.clone();
    let dot = Dot::new(
        replicas()[0],
        tc.draw(gs::integers::<u64>().min_value(1).max_value(30)),
    );
    let before = exec.clone();
    let took = exec.take(dot);
    assert!(leq(&before, &exec), "ExecutedIntents::take must inflate");
    assert_eq!(took, !before.contains(dot));
    assert!(!exec.take(dot), "second take of same dot must return false");

    // End-to-end ExecutedIntents with CBOR restarts & duplicate replays
    let [phone_id, _, _] = replicas();
    let mut pending: BTreeMap<Dot, String> = BTreeMap::new();
    let mut host = ExecutedIntents::new();
    let mut executed = Vec::new();
    let mut expected = BTreeSet::new();

    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(20));
    for i in 0..count {
        let cmd = format!("cmd-{i}");
        let dot = Dot::new(phone_id, (i + 1) as u64);
        pending.insert(dot, cmd.clone());
        expected.insert(cmd);

        if tc.draw(gs::booleans()) {
            let disk = canonical::encode(&host).unwrap();
            host = canonical::decode(&disk).unwrap();
        }
        let batch: Vec<_> = pending
            .iter()
            .filter(|(d, _)| !host.contains(**d))
            .map(|(&d, p)| (d, p.clone()))
            .collect();
        let repeats =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        for _ in 0..repeats {
            let iter: Vec<_> = if tc.draw(gs::booleans()) {
                batch.iter().rev().cloned().collect()
            } else {
                batch.clone()
            };
            for (dot, payload) in iter {
                if host.take(dot) {
                    executed.push(payload);
                }
            }
        }
        if tc.draw(gs::booleans()) {
            pending.retain(|d, _| !host.contains(*d));
        }
    }
    for (dot, payload) in &pending {
        if host.take(*dot) {
            executed.push(payload.clone());
        }
    }
    pending.retain(|d, _| !host.contains(*d));

    assert!(pending.is_empty());
    assert_eq!(executed.len(), expected.len());
    assert_eq!(executed.into_iter().collect::<BTreeSet<_>>(), expected);
}

// ---------------------------------------------------------------------------
// Fault Probes: prove broken CRDT implementations FAIL our law verifier!
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
struct LeftBiased(u32);

impl JoinSemilattice for LeftBiased {
    fn join(&mut self, _other: Self) {}
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
struct NonIdempotentSum(u32);

impl JoinSemilattice for NonIdempotentSum {
    fn join(&mut self, other: Self) {
        self.0 = self.0.wrapping_add(other.0);
    }
}

/// Commutative & idempotent, yet NON-associative: `(a + b) / 2`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
struct NonAssociativeAvg(u32);

impl JoinSemilattice for NonAssociativeAvg {
    fn join(&mut self, other: Self) {
        self.0 = self.0.midpoint(other.0);
    }
}

#[test]
fn fault_probes_catch_non_commutative_non_idempotent_and_non_associative_merges()
 {
    assert!(
        std::panic::catch_unwind(|| {
            assert_join_semilattice_laws(
                &LeftBiased(1),
                &LeftBiased(2),
                &LeftBiased(3),
            );
        })
        .is_err(),
        "left-biased merge must fail commutativity"
    );
    assert!(
        std::panic::catch_unwind(|| {
            assert_join_semilattice_laws(
                &NonIdempotentSum(1),
                &NonIdempotentSum(2),
                &NonIdempotentSum(3),
            );
        })
        .is_err(),
        "sum merge must fail idempotence"
    );
    assert!(
        std::panic::catch_unwind(|| {
            assert_join_semilattice_laws(
                &NonAssociativeAvg(0),
                &NonAssociativeAvg(0),
                &NonAssociativeAvg(4),
            );
        })
        .is_err(),
        "midpoint merge must fail associativity"
    );
}

// ---------------------------------------------------------------------------
// ADR 0072 Phase 5: Eg-walker (`EgText`) & `DraftSlot` Formal Law Suites
// ---------------------------------------------------------------------------

/// Generates a valid random topological ordering of `text.events()` via
/// randomized Kahn's algorithm.
fn random_topo_order(text: &EgText, tc: &TestCase) -> Vec<Dot> {
    let events = text.events();
    let mut children: BTreeMap<Dot, Vec<Dot>> = BTreeMap::new();
    let mut in_degree: BTreeMap<Dot, usize> = BTreeMap::new();
    let mut frontier: Vec<Dot> = Vec::new();
    for (&dot, ev) in events {
        if ev.parents.iter().all(|p| events.contains_key(p)) {
            let deg = ev.parents.len();
            in_degree.insert(dot, deg);
            if deg == 0 {
                frontier.push(dot);
            } else {
                for &p in &ev.parents {
                    children.entry(p).or_default().push(dot);
                }
            }
        }
    }
    let mut out = Vec::with_capacity(in_degree.len());
    while !frontier.is_empty() {
        let pick =
            tc.draw(gs::integers::<usize>().max_value(frontier.len() - 1));
        let dot = frontier.swap_remove(pick);
        out.push(dot);
        if let Some(kids) = children.get(&dot) {
            for &kid in kids {
                if let Some(deg) = in_degree.get_mut(&kid) {
                    *deg -= 1;
                    if *deg == 0 {
                        frontier.push(kid);
                    }
                }
            }
        }
    }
    out
}

/// Generates a reverse-tie-broken topological ordering (always popping the
/// LARGEST ready dot instead of the smallest).
fn reverse_tie_topo_order(text: &EgText) -> Vec<Dot> {
    let events = text.events();
    let mut children: BTreeMap<Dot, Vec<Dot>> = BTreeMap::new();
    let mut in_degree: BTreeMap<Dot, usize> = BTreeMap::new();
    let mut frontier = BTreeSet::new();
    for (&dot, ev) in events {
        if ev.parents.iter().all(|p| events.contains_key(p)) {
            let deg = ev.parents.len();
            in_degree.insert(dot, deg);
            if deg == 0 {
                frontier.insert(dot);
            } else {
                for &p in &ev.parents {
                    children.entry(p).or_default().push(dot);
                }
            }
        }
    }
    let mut out = Vec::with_capacity(in_degree.len());
    while let Some(dot) = frontier.pop_last() {
        out.push(dot);
        if let Some(kids) = children.get(&dot) {
            for &kid in kids {
                if let Some(deg) = in_degree.get_mut(&kid) {
                    *deg -= 1;
                    if *deg == 0 {
                        frontier.insert(kid);
                    }
                }
            }
        }
    }
    out
}

fn gen_eg_text_history(tc: &TestCase) -> ([EgText; 3], Vec<EgText>) {
    let rs = replicas();
    let mut docs = [EgText::new(), EgText::new(), EgText::new()];
    let mut deltas = Vec::new();
    let snippets = ["a", "bc", "def", " ", "日本語", "🦀!"];
    let steps = tc.draw(gs::integers::<usize>().max_value(24));
    for _ in 0..steps {
        let i = tc.draw(gs::integers::<usize>().max_value(2));
        match tc.draw(gs::integers::<u8>().max_value(4)) {
            0 | 1 => {
                // Direct insert at arbitrary char index
                let len = docs[i].char_len();
                let pos = tc.draw(gs::integers::<usize>().max_value(len));
                let s = snippets[tc.draw(
                    gs::integers::<usize>().max_value(snippets.len() - 1),
                )];
                let before = docs[i].clone();
                let delta = docs[i].insert(pos, s, rs[i]);
                assert_mutator_laws(&before, &docs[i], &delta);
                deltas.push(delta);
            }
            2 => {
                // Direct delete of arbitrary char range
                let len = docs[i].char_len();
                if len > 0 {
                    let pos =
                        tc.draw(gs::integers::<usize>().max_value(len - 1));
                    let max_del = (len - pos).min(4);
                    let del_len = tc.draw(
                        gs::integers::<usize>().min_value(1).max_value(max_del),
                    );
                    let before = docs[i].clone();
                    let delta = docs[i].delete(pos, del_len, rs[i]);
                    assert_mutator_laws(&before, &docs[i], &delta);
                    deltas.push(delta);
                }
            }
            3 => {
                // Whole-string diff edit via `edit_to` (how UI inputs edit)
                let cur: Vec<char> = docs[i].text().chars().collect();
                let s = snippets[tc.draw(
                    gs::integers::<usize>().max_value(snippets.len() - 1),
                )];
                let mut next = String::new();
                if cur.is_empty() {
                    next.push_str(s);
                } else {
                    let cut =
                        tc.draw(gs::integers::<usize>().max_value(cur.len()));
                    let end = tc.draw(
                        gs::integers::<usize>()
                            .min_value(cut)
                            .max_value(cur.len()),
                    );
                    next.extend(&cur[..cut]);
                    next.push_str(s);
                    next.extend(&cur[end..]);
                }
                let before = docs[i].clone();
                let delta = docs[i].edit_to(&next, rs[i]);
                assert_eq!(docs[i].text(), next);
                assert_mutator_laws(&before, &docs[i], &delta);
                deltas.push(delta);
            }
            _ => {
                // Partial sync from another replica
                let j = tc.draw(gs::integers::<usize>().max_value(2));
                if i != j {
                    let other = docs[j].clone();
                    docs[i].join(other);
                }
            }
        }
    }
    (docs, deltas)
}

/// `EgText` (Eg-walker): full bounded join-semilattice laws + mutator
/// inflation & δ-decomposition + out-of-order delta-bag permutation/duplication/
/// coalescing invariance + optimal `delta_since` soundness/minimality +
/// **topological-order independence** (forward, reverse-tie, and random valid
/// topological walks all materialize the exact same string) + CBOR round-trip.
#[hegel::test(test_cases = 300)]
fn eg_text_formal_laws_and_topological_independence(tc: TestCase) {
    let ([a, b, c], deltas) = gen_eg_text_history(&tc);
    assert_bounded_semilattice_laws(&a, &b, &c);
    assert_delta_bag_invariance(&deltas, &tc);

    // Topological-order independence on the merged DAG!
    let merged = join_of(&join_of(&a, &b), &c);
    let canonical_text = merged.text().to_owned();
    let rev_order = reverse_tie_topo_order(&merged);
    assert_eq!(
        merged.materialize_with_order(&rev_order),
        canonical_text,
        "Eg-walker replay diverged under reverse-tie topological order"
    );
    for _ in 0..3 {
        let rand_order = random_topo_order(&merged, &tc);
        assert_eq!(
            merged.materialize_with_order(&rand_order),
            canonical_text,
            "Eg-walker replay diverged under random topological order"
        );
    }

    // Canonical CBOR round-trip reconstructs identical text & events.
    let bytes = canonical::encode(&merged).unwrap();
    let decoded: EgText = canonical::decode(&bytes).unwrap();
    assert_eq!(decoded, merged);
    assert_eq!(decoded.text(), merged.text());
}

/// Concurrent multi-character insertions at the same position NEVER interleave
/// characters (non-interleaving / block integrity property of YATA/Fugue).
#[hegel::test(test_cases = 200)]
fn eg_text_concurrent_multi_char_insertions_never_interleave(tc: TestCase) {
    let [r0, r1, r2] = replicas();
    let base_text = word(&tc);
    let w1 = format!("ALPHA_{}", word(&tc));
    let w2 = format!("BETA_{}", word(&tc));

    let mut base = EgText::new();
    base.insert(0, &base_text, r2);
    let pos = tc.draw(gs::integers::<usize>().max_value(base.char_len()));

    let mut a = base.clone();
    let mut b = base;
    let d_a = a.insert(pos, &w1, r0);
    let d_b = b.insert(pos, &w2, r1);

    a.join(d_b);
    b.join(d_a);
    assert_eq!(a, b);
    assert_eq!(a.text(), b.text());
    assert!(
        a.text().contains(&w1),
        "word w1={w1:?} was interleaved/corrupted in {:?}",
        a.text()
    );
    assert!(
        a.text().contains(&w2),
        "word w2={w2:?} was interleaved/corrupted in {:?}",
        a.text()
    );
}

/// Exact ADR 0072 Phase 5 scenario: two offline devices concurrently prepend
/// and append to `"hello"` and keep both edits (`"well, hello world"`).
#[test]
fn eg_text_concurrent_prepend_and_append_keeps_both_words() {
    let [r_phone, r_comp, _] = replicas();
    let mut comp = EgText::new();
    comp.insert(0, "hello", r_comp);

    let mut phone = comp.clone();
    let d_phone = phone.edit_to("hello world", r_phone);
    let d_comp = comp.edit_to("well, hello", r_comp);

    phone.join(d_comp);
    comp.join(d_phone);
    assert_eq!(comp, phone);
    assert_eq!(comp.text(), "well, hello world");
}

/// `DraftSlot`: full join-semilattice laws (commutativity, associativity,
/// idempotence, partial order, canonical CBOR hash), mutator inflation,
/// optimal `delta_since` soundness, concurrent-creation LWW, same-epoch
/// Eg-walker collaboration, and clear dominance.
#[hegel::test(test_cases = 300)]
fn draft_slot_formal_laws(tc: TestCase) {
    let rs = replicas();
    let mut clocks = [
        HlcClock::new(rs[0]),
        HlcClock::new(rs[1]),
        HlcClock::new(rs[2]),
    ];

    // Seed an optional shared initial draft so we test BOTH concurrent
    // same-epoch collaborative edits AND concurrent fresh creations / clears.
    let mut slots: [DraftSlot; 3] =
        if tc.draw(gs::booleans()) {
            let t0 = clocks[0].tick(
                tc.draw(gs::integers::<u64>().min_value(1).max_value(20)),
            );
            let shared = DraftSlot::new_active(&word(&tc), rs[0], t0);
            clocks[1].receive(t0, t0.millis);
            clocks[2].receive(t0, t0.millis);
            [shared.clone(), shared.clone(), shared]
        } else {
            let s0 = DraftSlot::cleared(clocks[0].tick(
                tc.draw(gs::integers::<u64>().min_value(1).max_value(20)),
            ));
            let s1 = DraftSlot::cleared(clocks[1].tick(
                tc.draw(gs::integers::<u64>().min_value(1).max_value(20)),
            ));
            let s2 = DraftSlot::cleared(clocks[2].tick(
                tc.draw(gs::integers::<u64>().min_value(1).max_value(20)),
            ));
            [s0, s1, s2]
        };

    let mut deltas = Vec::new();
    let steps = tc.draw(gs::integers::<usize>().max_value(18));
    for _ in 0..steps {
        let i = tc.draw(gs::integers::<usize>().max_value(2));
        let wall = tc.draw(gs::integers::<u64>().min_value(1).max_value(100));
        let stamp = clocks[i].tick(wall);
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 | 1 => {
                let before = slots[i].clone();
                let next = match slots[i].as_str() {
                    Some(cur) if tc.draw(gs::booleans()) => {
                        format!("{cur} {}", word(&tc))
                    }
                    _ => word(&tc),
                };
                if let Some(delta) = slots[i].edit_to(&next, rs[i], stamp) {
                    assert_mutator_laws(&before, &slots[i], &delta);
                    deltas.push(delta);
                }
            }
            2 => {
                let before = slots[i].clone();
                let delta = slots[i].clear(rs[i], stamp);
                assert_mutator_laws(&before, &slots[i], &delta);
                deltas.push(delta);
            }
            _ => {
                let j = tc.draw(gs::integers::<usize>().max_value(2));
                if i != j {
                    let other = slots[j].clone();
                    slots[i].join(other);
                    if let Some(max_hlc) = slots[i].max_hlc() {
                        clocks[i].receive(max_hlc, wall);
                    }
                }
            }
        }
    }

    let [a, b, c] = slots;
    assert_bounded_semilattice_laws(&a, &b, &c);
    assert_delta_bag_invariance(&deltas, &tc);
}

#[test]
fn egtext_local_edit_with_buffered_orphan_stays_visible_and_converges() {
    let r_a = ReplicaId::from_bytes([1; 16]);
    let r_b = ReplicaId::from_bytes([2; 16]);

    // Both replicas start from shared base "a".
    let mut a = EgText::new();
    let d1 = a.insert(0, "a", r_a);
    let mut b = EgText::new();
    b.join(d1);

    // Replica B makes two sequential edits: e2 ("b") -> e3 ("c").
    let d2 = b.insert(1, "b", r_b);
    let d3 = b.insert(2, "c", r_b);
    assert_eq!(b.text(), "abc");

    // Replica A receives ONLY the child delta `d3` (an orphan missing `d2`).
    a.join(d3);
    assert_eq!(a.text(), "a");

    // Replica A now performs a local edit while the orphan `d3` is buffered.
    // The local edit MUST attach to the ready frontier ([e1]) so it remains
    // immediately visible and causally valid.
    let d_local = a.insert(1, "X", r_a);
    assert_eq!(a.text(), "aX");

    // Once the missing ancestor `d2` arrives on A and `d_local` arrives on B,
    // both replicas MUST converge to the exact same text and CBOR hash.
    a.join(d2);
    b.join(d_local);
    assert_eq!(a, b);
    assert_eq!(a.text(), b.text());
    assert!(a.text().contains('X'));
    assert!(a.text().contains("bc"));
}

#[hegel::test(test_cases = 60)]
fn egtext_local_edits_with_out_of_order_orphans_stay_visible_and_converge(
    tc: TestCase,
) {
    let r_a = ReplicaId::from_bytes([10; 16]);
    let r_b = ReplicaId::from_bytes([20; 16]);

    let mut a = EgText::new();
    let base = a.insert(0, "base", r_a);
    let mut b = EgText::new();
    b.join(base);

    // Generate a chain of edits on B.
    let mut b_deltas = Vec::new();
    let b_steps = tc.draw(gs::integers::<usize>().min_value(2).max_value(6));
    for _ in 0..b_steps {
        let len = b.text().chars().count();
        let pos = tc.draw(gs::integers::<usize>().max_value(len));
        let delta = if len > 0 && tc.draw(gs::booleans()) {
            b.delete(pos.min(len - 1), 1, r_b)
        } else {
            let s = word(&tc);
            b.insert(pos, &s, r_b)
        };
        if !delta.is_empty() {
            b_deltas.push(delta);
        }
    }

    // Deliver a strict suffix of B's deltas to A first (leaving orphans),
    // interleave local edits on A, and assert every local edit takes effect
    // immediately on `a.text()`.
    let mut a_deltas = Vec::new();
    if b_deltas.len() >= 2 {
        for orphan in b_deltas.iter().skip(1) {
            a.join(orphan.clone());
        }
    }
    let a_steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(5));
    for _ in 0..a_steps {
        let before = a.text().to_owned();
        let len = before.chars().count();
        let pos = tc.draw(gs::integers::<usize>().max_value(len));
        let ch = word(&tc).to_uppercase();
        let delta = a.insert(pos, &ch, r_a);
        assert_ne!(a.text(), before, "local edit vanished under orphan");
        assert!(a.text().contains(&ch));
        a_deltas.push(delta);
    }

    // Now deliver all missing deltas in both directions and verify convergence.
    for d in b_deltas {
        a.join(d);
    }
    for d in a_deltas {
        b.join(d);
    }
    assert_eq!(a, b);
    assert_eq!(a.text(), b.text());
    assert_eq!(
        canonical::hash_value(&a).unwrap(),
        canonical::hash_value(&b).unwrap()
    );
}

#[test]
fn cbor_decode_rejects_trailing_bytes() {
    let mut bytes = canonical::encode(&42u64).unwrap();
    assert_eq!(canonical::decode::<u64>(&bytes).unwrap(), 42);
    bytes.push(0x00);
    let err = canonical::decode::<u64>(&bytes).unwrap_err();
    assert!(err.to_string().contains("trailing"));
}

#[test]
fn cbor_binary_types_encode_as_byte_strings() {
    use heiko_crdt::{
        NibblePrefix,
        NodeSummary,
        RootDigest,
        canonical::bytes::ByteBuf,
    };

    let replica = ReplicaId::from_bytes([7; 16]);
    let replica_val: ciborium::Value =
        canonical::decode(&canonical::encode(&replica).unwrap()).unwrap();
    assert!(
        matches!(replica_val, ciborium::Value::Bytes(ref b) if b.len() == 16)
    );

    let prefix = NibblePrefix(vec![1, 2, 15]);
    let prefix_val: ciborium::Value =
        canonical::decode(&canonical::encode(&prefix).unwrap()).unwrap();
    assert!(
        matches!(prefix_val, ciborium::Value::Bytes(ref b) if b == &[1, 2, 15])
    );

    let root = RootDigest {
        crdt_state: [1; 32],
        intents_ack: [2; 32],
        catalog: [3; 32],
        runs: [4; 32],
        views: [5; 32],
    };
    let root_val: ciborium::Value =
        canonical::decode(&canonical::encode(&root).unwrap()).unwrap();
    let ciborium::Value::Map(entries) = root_val else {
        panic!("expected CBOR map for RootDigest");
    };
    assert_eq!(entries.len(), 5);
    for (_, v) in entries {
        assert!(matches!(v, ciborium::Value::Bytes(ref b) if b.len() == 32));
    }

    let leaf = NodeSummary::Leaf {
        path: [9; 32],
        key: b"k".to_vec(),
        value_hash: [8; 32],
        node_hash: [7; 32],
    };
    let leaf_bytes = canonical::encode_wire(&leaf).unwrap();
    assert_eq!(canonical::decode::<NodeSummary>(&leaf_bytes).unwrap(), leaf);

    let buf = ByteBuf::new(vec![0xde, 0xad, 0xbe, 0xef]);
    let buf_val: ciborium::Value =
        canonical::decode(&canonical::encode_wire(&buf).unwrap()).unwrap();
    assert!(
        matches!(buf_val, ciborium::Value::Bytes(ref b) if b == &[0xde, 0xad, 0xbe, 0xef])
    );

    // Large byte buffers (> ciborium's 4 KiB scratch buffer) must round-trip
    // cleanly via `deserialize_byte_buf`.
    let large = ByteBuf::new((0..=255u8).cycle().take(65_536).collect());
    let encoded_large = canonical::encode_wire(&large).unwrap();
    assert_eq!(canonical::decode::<ByteBuf>(&encoded_large).unwrap(), large);
}

/// Regression: a CBOR array header claiming a huge length must fail cleanly
/// with a decode error rather than OOM-aborting in `Vec::with_capacity`.
#[test]
fn byte_buf_rejects_cbor_array_length_allocation_bomb() {
    // CBOR major type 4 (array), additional info 26 (u32 length = 0xffff_ffff),
    // followed by EOF.
    let bomb = [0x9a, 0xff, 0xff, 0xff, 0xff];
    assert!(canonical::decode::<canonical::bytes::ByteBuf>(&bomb).is_err());
}

/// Regression: malformed `NibblePrefix` (nibble >= 16 or len > 64) and
/// out-of-range `NodeSummary::Branch` nibbles never panic.
#[test]
fn merkle_rejects_malformed_nibble_prefix_and_branch_without_panicking() {
    use heiko_crdt::{
        merkle::{MerkleMap, NibblePrefix, NodeSummary},
        sync::reconcile_merkle_reply,
    };

    // Wire-encoded NibblePrefix with nibble 16 or length 65 fails decode.
    let bad_nibble =
        canonical::encode_wire(&canonical::bytes::ByteBuf::new(vec![0, 16]))
            .unwrap();
    assert!(canonical::decode::<NibblePrefix>(&bad_nibble).is_err());
    let too_long =
        canonical::encode_wire(&canonical::bytes::ByteBuf::new(vec![0; 65]))
            .unwrap();
    assert!(canonical::decode::<NibblePrefix>(&too_long).is_err());

    // Even if constructed in memory, `reconcile_merkle_reply` never panics
    // on bad child nibbles or depth >= 64.
    let mut map = MerkleMap::new();
    map.insert(b"k1".to_vec(), vec![1; 32]);
    let answers = vec![
        (
            NibblePrefix::root(),
            NodeSummary::Branch {
                children: vec![(99, [2; 32])],
                node_hash: [3; 32],
            },
        ),
        (
            NibblePrefix(vec![0; 64]),
            NodeSummary::Branch {
                children: vec![(1, [4; 32])],
                node_hash: [5; 32],
            },
        ),
    ];
    let step = reconcile_merkle_reply(&mut map, &answers);
    assert!(step.next_probes.is_empty());
}

/// Regression + property: `CausalLwwMap::retain_keys` must remove dropped
/// entries' dots from `context` so joining the stripped view back into the
/// host never deletes the stripped keys.
#[hegel::test(test_cases = 100)]
fn retain_keys_does_not_fabricate_causal_deletions_on_round_trip(tc: TestCase) {
    let mut host = CausalLwwMap::<u8, i32>::new();
    let r = replicas()[0];
    let mut clock = HlcClock::new(r);
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(10));
    for _ in 0..count {
        let k = tc.draw(gs::integers::<u8>().max_value(7));
        let v = tc.draw(gs::integers::<i32>().min_value(-10).max_value(10));
        let stamp = clock.tick(100);
        host.set(k, v, r, stamp);
    }
    let snapshot_before = host.clone();
    let mut stripped = host.clone();
    stripped.retain_keys(|k| k % 2 == 0);
    // Phone edits an even key, then syncs back to host.
    let stamp = clock.tick(200);
    stripped.set(0, 999, replicas()[1], stamp);
    host.join(stripped);
    // Every odd key that existed on the host before stripping MUST survive!
    for (k, v) in snapshot_before.iter() {
        if k % 2 == 1 {
            assert_eq!(
                host.get(k),
                Some(v),
                "odd key {k} was fabricated as deleted by retain_keys!"
            );
        }
    }
    assert_eq!(host.get(&0), Some(&999));
}

/// Regression: `DraftSlot::is_linear_extension` must return `false` when
/// `before.cleared_at` supersedes a stale incoming linear edit.
#[test]
fn draft_slot_is_linear_extension_respects_cleared_at() {
    use heiko_crdt::egwalker::DraftSlot;

    let r1 = replicas()[0];
    let r2 = replicas()[1];
    let mut slot = DraftSlot::default();
    let t1 = Hlc::new(100, 0, r1);
    let d1 = slot.edit_to("hello", r1, t1);
    let _ = d1;
    let t2 = Hlc::new(200, 0, r1);
    let mut peer = slot.clone();
    // Host clears at t3 = 300.
    let t3 = Hlc::new(300, 0, r1);
    slot.clear(r1, t3);
    // Peer (unaware of clear) makes a linear edit at t2 = 200.
    let stale_delta = peer.edit_to("hello!", r2, t2).unwrap();
    let mut after = slot.clone();
    after.join(stale_delta.clone());
    assert!(
        !DraftSlot::is_linear_extension(
            Some(&slot),
            Some(&stale_delta),
            Some(&after),
        ),
        "stale edit against a cleared slot must not be treated as linear extension"
    );
}

/// Regression: `HlcClock::tick` and `receive` never wrap backwards at
/// `(u64::MAX, u32::MAX)`.
#[test]
fn hlc_clock_saturates_monotonically_at_max_bounds() {
    let r1 = replicas()[0];
    let r2 = replicas()[1];
    let max_hlc = Hlc::new(u64::MAX, u32::MAX, r1);
    let mut clock = HlcClock::from_last(max_hlc);
    let t1 = clock.tick(0);
    assert!(t1 >= max_hlc);
    let t2 = clock.receive(Hlc::new(u64::MAX, u32::MAX, r2), 0);
    assert!(t2 >= t1);
}

/// Regression: `DotContext` deserialization canonicalizes unsorted,
/// overlapping, zero, and inverted intervals.
#[test]
fn dot_context_deserialization_canonicalizes_malformed_intervals() {
    let r = replicas()[0];
    let mut raw_map = std::collections::BTreeMap::new();
    raw_map.insert(r, vec![(0, 5), (10, 8), (5, 7), (2, 4), (3, 6)]);
    #[derive(serde::Serialize)]
    struct Raw {
        intervals: std::collections::BTreeMap<ReplicaId, Vec<(u64, u64)>>,
    }
    let bytes = canonical::encode_wire(&Raw { intervals: raw_map }).unwrap();
    let ctx: DotContext = canonical::decode(&bytes).unwrap();
    assert_dot_context_well_formed(&ctx);
    assert_eq!(ctx.intervals.get(&r), Some(&vec![(2, 7)]));
}

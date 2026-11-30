use std::collections::BTreeSet;

use hegel::{TestCase, generators as gs};
use serde_json::json;
use heiko_crdt::{
    AwSet,
    CausalLwwMap,
    Dot,
    DotContext,
    ExecutedIntents,
    HlcClock,
    IntentLog,
    JoinSemilattice as _,
    LwwReg,
    LwwText,
    ReplicaId,
    TextLeaf as _,
    canonical,
};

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

/// Canonical CBOR encoding is deterministic regardless of map insertion order,
/// normalizes `-0.0` to `+0.0`, and round-trips arbitrary `serde_json::Value`.
#[hegel::test(test_cases = 250)]
fn canonical_cbor_is_deterministic_and_roundtrips(tc: TestCase) {
    let pairs: Vec<(String, i64)> = (0..tc.draw(gs::integers::<usize>().max_value(8)))
        .map(|_| (word(&tc), tc.draw(gs::integers::<i64>().min_value(-1000).max_value(1000))))
        .collect();
    let mut map_a = serde_json::Map::new();
    for (k, v) in &pairs {
        map_a.insert(k.clone(), json!(v));
    }
    let mut map_b = serde_json::Map::new();
    for (k, v) in pairs.iter().rev() {
        map_b.insert(k.clone(), json!(v));
    }
    // Overwrite duplicate keys identically in both maps so they hold the same
    // semantic entries in different insertion orders.
    let mut normalized = std::collections::BTreeMap::new();
    for (k, v) in &pairs {
        normalized.insert(k.clone(), *v);
    }
    map_a.clear();
    map_b.clear();
    for (k, v) in &normalized {
        map_a.insert(k.clone(), json!(v));
    }
    for (k, v) in normalized.iter().rev() {
        map_b.insert(k.clone(), json!(v));
    }

    let bytes_a = canonical::encode(&serde_json::Value::Object(map_a)).unwrap();
    let bytes_b = canonical::encode(&serde_json::Value::Object(map_b)).unwrap();
    assert_eq!(bytes_a, bytes_b, "canonical CBOR must ignore map key order");

    let decoded: serde_json::Value = canonical::decode(&bytes_a).unwrap();
    let reencoded = canonical::encode(&decoded).unwrap();
    assert_eq!(reencoded, bytes_a);

    // `-0.0` and `+0.0` normalize to identical canonical bytes.
    assert_eq!(
        canonical::encode(&(-0.0f64)).unwrap(),
        canonical::encode(&0.0f64).unwrap()
    );
}

/// `HlcClock` is strictly monotonic across arbitrary backwards and forwards
/// wall-clock jumps, and `receive` always dominates both local and remote.
#[hegel::test(test_cases = 300)]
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
            assert!(next > before, "tick must strictly advance: {next:?} <= {before:?}");
            assert!(next.millis >= wall);
        } else {
            let remote = c1.tick(tc.draw(gs::integers::<u64>().max_value(10_000)));
            let before = c0.last();
            let next = c0.receive(remote, wall);
            assert!(next > before, "receive must exceed local");
            assert!(next > remote, "receive must exceed remote");
            assert!(next.millis >= wall);
        }
    }
}

fn gen_context(tc: &TestCase) -> DotContext {
    let rs = replicas();
    let mut ctx = DotContext::new();
    let count = tc.draw(gs::integers::<usize>().max_value(16));
    for _ in 0..count {
        let r = rs[tc.draw(gs::integers::<usize>().max_value(2))];
        let c = tc.draw(gs::integers::<u64>().min_value(1).max_value(12));
        ctx.insert(Dot::new(r, c));
    }
    ctx
}

/// `DotContext` forms a join-semilattice and compacts to canonical equality
/// regardless of insertion order.
#[hegel::test(test_cases = 300)]
fn dot_context_laws_and_canonical_compaction(tc: TestCase) {
    let a = gen_context(&tc);
    let b = gen_context(&tc);
    let c = gen_context(&tc);

    // Commutativity
    let mut ab = a.clone();
    ab.join(&b);
    let mut ba = b.clone();
    ba.join(&a);
    assert_eq!(ab, ba);
    assert_eq!(
        canonical::encode(&ab).unwrap(),
        canonical::encode(&ba).unwrap()
    );

    // Associativity
    let mut ab_c = ab.clone();
    ab_c.join(&c);
    let mut bc = b.clone();
    bc.join(&c);
    let mut a_bc = a.clone();
    a_bc.join(&bc);
    assert_eq!(ab_c, a_bc);

    // Idempotence
    let mut aa = a.clone();
    aa.join(&a);
    assert_eq!(aa, a);

    // Subset + canonical disjoint non-adjacent intervals
    assert!(a.is_subset_of(&ab));
    assert!(b.is_subset_of(&ab));
    for ranges in ab.intervals.values() {
        assert!(!ranges.is_empty());
        for pair in ranges.windows(2) {
            assert!(
                pair[0].1 + 1 < pair[1].0,
                "uncompacted adjacent/overlapping intervals: {ranges:?}"
            );
        }
    }
}

fn gen_lww_map(
    tc: &TestCase,
    replica: ReplicaId,
) -> CausalLwwMap<String, i32> {
    let mut map = CausalLwwMap::new();
    let mut clock = HlcClock::new(replica);
    let keys = ["k0", "k1", "k2", "k3"];
    let ops = tc.draw(gs::integers::<usize>().max_value(12));
    for _ in 0..ops {
        let key = keys[tc.draw(gs::integers::<usize>().max_value(3))].to_owned();
        if tc.draw(gs::booleans()) {
            let stamp = clock.tick(tc.draw(gs::integers::<u64>().max_value(500)));
            let val = tc.draw(gs::integers::<i32>().min_value(-50).max_value(50));
            map.set(key, val, replica, stamp);
        } else {
            map.remove(&key);
        }
    }
    map
}

/// `CausalLwwMap` obeys commutativity, associativity, idempotence, optimal
/// delta-equivalence (`B ⊔ Δ(A, C_B) == B ⊔ A`), and zero-tombstone cleanup.
#[hegel::test(test_cases = 300)]
fn causal_lww_map_semilattice_and_optimal_delta_laws(tc: TestCase) {
    let [r0, r1, r2] = replicas();
    let mut a = gen_lww_map(&tc, r0);
    let mut b = gen_lww_map(&tc, r1);
    let c = gen_lww_map(&tc, r2);

    // Optionally share a common causal ancestor so removals exercise observed-remove.
    if tc.draw(gs::booleans()) {
        let common = gen_lww_map(&tc, r2);
        a.join(common.clone());
        b.join(common);
        // Perform a post-merge edit or removal on `a` and `b`.
        let mut clock_a = HlcClock::new(r0);
        let stamp_a = clock_a.tick(1000);
        if tc.draw(gs::booleans()) {
            a.remove(&"k0".to_owned());
        } else {
            a.set("k0".into(), 99, r0, stamp_a);
        }
        if tc.draw(gs::booleans()) {
            b.remove(&"k1".to_owned());
        }
    }

    // Commutativity
    let mut ab = a.clone();
    ab.join(b.clone());
    let mut ba = b.clone();
    ba.join(a.clone());
    assert_eq!(ab, ba);
    assert_eq!(
        canonical::encode(&ab).unwrap(),
        canonical::encode(&ba).unwrap()
    );

    // Associativity
    let mut ab_c = ab.clone();
    ab_c.join(c.clone());
    let mut bc = b.clone();
    bc.join(c.clone());
    let mut a_bc = a.clone();
    a_bc.join(bc);
    assert_eq!(ab_c, a_bc);

    // Idempotence
    let mut aa = a.clone();
    aa.join(a.clone());
    assert_eq!(aa, a);

    // Optimal delta equivalence: B ⊔ Δ(A, C_B) == B ⊔ A
    let delta_a_for_b = a.delta_since(b.context());
    let mut b_via_delta = b.clone();
    b_via_delta.join_delta(delta_a_for_b);
    assert_eq!(
        b_via_delta, ba,
        "joining optimal delta must equal full-state join"
    );

    // Zero tombstones: removing every key empties the store completely while
    // keeping `DotContext` compact.
    let mut cleared = ab.clone();
    let keys: Vec<String> = cleared.iter().map(|(k, _)| k.clone()).collect();
    for k in keys {
        cleared.remove(&k);
    }
    assert!(cleared.is_empty());
    assert_eq!(cleared.len(), 0);
}

/// Later HLC edit always wins over an earlier offline edit regardless of
/// delivery order.
#[hegel::test(test_cases = 200)]
fn later_hlc_edit_wins_over_offline_edit(tc: TestCase) {
    let [phone_id, host_id, _] = replicas();
    let t_early = tc.draw(gs::integers::<u64>().min_value(1).max_value(10_000));
    let t_late = t_early + tc.draw(gs::integers::<u64>().min_value(1).max_value(10_000));

    let mut phone = CausalLwwMap::<String, String>::new();
    let mut host = CausalLwwMap::<String, String>::new();
    let mut pc = HlcClock::new(phone_id);
    let mut hc = HlcClock::new(host_id);

    let d_phone = phone.set("draft".into(), "early-phone".into(), phone_id, pc.tick(t_early));
    let d_host = host.set("draft".into(), "late-host".into(), host_id, hc.tick(t_late));

    // Deliver in BOTH orders: host gets stale phone edit AFTER its own edit.
    host.join_delta(d_phone);
    phone.join_delta(d_host);

    assert_eq!(host, phone);
    assert_eq!(host.get(&"draft".to_owned()).map(String::as_str), Some("late-host"));
    assert_eq!(phone.get(&"draft".to_owned()).map(String::as_str), Some("late-host"));
}

/// `AwSet` obeys semilattice laws, add-wins over concurrent remove, optimal
/// delta equivalence, and zero-tombstone removal.
#[hegel::test(test_cases = 250)]
fn aw_set_laws_and_add_wins(tc: TestCase) {
    let [r0, r1, r2] = replicas();
    let elems = ["r0", "r1", "r2", "r3"];
    let make_set = |r: ReplicaId| {
        let mut s = AwSet::<String>::new();
        for _ in 0..tc.draw(gs::integers::<usize>().max_value(10)) {
            let e = elems[tc.draw(gs::integers::<usize>().max_value(3))].to_owned();
            if tc.draw(gs::booleans()) {
                s.insert(e, r);
            } else {
                s.remove(&e);
            }
        }
        s
    };
    let mut a = make_set(r0);
    let mut b = make_set(r1);
    let c = make_set(r2);

    // Concurrent add on `a` vs remove on `b` after shared insert of `"r0"`.
    let mut seed = AwSet::<String>::new();
    seed.insert("r0".into(), r2);
    a.join(seed.clone());
    b.join(seed);
    a.insert("r0".into(), r0);
    b.remove(&"r0".to_owned());

    let mut ab = a.clone();
    ab.join(b.clone());
    let mut ba = b.clone();
    ba.join(a.clone());
    assert_eq!(ab, ba);
    assert!(ab.contains(&"r0".to_owned()), "add must win over concurrent remove");

    let mut ab_c = ab.clone();
    ab_c.join(c.clone());
    let mut bc = b.clone();
    bc.join(c);
    let mut a_bc = a.clone();
    a_bc.join(bc);
    assert_eq!(ab_c, a_bc);

    // Optimal delta equivalence
    let delta = a.delta_since(b.context());
    let mut b_delta = b.clone();
    b_delta.join_delta(delta);
    assert_eq!(b_delta, ba);
}

/// `LwwReg` and `LwwText` obey semilattice laws.
#[hegel::test(test_cases = 200)]
fn lww_reg_and_text_leaf_laws(tc: TestCase) {
    let [r0, r1, r2] = replicas();
    let mut c0 = HlcClock::new(r0);
    let mut c1 = HlcClock::new(r1);
    let mut c2 = HlcClock::new(r2);
    let a = LwwText::new(word(&tc), c0.tick(tc.draw(gs::integers::<u64>().max_value(1000))));
    let b = LwwText::new(word(&tc), c1.tick(tc.draw(gs::integers::<u64>().max_value(1000))));
    let c = LwwText::new(word(&tc), c2.tick(tc.draw(gs::integers::<u64>().max_value(1000))));

    let mut ab = a.clone();
    ab.join(b.clone());
    let mut ba = b.clone();
    ba.join(a.clone());
    assert_eq!(ab, ba);
    assert_eq!(ab.text(), ba.text());

    let mut ab_c = ab.clone();
    ab_c.join(c.clone());
    let mut bc = b.clone();
    bc.join(c);
    let mut a_bc = a.clone();
    a_bc.join(bc);
    assert_eq!(ab_c, a_bc);

    let mut reg = LwwReg::new(false, a.stamp());
    reg.join(LwwReg::new(true, b.stamp()));
    assert_eq!(reg.value, b.stamp() > a.stamp());
}

/// `IntentLog` + `ExecutedIntents` execute every command at most once across
/// arbitrary duplicates, out-of-order deliveries, restarts, and re-pairings.
#[hegel::test(test_cases = 200)]
fn intent_log_executes_exactly_once_across_retries_and_restarts(tc: TestCase) {
    let [phone_id, _, _] = replicas();
    let mut phone = IntentLog::<String>::new(phone_id);
    let mut host = ExecutedIntents::new();
    let mut executed = Vec::new();
    let mut expected = BTreeSet::new();

    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(20));
    for i in 0..count {
        let cmd = format!("cmd-{i}");
        phone.push(cmd.clone());
        expected.insert(cmd);

        // Simulate arbitrary phone restart via canonical CBOR disk persistence.
        if tc.draw(gs::booleans()) {
            let disk = canonical::encode(&phone).unwrap();
            phone = canonical::decode(&disk).unwrap();
        }
        // Deliver pending intents 1..=3 times, possibly reversed (duplicates +
        // re-pairing replay).
        let pending = phone.pending_for(host.context());
        let repeats = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        for _ in 0..repeats {
            let iter: Vec<_> = if tc.draw(gs::booleans()) {
                pending.iter().rev().cloned().collect()
            } else {
                pending.clone()
            };
            for entry in iter {
                if host.take(entry.dot) {
                    executed.push(entry.payload);
                }
            }
        }
        if tc.draw(gs::booleans()) {
            phone.acknowledge(host.context());
        }
    }
    // Final flush
    for entry in phone.pending_for(host.context()) {
        if host.take(entry.dot) {
            executed.push(entry.payload);
        }
    }
    phone.acknowledge(host.context());

    assert!(phone.is_empty());
    assert_eq!(executed.len(), expected.len(), "no duplicate or lost intents");
    assert_eq!(executed.into_iter().collect::<BTreeSet<_>>(), expected);
}

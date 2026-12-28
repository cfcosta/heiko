//! Causal visibility vs. strong eventual consistency tests for Class A deltas
//! under partial delivery, reordering, duplicates, and reconnects (Issue #74,
//! Almeida–Shoker–Baquero §6.1 Definition 6 & Proposition 2, ADR 0072 §6).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_crdt::{
    dot::{Hlc, HlcClock, ReplicaId, WallNanos},
    store::JoinSemilattice as _,
};
use heiko_ui_state::{
    class_a::ClassAState,
    phones::PhoneUp,
    update::HostUpdate,
    workspace::headless::HeadlessWorkspace,
};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
enum FieldOp {
    SetUi { key: String, val: i64, hlc: Hlc },
    SetClosed { run: String, closed: bool, hlc: Hlc },
    HideProject { project: String },
}

#[derive(Debug, Clone)]
struct HistoryEntry {
    op: FieldOp,
    /// Indices of earlier ops on the same causal chain that happened-before
    /// this op (its causal base dependencies).
    deps: Vec<usize>,
    /// Single-mutation delta emitted by the host for this op.
    delta: ClassAState,
}

/// Independent operation-history oracle for a subset of delivered op indices.
/// Does NOT use `ClassAState::join` or `DotContext` intervals.
struct OracleView {
    ui: BTreeMap<String, i64>,
    closed: BTreeSet<String>,
    hidden_projects: BTreeSet<String>,
}

fn eval_oracle(
    history: &[HistoryEntry],
    delivered: &BTreeSet<usize>,
) -> OracleView {
    let mut ui_best: BTreeMap<String, (Hlc, i64)> = BTreeMap::new();
    let mut closed_best: BTreeMap<String, (Hlc, bool)> = BTreeMap::new();
    let mut hidden_projects: BTreeSet<String> = BTreeSet::new();

    for &idx in delivered {
        match &history[idx].op {
            FieldOp::SetUi { key, val, hlc } => {
                let replace =
                    ui_best.get(key).is_none_or(|(prev_hlc, _)| hlc > prev_hlc);
                if replace {
                    ui_best.insert(key.clone(), (*hlc, *val));
                }
            }
            FieldOp::SetClosed { run, closed, hlc } => {
                let replace = closed_best
                    .get(run)
                    .is_none_or(|(prev_hlc, _)| hlc > prev_hlc);
                if replace {
                    closed_best.insert(run.clone(), (*hlc, *closed));
                }
            }
            FieldOp::HideProject { project } => {
                hidden_projects.insert(project.clone());
            }
        }
    }

    OracleView {
        ui: ui_best.into_iter().map(|(k, (_, v))| (k, v)).collect(),
        closed: closed_best
            .into_iter()
            .filter_map(|(k, (_, is_closed))| is_closed.then_some(k))
            .collect(),
        hidden_projects,
    }
}

fn assert_workspace_matches_oracle(
    ws: &HeadlessWorkspace,
    oracle: &OracleView,
) {
    // Check projected `ui_state` under plugin "p".
    for (k, v) in &oracle.ui {
        assert_eq!(
            ws.synced.ui_state.get("p", k),
            Some(&json!(v)),
            "projected ui_state mismatch for key {k}"
        );
    }
    for ((plugin, k), val) in ws.synced.crdt.ui.iter() {
        if plugin == "p" && val.value().is_some() {
            assert_eq!(
                oracle.ui.get(k).map(|v| json!(v)),
                val.value().cloned(),
                "extra unexpected ui key {k} in workspace"
            );
        }
    }

    // Check projected `closed` runs.
    let actual_closed: BTreeSet<String> = ws
        .synced
        .closed
        .iter()
        .map(|r| r.0.as_ref().to_owned())
        .collect();
    assert_eq!(
        actual_closed, oracle.closed,
        "projected closed runs mismatch"
    );

    // Check `hidden_projects` AwSet.
    let actual_hidden: BTreeSet<String> =
        ws.synced.crdt.hidden_projects.iter().cloned().collect();
    assert_eq!(
        actual_hidden, oracle.hidden_projects,
        "hidden_projects mismatch"
    );
}

fn is_causally_closed(
    history: &[HistoryEntry],
    delivered: &BTreeSet<usize>,
) -> bool {
    delivered
        .iter()
        .all(|&idx| history[idx].deps.iter().all(|dep| delivered.contains(dep)))
}

/// Small deterministic regression (`x` followed by dependent `y`):
/// - Under in-order delivery or covering-state `SyncClassA` / `Snapshot`,
///   the receiver NEVER observes `y` without `x`.
/// - Under a partial-delivery gap where single-op `ClassADelta(y)` arrives
///   before `ClassADelta(x)`, the receiver intentionally observes SEC-only
///   intermediate state (`y` without `x`), and `reconcile_heartbeat` ->
///   `PhoneUp::SyncClassA` -> covering `HostUpdate::ClassADelta(full)`
///   recovers both `x` and `y` and restores causal closure.
#[test]
fn class_a_x_then_y_causal_visibility_and_partial_delivery_recovery() {
    let host_id = ReplicaId::from_bytes([1; 16]);
    let phone_id = ReplicaId::from_bytes([2; 16]);
    let mut host_clock = HlcClock::new(host_id);
    let mut host_ws = HeadlessWorkspace::new(host_id);

    // Host performs `x` then dependent `y` (across keys & Class A fields).
    let t1 = host_clock.tick_wall(WallNanos::from_nanos(1_000_000));
    let delta_x =
        host_ws
            .synced
            .crdt
            .set_ui("p", "x", Some(Value::from(1)), host_id, t1);
    let t2 = host_clock.tick_wall(WallNanos::from_nanos(2_000_000));
    let mut delta_y =
        host_ws
            .synced
            .crdt
            .set_ui("p", "y", Some(Value::from(1)), host_id, t2);
    let delta_y_closed = host_ws.synced.crdt.set_closed(
        &RunId(Arc::from("r1")),
        true,
        host_id,
        t2,
    );
    delta_y.join(delta_y_closed);

    // 1. In-order delivery preserves causal closure at every intermediate step.
    let mut ordered_phone = HeadlessWorkspace::new(phone_id);
    ordered_phone.apply(
        &HostUpdate::ClassADelta(Box::new(delta_x.clone())),
        1_000_000,
    );
    assert_eq!(ordered_phone.synced.ui_state.get("p", "x"), Some(&json!(1)));
    assert_eq!(ordered_phone.synced.ui_state.get("p", "y"), None);
    ordered_phone.apply(
        &HostUpdate::ClassADelta(Box::new(delta_y.clone())),
        2_000_000,
    );
    assert_eq!(ordered_phone.synced.ui_state.get("p", "x"), Some(&json!(1)));
    assert_eq!(ordered_phone.synced.ui_state.get("p", "y"), Some(&json!(1)));
    assert!(
        ordered_phone
            .synced
            .closed
            .contains(&RunId(Arc::from("r1")))
    );

    // 2. Partial delivery gap: single-op `delta_y` arrives without `delta_x`.
    //    Documented SEC-only intermediate observation: `y` is visible without `x`.
    let mut gapped_phone = HeadlessWorkspace::new(phone_id);
    gapped_phone.apply(&HostUpdate::ClassADelta(Box::new(delta_y)), 2_000_000);
    assert_eq!(gapped_phone.synced.ui_state.get("p", "x"), None);
    assert_eq!(gapped_phone.synced.ui_state.get("p", "y"), Some(&json!(1)));
    assert!(gapped_phone.synced.closed.contains(&RunId(Arc::from("r1"))));

    // 3. Reconnect / RootHeartbeat detects drift and triggers full-state
    //    `PhoneUp::SyncClassA`, whose covering `ClassADelta` reply restores `x`.
    let host_root = host_ws.root_digest();
    let ups = gapped_phone.reconcile_heartbeat(1, &host_root);
    let phone_sync = ups
        .into_iter()
        .find_map(|up| match up {
            PhoneUp::SyncClassA(state) => Some(state),
            _ => None,
        })
        .expect("root mismatch must emit PhoneUp::SyncClassA");
    host_ws.apply(&HostUpdate::ClassADelta(phone_sync), 3_000_000);
    let covering_reply = Box::new(host_ws.synced.crdt.clone());
    gapped_phone.apply(&HostUpdate::ClassADelta(covering_reply), 3_000_000);

    assert_eq!(gapped_phone.synced.ui_state.get("p", "x"), Some(&json!(1)));
    assert_eq!(gapped_phone.synced.ui_state.get("p", "y"), Some(&json!(1)));
    assert!(gapped_phone.synced.closed.contains(&RunId(Arc::from("r1"))));
    assert_eq!(gapped_phone.synced.crdt, host_ws.synced.crdt);
}

/// Property-tests the real Class A `HeadlessWorkspace` send/apply/reconcile
/// path against an independent operation-history oracle across dependency
/// chains, duplicates, partial/reordered delivery, and `SyncClassA` / `Snapshot`
/// reconnects, verifying receiver-visible intermediate states as well as final
/// convergence.
#[hegel::test(test_cases = 120)]
fn class_a_causal_visibility_and_sec_recovery_against_history_oracle(
    tc: TestCase,
) {
    let host_id = ReplicaId::from_bytes([10; 16]);
    let phone_ordered_id = ReplicaId::from_bytes([20; 16]);
    let phone_gapped_id = ReplicaId::from_bytes([30; 16]);

    let mut host_clock = HlcClock::new(host_id);
    let mut host_ws = HeadlessWorkspace::new(host_id);
    let mut history: Vec<HistoryEntry> = Vec::new();

    let steps = tc.draw(gs::integers::<usize>().min_value(2).max_value(16));
    let mut wall_ns = 1_000_000u64;

    for step in 0..steps {
        wall_ns += tc.draw(gs::integers::<u64>().min_value(1).max_value(1_000));
        let hlc = host_clock.tick_wall(WallNanos::from_nanos(wall_ns));
        // Causal base: every previous op on this writer happened-before `step`.
        let deps: Vec<usize> = (0..step).collect();
        let (op, delta) = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                let key = format!("k{}", step % 5);
                let val = (step as i64) + 1;
                let d = host_ws.synced.crdt.set_ui(
                    "p",
                    &key,
                    Some(Value::from(val)),
                    host_id,
                    hlc,
                );
                (FieldOp::SetUi { key, val, hlc }, d)
            }
            1 => {
                let run = format!("r{}", step % 3);
                let closed = tc.draw(gs::booleans());
                let d = host_ws.synced.crdt.set_closed(
                    &RunId(Arc::from(run.as_str())),
                    closed,
                    host_id,
                    hlc,
                );
                (FieldOp::SetClosed { run, closed, hlc }, d)
            }
            _ => {
                let project = format!("proj{}", step % 3);
                let d =
                    host_ws.synced.crdt.hide_project(project.clone(), host_id);
                (FieldOp::HideProject { project }, d)
            }
        };
        history.push(HistoryEntry { op, deps, delta });
    }

    // Path 1: In-order delivery with arbitrary duplicates — EVERY intermediate
    // state MUST be causally closed and match the independent oracle!
    let mut ordered_phone = HeadlessWorkspace::new(phone_ordered_id);
    let mut ordered_delivered = BTreeSet::new();
    for (idx, entry) in history.iter().enumerate() {
        ordered_phone.apply(
            &HostUpdate::ClassADelta(Box::new(entry.delta.clone())),
            wall_ns,
        );
        if tc.draw(gs::booleans()) {
            // Duplicate delivery must be idempotent.
            ordered_phone.apply(
                &HostUpdate::ClassADelta(Box::new(entry.delta.clone())),
                wall_ns,
            );
        }
        ordered_delivered.insert(idx);
        assert!(
            is_causally_closed(&history, &ordered_delivered),
            "in-order delivery must maintain causal closure at every cut"
        );
        let oracle = eval_oracle(&history, &ordered_delivered);
        assert_workspace_matches_oracle(&ordered_phone, &oracle);
    }

    // Path 2: Partitioned / partial / reordered single-op delivery followed by
    // reconnect (`RootHeartbeat` -> `SyncClassA` covering reply or `Snapshot`).
    let mut gapped_phone = HeadlessWorkspace::new(phone_gapped_id);
    let mut gapped_delivered = BTreeSet::new();
    let mut delivery_order: Vec<usize> = (0..history.len())
        .filter(|_| tc.draw(gs::booleans()))
        .collect();
    // Reverse delivery order to force dependent `y` before predecessor `x`!
    delivery_order.reverse();

    for idx in delivery_order {
        gapped_phone.apply(
            &HostUpdate::ClassADelta(Box::new(history[idx].delta.clone())),
            wall_ns,
        );
        gapped_delivered.insert(idx);
        // Intermediate state under partial/reordered single-op delivery matches
        // the exact delivered subset (SEC), even when not causally closed.
        let oracle = eval_oracle(&history, &gapped_delivered);
        assert_workspace_matches_oracle(&gapped_phone, &oracle);
    }

    // Reconnect: either via `RootHeartbeat` -> `SyncClassA` covering reply OR
    // via `HostUpdate::Snapshot` (both are covering states).
    if tc.draw(gs::booleans()) {
        let host_root = host_ws.root_digest();
        let ups = gapped_phone.reconcile_heartbeat(1, &host_root);
        if let Some(phone_sync) = ups.into_iter().find_map(|up| match up {
            PhoneUp::SyncClassA(state) => Some(state),
            _ => None,
        }) {
            host_ws.apply(&HostUpdate::ClassADelta(phone_sync), wall_ns + 1);
            gapped_phone.apply(
                &HostUpdate::ClassADelta(Box::new(host_ws.synced.crdt.clone())),
                wall_ns + 1,
            );
        }
    } else {
        gapped_phone.apply(
            &HostUpdate::Snapshot(Box::new(host_ws.synced.clone())),
            wall_ns + 1,
        );
    }

    let all_ops: BTreeSet<usize> = (0..history.len()).collect();
    assert!(is_causally_closed(&history, &all_ops));
    let full_oracle = eval_oracle(&history, &all_ops);
    assert_workspace_matches_oracle(&gapped_phone, &full_oracle);
    assert_eq!(gapped_phone.synced.crdt, host_ws.synced.crdt);
}

use std::collections::{BTreeMap, BTreeSet};

use hegel::{TestCase, generators as gs};
use heiko_crdt::{
    AwSet,
    CausalLwwMap,
    Dot,
    DotContext,
    ExecutedIntents,
    Hash,
    HlcClock,
    JoinSemilattice as _,
    MerkleChunk,
    MerkleMap,
    MerkleVerifyError,
    NibblePrefix,
    NodeSummary,
    ReplicaId,
    RootDigest,
    ValueHashMismatch,
    VerifiedReconciler,
    ZERO_HASH,
    canonical,
    pack_merkle_puts,
    sync::reconcile_merkle_reply,
};
use serde_json::{Value, json};

/// `MerkleMap` root hash is 100% invariant to insertion, update, and deletion
/// order (canonical history-independent Radix-16 BLAKE3 tree).
#[hegel::test(test_cases = 250)]
fn merkle_map_is_order_independent(tc: TestCase) {
    let n = tc.draw(gs::integers::<usize>().max_value(30));
    let mut entries = BTreeMap::new();
    for i in 0..n {
        let k = format!("key-{}", tc.draw(gs::integers::<u8>().max_value(40)))
            .into_bytes();
        let v = format!("val-{i}").into_bytes();
        entries.insert(k, v);
    }
    let mut map_fwd = MerkleMap::new();
    for (k, v) in &entries {
        map_fwd.insert(k.clone(), v.clone());
    }
    let mut map_rev = MerkleMap::new();
    for (k, v) in entries.iter().rev() {
        map_rev.insert(k.clone(), v.clone());
    }
    assert_eq!(map_fwd.root(), map_rev.root());

    // Insert extra keys then delete them: branch collapse must restore exact root.
    let mut map_churn = map_fwd.clone();
    let extras: Vec<Vec<u8>> = (0..10)
        .map(|i| format!("temp-extra-{i}").into_bytes())
        .collect();
    for k in &extras {
        map_churn.insert(k.clone(), b"ephemeral".to_vec());
    }
    for k in extras.iter().rev() {
        map_churn.remove(k);
    }
    assert_eq!(
        map_churn.root(),
        map_fwd.root(),
        "branch path compression must restore canonical root after deletes"
    );
}

/// Reconciles `phone` against authoritative `host` via `reconcile_merkle_reply`,
/// returning `(rounds, keys_fetched, keys_deleted)`.
fn run_merkle_reconcile(
    host: &MerkleMap,
    phone: &mut MerkleMap,
) -> (usize, usize, usize) {
    if host.root() == phone.root() {
        return (0, 0, 0);
    }
    let mut probes = vec![NibblePrefix::root()];
    let mut rounds = 0;
    let mut fetched = 0;
    let mut deleted = 0;
    while !probes.is_empty() {
        rounds += 1;
        let answers: Vec<_> = probes
            .iter()
            .map(|p| (p.clone(), host.summarize(p)))
            .collect();
        let step = reconcile_merkle_reply(phone, &answers);
        deleted += step.deleted_keys.len();
        for key in step.fetch_keys {
            fetched += 1;
            let value = host
                .get(&key)
                .expect("host must hold every fetched key")
                .to_vec();
            phone.insert(key, value);
        }
        probes = step.next_probes;
        assert!(rounds < 128, "reconciliation did not terminate");
    }
    (rounds, fetched, deleted)
}

/// Interactive `MerkleMap` reconciliation converges any two maps to identical
/// roots and transfers strictly $O(k)$ leaves when only $k$ out of $N$ differ.
#[hegel::test(test_cases = 200)]
fn merkle_map_reconcile_converges_with_bounded_bandwidth(tc: TestCase) {
    let mut host = MerkleMap::new();
    let mut phone = MerkleMap::new();

    // Shared base of 80 keys.
    for i in 0..80u32 {
        let k = format!("run-{i:03}").into_bytes();
        let v = format!("state-{i}").into_bytes();
        host.insert(k.clone(), v.clone());
        phone.insert(k, v);
    }

    // Mutate, add, and delete up to 4 keys on host (and stale keys on phone).
    let mut expected_fetches = 0usize;
    let changes = tc.draw(gs::integers::<usize>().max_value(4));
    for c in 0..changes {
        let idx = tc.draw(gs::integers::<u32>().max_value(95));
        let k = format!("run-{idx:03}").into_bytes();
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                // Modify or insert on host
                let v = format!("changed-{c}-{idx}").into_bytes();
                if host.get(&k) != Some(v.as_slice()) {
                    host.insert(k, v);
                }
            }
            1 => {
                // Delete on host
                host.remove(&k);
            }
            _ => {
                // Stale key on phone
                phone
                    .insert(format!("stale-{c}").into_bytes(), b"old".to_vec());
            }
        }
    }
    for (k, v) in host.iter() {
        if phone.get(k) != Some(v) {
            expected_fetches += 1;
        }
    }

    let (rounds, fetched, _deleted) = run_merkle_reconcile(&host, &mut phone);
    assert_eq!(
        phone.root(),
        host.root(),
        "roots must match after reconcile"
    );
    assert_eq!(phone, host, "maps must match identically after reconcile");
    assert_eq!(
        fetched, expected_fetches,
        "must fetch ONLY the exact differing keys (zero wasted transfers)"
    );
    assert!(
        rounds <= 8,
        "radix-16 diff must finish in few rounds: {rounds}"
    );
}

// ---------------------------------------------------------------------------
// End-to-End Offline-First Host + 2 Phones Differential Hegel State Machine
// ---------------------------------------------------------------------------

#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
struct SharedCrdt {
    ui: CausalLwwMap<String, Value>,
    hidden_projects: AwSet<String>,
    closed: CausalLwwMap<String, bool>,
}

impl SharedCrdt {
    fn context(&self) -> DotContext {
        let mut ctx = self.ui.context().clone();
        ctx.join(self.hidden_projects.context());
        ctx.join(self.closed.context());
        ctx
    }

    fn join(&mut self, other: Self) {
        self.ui.join(other.ui);
        self.hidden_projects.join(other.hidden_projects);
        self.closed.join(other.closed);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct PendingIntents {
    replica: ReplicaId,
    next_counter: u64,
    pending: BTreeMap<Dot, String>,
}

impl PendingIntents {
    fn new(replica: ReplicaId) -> Self {
        Self {
            replica,
            next_counter: 1,
            pending: BTreeMap::new(),
        }
    }

    fn push(&mut self, payload: String) {
        let dot = Dot::new(self.replica, self.next_counter);
        self.next_counter += 1;
        self.pending.insert(dot, payload);
    }

    fn pending_for(&self, executed: &DotContext) -> Vec<(Dot, String)> {
        self.pending
            .iter()
            .filter(|(dot, _)| !executed.contains(**dot))
            .map(|(&dot, payload)| (dot, payload.clone()))
            .collect()
    }

    fn acknowledge(&mut self, executed: &DotContext) {
        self.pending.retain(|dot, _| !executed.contains(*dot));
    }

    fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct PersistedPhone {
    replica_id: ReplicaId,
    clock: HlcClock,
    crdt: SharedCrdt,
    intents: PendingIntents,
    executed_ack: DotContext,
    catalog: Vec<(Vec<u8>, Vec<u8>)>,
    runs: Vec<(Vec<u8>, Vec<u8>)>,
    views: Vec<(Vec<u8>, Vec<u8>)>,
}

struct PhoneNode {
    replica_id: ReplicaId,
    /// Pairing auth token (rotates on revoke/re-pair; `replica_id` stays!).
    token_epoch: u32,
    clock: HlcClock,
    wall_ms: u64,
    online: bool,
    crdt: SharedCrdt,
    intents: PendingIntents,
    executed_ack: DotContext,
    catalog: MerkleMap,
    runs: MerkleMap,
    views: MerkleMap,
}

impl PhoneNode {
    fn new(replica_id: ReplicaId) -> Self {
        Self {
            replica_id,
            token_epoch: 1,
            clock: HlcClock::new(replica_id),
            wall_ms: 1_000,
            online: true,
            crdt: SharedCrdt::default(),
            intents: PendingIntents::new(replica_id),
            executed_ack: DotContext::new(),
            catalog: MerkleMap::new(),
            runs: MerkleMap::new(),
            views: MerkleMap::new(),
        }
    }

    fn root_digest(&self) -> RootDigest {
        RootDigest {
            crdt_state: canonical::hash_value(&self.crdt).unwrap(),
            intents_ack: canonical::hash_value(&self.executed_ack).unwrap(),
            catalog: self.catalog.root(),
            runs: self.runs.root(),
            views: self.views.root(),
        }
    }

    /// Simulates Android killing the phone app and cold-starting from its
    /// canonical CBOR disk snapshot (`identity.cbor` + `replica.cbor`).
    fn restart_from_disk(&mut self) {
        let saved = PersistedPhone {
            replica_id: self.replica_id,
            clock: self.clock,
            crdt: self.crdt.clone(),
            intents: self.intents.clone(),
            executed_ack: self.executed_ack.clone(),
            catalog: self
                .catalog
                .iter()
                .map(|(k, v)| (k.to_vec(), v.to_vec()))
                .collect(),
            runs: self
                .runs
                .iter()
                .map(|(k, v)| (k.to_vec(), v.to_vec()))
                .collect(),
            views: self
                .views
                .iter()
                .map(|(k, v)| (k.to_vec(), v.to_vec()))
                .collect(),
        };
        let bytes = canonical::encode(&saved).unwrap();
        let loaded: PersistedPhone = canonical::decode(&bytes).unwrap();

        self.replica_id = loaded.replica_id;
        self.clock = loaded.clock;
        self.crdt = loaded.crdt;
        self.intents = loaded.intents;
        self.executed_ack = loaded.executed_ack;
        self.catalog = MerkleMap::new();
        for (k, v) in loaded.catalog {
            self.catalog.insert(k, v);
        }
        self.runs = MerkleMap::new();
        for (k, v) in loaded.runs {
            self.runs.insert(k, v);
        }
        self.views = MerkleMap::new();
        for (k, v) in loaded.views {
            self.views.insert(k, v);
        }
    }
}

struct OfflineCrdtSyncMachine {
    host_id: ReplicaId,
    host_clock: HlcClock,
    host_wall_ms: u64,
    host_crdt: SharedCrdt,
    host_executed: ExecutedIntents,
    host_catalog: MerkleMap,
    host_runs: MerkleMap,
    host_views: MerkleMap,
    phones: Vec<PhoneNode>,
    /// Ground-truth model of every intent pushed by any phone and every
    /// execution observed on the host (to assert exact once semantics!).
    submitted_intents: BTreeSet<String>,
    executed_log: Vec<String>,
    seq: u64,
}

impl OfflineCrdtSyncMachine {
    fn new() -> Self {
        let host_id = ReplicaId::from_bytes([10; 16]);
        let phones = vec![
            PhoneNode::new(ReplicaId::from_bytes([20; 16])),
            PhoneNode::new(ReplicaId::from_bytes([21; 16])),
        ];
        Self {
            host_id,
            host_clock: HlcClock::new(host_id),
            host_wall_ms: 1_000,
            host_crdt: SharedCrdt::default(),
            host_executed: ExecutedIntents::new(),
            host_catalog: MerkleMap::new(),
            host_runs: MerkleMap::new(),
            host_views: MerkleMap::new(),
            phones,
            submitted_intents: BTreeSet::new(),
            executed_log: Vec::new(),
            seq: 0,
        }
    }

    fn host_root(&self) -> RootDigest {
        RootDigest {
            crdt_state: canonical::hash_value(&self.host_crdt).unwrap(),
            intents_ack: canonical::hash_value(self.host_executed.context())
                .unwrap(),
            catalog: self.host_catalog.root(),
            runs: self.host_runs.root(),
            views: self.host_views.root(),
        }
    }

    fn sync_phone(&mut self, idx: usize) {
        if !self.phones[idx].online {
            return;
        }
        // Fast path: 32-byte root hash match AND zero pending intents = 0-byte no-op!
        if self.phones[idx].root_digest().root_hash()
            == self.host_root().root_hash()
            && self.phones[idx].intents.is_empty()
        {
            return;
        }

        // 1. Class A: Bidirectional CRDT exchange over canonical CBOR.
        let phone_wire = canonical::encode(&self.phones[idx].crdt).unwrap();
        let phone_rx: SharedCrdt = canonical::decode(&phone_wire).unwrap();

        let host_wire = canonical::encode(&self.host_crdt).unwrap();
        let host_rx: SharedCrdt = canonical::decode(&host_wire).unwrap();

        self.host_crdt.join(phone_rx);
        self.phones[idx].crdt.join(host_rx);

        // Advance HLC clocks on both sides from observed stamps.
        let phone_wall = self.phones[idx].wall_ms;
        for (_, (stamp, _)) in self
            .host_crdt
            .ui
            .inner
            .store
            .0
            .values()
            .flat_map(|f| f.iter())
        {
            self.phones[idx].clock.receive(*stamp, phone_wall);
            self.host_clock.receive(*stamp, self.host_wall_ms);
        }

        // 2. Class C: Drain pending intents with exactly-once host execution
        //    (even if delivered twice or after re-pairing!).
        let pending = self.phones[idx]
            .intents
            .pending_for(self.host_executed.context());
        for (dot, payload) in pending {
            if self.host_executed.take(dot) {
                self.executed_log.push(payload.clone());
                // Host side effect mutates Class B `runs`!
                self.host_runs.insert(
                    format!("effect-{payload}").into_bytes(),
                    canonical::encode(&payload).unwrap(),
                );
            }
        }
        self.phones[idx]
            .intents
            .acknowledge(self.host_executed.context());
        self.phones[idx].executed_ack = self.host_executed.context().clone();

        // 3. Class B: Interactive BLAKE3 Merkle reconciliation per domain!
        run_merkle_reconcile(&self.host_catalog, &mut self.phones[idx].catalog);
        run_merkle_reconcile(&self.host_runs, &mut self.phones[idx].runs);
        run_merkle_reconcile(&self.host_views, &mut self.phones[idx].views);
    }
}

#[hegel::state_machine]
impl OfflineCrdtSyncMachine {
    /// Device edits Class A shared CRDT state (online or offline).
    #[rule(weight = 5)]
    fn edit_shared_crdt(&mut self, tc: TestCase) {
        self.seq += 1;
        let who = tc.draw(gs::integers::<usize>().max_value(2)); // 0=host, 1..=2=phones
        let key = format!("k{}", tc.draw(gs::integers::<u8>().max_value(3)));
        let kind = tc.draw(gs::integers::<u8>().max_value(3));
        let val = json!({ "seq": self.seq });
        let bool_val = tc.draw(gs::booleans());

        if who == 0 {
            let stamp = self.host_clock.tick(self.host_wall_ms);
            match kind {
                0 => {
                    self.host_crdt.ui.set(key, val, self.host_id, stamp);
                }
                1 => {
                    self.host_crdt.ui.remove(&key);
                }
                2 => {
                    if bool_val {
                        self.host_crdt
                            .hidden_projects
                            .insert(key, self.host_id);
                    } else {
                        self.host_crdt.hidden_projects.remove(&key);
                    }
                }
                _ => {
                    self.host_crdt.closed.set(
                        key,
                        bool_val,
                        self.host_id,
                        stamp,
                    );
                }
            }
        } else {
            let p = &mut self.phones[who - 1];
            let stamp = p.clock.tick(p.wall_ms);
            match kind {
                0 => {
                    p.crdt.ui.set(key, val, p.replica_id, stamp);
                }
                1 => {
                    p.crdt.ui.remove(&key);
                }
                2 => {
                    if bool_val {
                        p.crdt.hidden_projects.insert(key, p.replica_id);
                    } else {
                        p.crdt.hidden_projects.remove(&key);
                    }
                }
                _ => {
                    p.crdt.closed.set(key, bool_val, p.replica_id, stamp);
                }
            }
        }
    }

    /// Host updates Class B host-derived state (runs, catalog, views).
    #[rule(weight = 4)]
    fn host_updates_derived_state(&mut self, tc: TestCase) {
        self.seq += 1;
        let key =
            format!("item-{}", tc.draw(gs::integers::<u8>().max_value(8)))
                .into_bytes();
        let val = canonical::encode(&json!({ "v": self.seq })).unwrap();
        let remove = tc.draw(gs::integers::<u8>().max_value(4)) == 0;
        let map = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => &mut self.host_catalog,
            1 => &mut self.host_runs,
            _ => &mut self.host_views,
        };
        if remove {
            map.remove(&key);
        } else {
            map.insert(key, val);
        }
    }

    /// Phone queues a Class C side-effecting intent (works offline!).
    #[rule(weight = 4)]
    fn phone_queues_intent(&mut self, tc: TestCase) {
        self.seq += 1;
        let idx = tc.draw(gs::integers::<usize>().max_value(1));
        let cmd = format!("say-p{idx}-{}", self.seq);
        self.phones[idx].intents.push(cmd.clone());
        self.submitted_intents.insert(cmd);
    }

    /// Adversarial wall-clock jump (forwards OR backwards!) on host or phone.
    #[rule(weight = 3)]
    fn wall_clock_jump(&mut self, tc: TestCase) {
        let delta =
            tc.draw(gs::integers::<i64>().min_value(-5000).max_value(5000));
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                self.host_wall_ms =
                    self.host_wall_ms.saturating_add_signed(delta);
            }
            1 => {
                self.phones[0].wall_ms =
                    self.phones[0].wall_ms.saturating_add_signed(delta);
            }
            _ => {
                self.phones[1].wall_ms =
                    self.phones[1].wall_ms.saturating_add_signed(delta);
            }
        }
    }

    /// Phone goes offline/online, restarts from disk (Android kill), or gets
    /// revoked and re-paired (rotating token while keeping `ReplicaId`).
    #[rule(weight = 3)]
    fn phone_lifecycle(&mut self, tc: TestCase) {
        let idx = tc.draw(gs::integers::<usize>().max_value(1));
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                self.phones[idx].online = !self.phones[idx].online;
            }
            1 => {
                self.phones[idx].restart_from_disk();
            }
            _ => {
                // Revoke & re-pair: new auth token, SAME `ReplicaId`!
                self.phones[idx].token_epoch += 1;
                // Re-send already-queued intents as if ack was lost before revoke!
                if self.phones[idx].online {
                    let dup = self.phones[idx].intents.pending.clone();
                    for (dot, payload) in dup {
                        if self.host_executed.take(dot) {
                            self.executed_log.push(payload.clone());
                            self.host_runs.insert(
                                format!("effect-{payload}").into_bytes(),
                                canonical::encode(&payload).unwrap(),
                            );
                        }
                    }
                }
            }
        }
    }

    /// Syncs one online phone with the host.
    #[rule(weight = 4)]
    fn sync_one(&mut self, tc: TestCase) {
        let idx = tc.draw(gs::integers::<usize>().max_value(1));
        self.sync_phone(idx);
    }

    /// Brings all phones online, syncs everyone twice until quiescent, and
    /// asserts cryptographic 32-byte BLAKE3 root convergence + exact once
    /// intent execution + zero lost edits.
    #[rule(weight = 2)]
    fn quiesce_and_verify_convergence(&mut self, _tc: TestCase) {
        for p in &mut self.phones {
            p.online = true;
        }
        // Two rounds ensure phone 0's edits reach host and then phone 1, and
        // vice versa.
        for _ in 0..2 {
            for idx in 0..self.phones.len() {
                self.sync_phone(idx);
            }
        }
        let host_root = self.host_root();
        for (idx, p) in self.phones.iter().enumerate() {
            assert_eq!(
                p.root_digest(),
                host_root,
                "phone {idx} 5-domain RootDigest diverged from host"
            );
            assert_eq!(
                p.root_digest().root_hash(),
                host_root.root_hash(),
                "phone {idx} 32B BLAKE3 root hash diverged from host"
            );
            assert_eq!(
                p.crdt, self.host_crdt,
                "phone {idx} Class A CRDT diverged"
            );
            assert_eq!(
                p.catalog, self.host_catalog,
                "phone {idx} catalog diverged"
            );
            assert_eq!(p.runs, self.host_runs, "phone {idx} runs diverged");
            assert_eq!(p.views, self.host_views, "phone {idx} views diverged");
            assert!(
                p.intents.is_empty(),
                "phone {idx} still has unacked intents"
            );
            assert_eq!(
                p.crdt.context(),
                self.host_crdt.context(),
                "phone {idx} DotContext diverged"
            );
        }
        // Exactly-once intent execution invariant!
        assert_eq!(
            self.executed_log.len(),
            self.submitted_intents.len(),
            "intent executed more than once or lost!"
        );
        assert_eq!(
            self.executed_log.iter().cloned().collect::<BTreeSet<_>>(),
            self.submitted_intents
        );
    }

    /// Always-on invariant: no intent is EVER executed twice, even mid-flight
    /// across revocations, restarts, and clock rollbacks.
    #[invariant(always_run)]
    fn intents_never_execute_twice(&self, _tc: TestCase) {
        let unique: BTreeSet<&String> = self.executed_log.iter().collect();
        assert_eq!(
            unique.len(),
            self.executed_log.len(),
            "duplicate intent execution detected: {:?}",
            self.executed_log
        );
    }
}

#[hegel::test(test_cases = 200)]
fn offline_first_host_and_phones_converge_by_blake3_root(tc: TestCase) {
    hegel::stateful::machine(OfflineCrdtSyncMachine::new())
        .steps(45)
        .run(tc);
}

// ---------------------------------------------------------------------------
// Issue #81: Value bytes stay bound to their committed BLAKE3 hash
// ---------------------------------------------------------------------------

#[test]
fn try_insert_hashed_rejects_mismatched_digest_without_mutating() {
    let mut map = MerkleMap::new();
    let key = b"doc-1".to_vec();
    let initial = b"one".to_vec();
    map.insert(key.clone(), initial.clone());
    let root_before = map.root();
    let initial_hash = map.get_hash(&key).unwrap();

    // Attempting to overwrite with different bytes under the old digest must fail.
    let err = map.try_insert_hashed(key.clone(), initial_hash, b"two".to_vec());
    assert_eq!(err, Err(ValueHashMismatch));
    assert_eq!(map.get(&key), Some(initial.as_slice()));
    assert_eq!(map.get_hash(&key), Some(initial_hash));
    assert_eq!(map.root(), root_before);

    // Attempting to insert a new key with a bogus digest must fail without adding it.
    let new_key = b"doc-2".to_vec();
    assert_eq!(
        map.try_insert_hashed(new_key.clone(), [0xab; 32], b"payload".to_vec()),
        Err(ValueHashMismatch)
    );
    assert_eq!(map.get(&new_key), None);
    assert_eq!(map.root(), root_before);

    // Matching digest succeeds and matches `insert`.
    let valid_bytes = b"two".to_vec();
    let valid_hash = *blake3::hash(&valid_bytes).as_bytes();
    map.try_insert_hashed(key.clone(), valid_hash, valid_bytes.clone())
        .unwrap();
    let mut oracle = MerkleMap::new();
    oracle.insert(key, valid_bytes);
    assert_eq!(map.root(), oracle.root());
    assert_eq!(map, oracle);
}

#[hegel::test(test_cases = 150)]
fn merkle_map_public_paths_always_bind_bytes_to_digest(tc: TestCase) {
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(40));
    let mut map = MerkleMap::new();
    let mut oracle = MerkleMap::new();

    for _ in 0..steps {
        let key = format!("k-{}", tc.draw(gs::integers::<u8>().max_value(12)))
            .into_bytes();
        let val =
            format!("v-{}", tc.draw(gs::integers::<u16>().max_value(500)))
                .into_bytes();
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => {
                map.insert(key.clone(), val.clone());
                oracle.insert(key, val);
            }
            1 => {
                let good_hash = *blake3::hash(&val).as_bytes();
                map.try_insert_hashed(key.clone(), good_hash, val.clone())
                    .unwrap();
                oracle.insert(key, val);
            }
            2 => {
                // Corrupt one bit of the hash: must fail without changing state.
                let mut bad_hash = *blake3::hash(&val).as_bytes();
                bad_hash[0] ^= 0x01;
                let before_root = map.root();
                let before_val = map.get(&key).map(|b| b.to_vec());
                assert_eq!(
                    map.try_insert_hashed(key.clone(), bad_hash, val),
                    Err(ValueHashMismatch)
                );
                assert_eq!(map.root(), before_root);
                assert_eq!(map.get(&key).map(|b| b.to_vec()), before_val);
            }
            _ => {
                map.remove(&key);
                oracle.remove(&key);
            }
        }
        assert_eq!(map.root(), oracle.root());
        for (k, v) in map.iter() {
            assert_eq!(
                map.get_hash(k),
                Some(*blake3::hash(v).as_bytes()),
                "stored hash must always equal blake3(bytes)"
            );
        }
    }

    // Round-trip through canonical CBOR sync representation preserves binding.
    let pairs: Vec<(Vec<u8>, Vec<u8>)> =
        map.iter().map(|(k, v)| (k.to_vec(), v.to_vec())).collect();
    let wire = canonical::encode(&pairs).unwrap();
    let decoded: Vec<(Vec<u8>, Vec<u8>)> = canonical::decode(&wire).unwrap();
    let mut rebuilt = MerkleMap::new();
    for (k, v) in decoded {
        rebuilt.insert(k, v);
    }
    assert_eq!(rebuilt.root(), map.root());
    assert_eq!(rebuilt, map);
}

// ---------------------------------------------------------------------------
// Issue #80: Independent slow Merkle trie oracle & frozen root vectors
// ---------------------------------------------------------------------------

fn oracle_domain_key() -> [u8; 32] {
    blake3::derive_key("heiko.crdt.v1.merkle.key", b"")
}

fn oracle_domain_leaf() -> [u8; 32] {
    blake3::derive_key("heiko.crdt.v1.merkle.leaf", b"")
}

fn oracle_domain_node() -> [u8; 32] {
    blake3::derive_key("heiko.crdt.v1.merkle.node", b"")
}

fn oracle_key_path(key: &[u8]) -> Hash {
    *blake3::keyed_hash(&oracle_domain_key(), key).as_bytes()
}

fn oracle_nibble(hash: &Hash, depth: usize) -> u8 {
    let b = hash[depth / 2];
    if depth.is_multiple_of(2) {
        b >> 4
    } else {
        b & 0x0f
    }
}

fn oracle_leaf_hash(path: &Hash, key: &[u8], value_hash: &Hash) -> Hash {
    let mut h = blake3::Hasher::new_keyed(&oracle_domain_leaf());
    h.update(path);
    h.update(&(key.len() as u64).to_be_bytes());
    h.update(key);
    h.update(value_hash);
    *h.finalize().as_bytes()
}

fn oracle_branch_hash(depth: usize, children: &[(u8, Hash)]) -> Hash {
    let mut h = blake3::Hasher::new_keyed(&oracle_domain_node());
    h.update(&(depth as u16).to_be_bytes());
    for &(nibble, child_hash) in children {
        h.update(&[nibble]);
        h.update(&child_hash);
    }
    *h.finalize().as_bytes()
}

/// Slow independent reference summary builder from a flat sorted byte map.
fn oracle_summarize(
    entries: &BTreeMap<Vec<u8>, Vec<u8>>,
    prefix: &NibblePrefix,
) -> NodeSummary {
    if prefix.0.len() > 64 || prefix.0.iter().any(|&n| n >= 16) {
        return NodeSummary::Empty;
    }
    let matching: Vec<(&[u8], &[u8], Hash)> = entries
        .iter()
        .filter_map(|(k, v)| {
            let p = oracle_key_path(k);
            let ok = prefix
                .0
                .iter()
                .enumerate()
                .all(|(d, &n)| oracle_nibble(&p, d) == n);
            ok.then_some((k.as_slice(), v.as_slice(), p))
        })
        .collect();
    oracle_summarize_slice(&matching, prefix.0.len())
}

fn oracle_summarize_slice(
    matching: &[(&[u8], &[u8], Hash)],
    depth: usize,
) -> NodeSummary {
    match matching.len() {
        0 => NodeSummary::Empty,
        1 => {
            let (key, val, path) = matching[0];
            let value_hash = *blake3::hash(val).as_bytes();
            let node_hash = oracle_leaf_hash(&path, key, &value_hash);
            NodeSummary::Leaf {
                path,
                key: key.to_vec(),
                value_hash,
                node_hash,
            }
        }
        _ => {
            let mut children = Vec::new();
            for nibble in 0u8..16 {
                let bucket: Vec<_> = matching
                    .iter()
                    .copied()
                    .filter(|(_, _, p)| oracle_nibble(p, depth) == nibble)
                    .collect();
                if !bucket.is_empty() {
                    let child_summary =
                        oracle_summarize_slice(&bucket, depth + 1);
                    let child_hash = match child_summary {
                        NodeSummary::Empty => ZERO_HASH,
                        NodeSummary::Leaf { node_hash, .. }
                        | NodeSummary::Branch { node_hash, .. } => node_hash,
                    };
                    children.push((nibble, child_hash));
                }
            }
            let node_hash = oracle_branch_hash(depth, &children);
            NodeSummary::Branch {
                node_hash,
                children,
            }
        }
    }
}

fn oracle_root(entries: &BTreeMap<Vec<u8>, Vec<u8>>) -> Hash {
    match oracle_summarize(entries, &NibblePrefix::root()) {
        NodeSummary::Empty => ZERO_HASH,
        NodeSummary::Leaf { node_hash, .. }
        | NodeSummary::Branch { node_hash, .. } => node_hash,
    }
}

/// Finds two distinct keys whose `oracle_key_path` shares at least `min_nibbles`
/// leading nibbles (deterministic search for shared-prefix branch chains).
fn find_shared_prefix_keys(min_nibbles: usize) -> (Vec<u8>, Vec<u8>) {
    let first = b"shared-base-0".to_vec();
    let p0 = oracle_key_path(&first);
    for i in 1u32..100_000 {
        let cand = format!("shared-cand-{i}").into_bytes();
        let p = oracle_key_path(&cand);
        if (0..min_nibbles)
            .all(|d| oracle_nibble(&p, d) == oracle_nibble(&p0, d))
        {
            return (first, cand);
        }
    }
    panic!("failed to find shared prefix keys of length {min_nibbles}");
}

#[test]
fn frozen_merkle_root_vectors_match_independent_oracle() {
    // 1. Empty map -> ZERO_HASH.
    let empty = MerkleMap::new();
    assert_eq!(empty.root(), ZERO_HASH);
    assert_eq!(empty.root(), oracle_root(&BTreeMap::new()));

    // 2. Single leaf.
    let mut single_entries = BTreeMap::new();
    single_entries.insert(b"alpha".to_vec(), b"value-alpha".to_vec());
    let mut single = MerkleMap::new();
    single.insert(b"alpha".to_vec(), b"value-alpha".to_vec());
    let expected_single = oracle_root(&single_entries);
    assert_eq!(single.root(), expected_single);
    assert_eq!(
        single.summarize(&NibblePrefix::root()),
        oracle_summarize(&single_entries, &NibblePrefix::root())
    );

    // 3. Single-child branch chain (2 keys sharing >= 2 leading nibbles).
    let (k1, k2) = find_shared_prefix_keys(2);
    let mut chain_entries = BTreeMap::new();
    chain_entries.insert(k1.clone(), b"v1".to_vec());
    chain_entries.insert(k2.clone(), b"v2".to_vec());
    let mut chain = MerkleMap::new();
    chain.insert(k1.clone(), b"v1".to_vec());
    chain.insert(k2.clone(), b"v2".to_vec());
    assert_eq!(chain.root(), oracle_root(&chain_entries));
    // Root must be a 1-child Branch at depth 0, and depth 1 must also be a Branch.
    let root_sum = chain.summarize(&NibblePrefix::root());
    assert_eq!(
        root_sum,
        oracle_summarize(&chain_entries, &NibblePrefix::root())
    );
    if let NodeSummary::Branch { children, .. } = root_sum {
        assert_eq!(
            children.len(),
            1,
            "shared 2-nibble prefix forms 1-child branch"
        );
        let n0 = children[0].0;
        let p1 = NibblePrefix(vec![n0]);
        assert_eq!(chain.summarize(&p1), oracle_summarize(&chain_entries, &p1));
    } else {
        panic!("expected Branch at root for 2 keys");
    }

    // 4. Divergence at depth 0 (two keys with different first nibbles).
    let p_k1 = oracle_key_path(&k1);
    let mut k_diff = b"diff-0".to_vec();
    for i in 0u32..1000 {
        let cand = format!("diff-{i}").into_bytes();
        if oracle_nibble(&oracle_key_path(&cand), 0) != oracle_nibble(&p_k1, 0)
        {
            k_diff = cand;
            break;
        }
    }
    let mut div_entries = BTreeMap::new();
    div_entries.insert(k1.clone(), b"v1".to_vec());
    div_entries.insert(k_diff.clone(), b"vd".to_vec());
    let mut div = MerkleMap::new();
    div.insert(k1, b"v1".to_vec());
    div.insert(k_diff, b"vd".to_vec());
    assert_eq!(div.root(), oracle_root(&div_entries));
    assert_eq!(
        div.summarize(&NibblePrefix::root()),
        oracle_summarize(&div_entries, &NibblePrefix::root())
    );
}

#[hegel::test(test_cases = 120)]
fn merkle_map_matches_independent_oracle_over_arbitrary_histories(
    tc: TestCase,
) {
    // Include pre-selected shared-prefix keys to stress multi-level branch chains.
    let (shared_a, shared_b) = find_shared_prefix_keys(2);
    let mut key_pool: Vec<Vec<u8>> = vec![shared_a, shared_b];
    for i in 0..14 {
        key_pool.push(format!("k-{i}").into_bytes());
    }

    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(35));
    let mut prod = MerkleMap::new();
    let mut flat: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();

    for step in 0..steps {
        let key = key_pool
            [tc.draw(gs::integers::<usize>().max_value(key_pool.len() - 1))]
        .clone();
        if tc.draw(gs::integers::<u8>().max_value(3)) == 0 {
            prod.remove(&key);
            flat.remove(&key);
        } else {
            let val = format!(
                "v-{step}-{}",
                tc.draw(gs::integers::<u16>().max_value(100))
            )
            .into_bytes();
            prod.insert(key.clone(), val.clone());
            flat.insert(key, val);
        }

        // 1. Root & exact iteration match.
        assert_eq!(prod.root(), oracle_root(&flat));
        let prod_items: BTreeMap<Vec<u8>, Vec<u8>> =
            prod.iter().map(|(k, v)| (k.to_vec(), v.to_vec())).collect();
        assert_eq!(prod_items, flat);

        // 2. Root summary and every child hash agrees with actual child summary.
        let root_p = NibblePrefix::root();
        let root_s = prod.summarize(&root_p);
        assert_eq!(root_s, oracle_summarize(&flat, &root_p));
        if let NodeSummary::Branch { children, .. } = root_s {
            for (nibble, expected_child_hash) in children {
                let cp = root_p.push(nibble);
                let cs = prod.summarize(&cp);
                assert_eq!(cs, oracle_summarize(&flat, &cp));
                let actual_hash = match cs {
                    NodeSummary::Empty => ZERO_HASH,
                    NodeSummary::Leaf { node_hash, .. }
                    | NodeSummary::Branch { node_hash, .. } => node_hash,
                };
                assert_eq!(actual_hash, expected_child_hash);
            }
        }
    }

    // 3. Query edge cases: below compressed leaf, max-depth 64-nibble prefix,
    //    and non-matching sibling prefixes.
    for k in flat.keys() {
        let path = oracle_key_path(k);
        let full_64: Vec<u8> =
            (0..64).map(|d| oracle_nibble(&path, d)).collect();
        let max_prefix = NibblePrefix(full_64.clone());
        assert_eq!(
            prod.summarize(&max_prefix),
            oracle_summarize(&flat, &max_prefix)
        );
        // Flip the last nibble -> nonmatching sibling at depth 64.
        let mut sibling_64 = full_64;
        sibling_64[63] ^= 1;
        let sib_prefix = NibblePrefix(sibling_64);
        assert_eq!(
            prod.summarize(&sib_prefix),
            oracle_summarize(&flat, &sib_prefix)
        );
        // Prefix of length 5 extending below a compressed leaf.
        let p5 =
            NibblePrefix((0..5).map(|d| oracle_nibble(&path, d)).collect());
        assert_eq!(prod.summarize(&p5), oracle_summarize(&flat, &p5));
    }
    // Empty/nonmatching single-nibble prefixes.
    for n in 0u8..16 {
        let p = NibblePrefix(vec![n]);
        assert_eq!(prod.summarize(&p), oracle_summarize(&flat, &p));
    }
}

#[hegel::test(test_cases = 150)]
fn verified_reconciler_matches_flat_map_diff_on_frozen_host(tc: TestCase) {
    let mut host_flat: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    let mut phone_flat: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();

    // Cover empty/nonempty, disjoint, overlapping, and shared-prefix keys.
    let (sa, sb) = find_shared_prefix_keys(2);
    let mut pool = vec![sa, sb];
    for i in 0..24 {
        pool.push(format!("key-{i:02}").into_bytes());
    }

    let host_n = tc.draw(gs::integers::<usize>().max_value(18));
    for _ in 0..host_n {
        let k = pool
            [tc.draw(gs::integers::<usize>().max_value(pool.len() - 1))]
        .clone();
        let v = format!("hv-{}", tc.draw(gs::integers::<u8>().max_value(8)))
            .into_bytes();
        host_flat.insert(k, v);
    }
    let phone_n = tc.draw(gs::integers::<usize>().max_value(18));
    for _ in 0..phone_n {
        let k = pool
            [tc.draw(gs::integers::<usize>().max_value(pool.len() - 1))]
        .clone();
        let v = format!("hv-{}", tc.draw(gs::integers::<u8>().max_value(8)))
            .into_bytes();
        phone_flat.insert(k, v);
    }

    let mut host = MerkleMap::new();
    for (k, v) in &host_flat {
        host.insert(k.clone(), v.clone());
    }
    let mut phone = MerkleMap::new();
    for (k, v) in &phone_flat {
        phone.insert(k.clone(), v.clone());
    }

    // Flat-map diff oracle: exact expected fetches and deletions.
    let expected_fetches: BTreeSet<Vec<u8>> = host_flat
        .iter()
        .filter(|(k, v)| phone_flat.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect();
    let expected_deletes: BTreeSet<Vec<u8>> = phone_flat
        .keys()
        .filter(|k| !host_flat.contains_key(*k))
        .cloned()
        .collect();

    let mut reconciler = VerifiedReconciler::new(phone.clone(), host.root());
    let mut probes = reconciler.initial_probes();
    let mut actual_fetches = BTreeSet::new();
    let mut actual_deletes = BTreeSet::new();
    let mut rounds = 0usize;

    while !probes.is_empty() {
        rounds += 1;
        assert!(rounds <= 65, "reconciliation must terminate");
        let mut answers: Vec<_> = probes
            .iter()
            .map(|p| (p.clone(), host.summarize(p)))
            .collect();
        if tc.draw(gs::booleans()) {
            answers.reverse();
        }
        let step = reconciler.apply_reply(&answers).unwrap();
        // Valid duplicate reply must be an idempotent no-op.
        if tc.draw(gs::booleans()) {
            let dup = reconciler.apply_reply(&answers).unwrap();
            assert!(dup.next_probes.is_empty());
            assert!(dup.fetch_keys.is_empty());
            assert!(dup.deleted_keys.is_empty());
        }
        actual_deletes.extend(step.deleted_keys);
        if !step.fetch_keys.is_empty() {
            actual_fetches.extend(step.fetch_keys.iter().cloned());
            let entries: Vec<_> = step
                .fetch_keys
                .iter()
                .map(|k| (k.clone(), host.get(k).unwrap().to_vec()))
                .collect();
            reconciler.apply_put(&entries, &[], &[]).unwrap();
            // Duplicate valid put is also an idempotent no-op.
            if tc.draw(gs::booleans()) {
                reconciler.apply_put(&entries, &[], &[]).unwrap();
            }
        }
        probes = step.next_probes;
    }

    let converged = reconciler.finish().unwrap();
    assert_eq!(converged.root(), host.root());
    assert_eq!(converged, host);
    assert_eq!(actual_fetches, expected_fetches);
    assert_eq!(actual_deletes, expected_deletes);
}

// ---------------------------------------------------------------------------
// Issue #79: Root-to-bytes verification & non-destructive rejection
// ---------------------------------------------------------------------------

#[test]
fn verified_reconciler_rejects_forged_empty_and_mismatched_put_nondestructively()
 {
    let mut host = MerkleMap::new();
    host.insert(b"k1".to_vec(), b"host-v1".to_vec());
    host.insert(b"k2".to_vec(), b"host-v2".to_vec());

    let mut local = MerkleMap::new();
    local.insert(b"k1".to_vec(), b"local-v1".to_vec());
    local.insert(b"keep".to_vec(), b"important".to_vec());

    let mut rec = VerifiedReconciler::new(local.clone(), host.root());
    let staged_before = rec.staged().clone();

    // Forged Empty at root must be rejected without pruning local keys!
    let err = rec.apply_reply(&[(NibblePrefix::root(), NodeSummary::Empty)]);
    assert!(err.is_err());
    assert_eq!(rec.staged(), &staged_before);

    // Valid root branch reply succeeds, then forged Leaf value_bytes in put fails.
    let root_ans =
        vec![(NibblePrefix::root(), host.summarize(&NibblePrefix::root()))];
    let step = rec.apply_reply(&root_ans).unwrap();
    assert!(!step.next_probes.is_empty());

    // Drive until we have a fetch_key, then send tampered bytes.
    let mut probes = step.next_probes;
    let mut fetch_keys = Vec::new();
    while !probes.is_empty() && fetch_keys.is_empty() {
        let ans: Vec<_> = probes
            .iter()
            .map(|p| (p.clone(), host.summarize(p)))
            .collect();
        let s = rec.apply_reply(&ans).unwrap();
        fetch_keys.extend(s.fetch_keys);
        probes = s.next_probes;
    }
    assert!(!fetch_keys.is_empty());
    let staged_before_put = rec.staged().clone();
    let bad_put = vec![(fetch_keys[0].clone(), b"tampered-bytes".to_vec())];
    assert_eq!(
        rec.apply_put(&bad_put, &[], &[]),
        Err(MerkleVerifyError::ValueHashMismatch)
    );
    assert_eq!(rec.staged(), &staged_before_put);

    // Unexpected key in put is rejected.
    assert_eq!(
        rec.apply_put(&[(b"unrequested".to_vec(), b"x".to_vec())], &[], &[]),
        Err(MerkleVerifyError::UnexpectedKey)
    );
    // Unexpected deletion in put is rejected.
    assert_eq!(
        rec.apply_put(&[], &[], &[fetch_keys[0].clone()]),
        Err(MerkleVerifyError::UnexpectedDeletion)
    );
}

#[hegel::test(test_cases = 120)]
fn verified_reconciler_rejects_one_field_corruptions_nondestructively(
    tc: TestCase,
) {
    let mut host = MerkleMap::new();
    let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(10));
    for i in 0..n {
        host.insert(
            format!("hk-{i}").into_bytes(),
            format!("hv-{i}").into_bytes(),
        );
    }
    let mut local = MerkleMap::new();
    local.insert(b"local-only".to_vec(), b"stay".to_vec());

    let mut rec = VerifiedReconciler::new(local.clone(), host.root());
    let root_p = NibblePrefix::root();
    let valid_root = host.summarize(&root_p);
    let snapshot = rec.staged().clone();

    let corrupted = match valid_root.clone() {
        NodeSummary::Empty => return,
        NodeSummary::Leaf {
            mut path,
            mut key,
            mut value_hash,
            mut node_hash,
        } => {
            match tc.draw(gs::integers::<u8>().max_value(4)) {
                0 => path[0] ^= 1,
                1 => key.push(0xff),
                2 => value_hash[0] ^= 1,
                3 => node_hash[0] ^= 1,
                _ => {
                    // Wrong summary variant (Empty for non-zero root).
                    let err = rec.apply_reply(&[(root_p, NodeSummary::Empty)]);
                    assert!(err.is_err());
                    assert_eq!(rec.staged(), &snapshot);
                    return;
                }
            }
            NodeSummary::Leaf {
                path,
                key,
                value_hash,
                node_hash,
            }
        }
        NodeSummary::Branch {
            mut node_hash,
            mut children,
        } => {
            match tc.draw(gs::integers::<u8>().max_value(5)) {
                0 => node_hash[0] ^= 1,
                1 => children[0].1[0] ^= 1,
                2 => children[0].1 = ZERO_HASH,
                3 => {
                    // Duplicate child slot.
                    let first = children[0];
                    children.push(first);
                }
                4 => {
                    // Out-of-range nibble.
                    children[0].0 = 16;
                }
                _ => {
                    // Empty children list.
                    children.clear();
                }
            }
            NodeSummary::Branch {
                node_hash,
                children,
            }
        }
    };

    assert!(
        rec.apply_reply(&[(root_p.clone(), corrupted)]).is_err(),
        "corrupted summary must be rejected"
    );
    assert_eq!(
        rec.staged(),
        &snapshot,
        "failed verification must not mutate staged state"
    );

    // Unexpected prefix must also be rejected without mutating staged state.
    assert_eq!(
        rec.apply_reply(&[(NibblePrefix(vec![0, 1, 2]), valid_root.clone())]),
        Err(MerkleVerifyError::UnexpectedPrefix)
    );
    assert_eq!(rec.staged(), &snapshot);

    // Duplicate prefix within the same reply batch must be rejected.
    assert_eq!(
        rec.apply_reply(&[
            (root_p.clone(), valid_root.clone()),
            (root_p, valid_root),
        ]),
        Err(MerkleVerifyError::DuplicatePrefix)
    );
    assert_eq!(rec.staged(), &snapshot);
}

// ---------------------------------------------------------------------------
// Issue #83: Bounded pack_merkle_puts & chunked reassembly verification
// ---------------------------------------------------------------------------

#[hegel::test(test_cases = 100)]
fn pack_merkle_puts_caps_frame_bytes_and_reassembles_out_of_order(
    tc: TestCase,
) {
    let budget = tc.draw(gs::integers::<usize>().min_value(160).max_value(600));
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
    let mut host = MerkleMap::new();
    let mut keys = Vec::new();
    for i in 0..count {
        let k = format!("blob-{i}").into_bytes();
        let len = tc.draw(gs::integers::<usize>().min_value(0).max_value(1400));
        let v: Vec<u8> =
            (0..len).map(|j| ((i * 31 + j * 7) & 0xff) as u8).collect();
        host.insert(k.clone(), v);
        keys.push(k);
    }

    let mut rec = VerifiedReconciler::new(MerkleMap::new(), host.root());
    let mut probes = rec.initial_probes();
    let mut to_fetch = Vec::new();
    while !probes.is_empty() {
        let ans: Vec<_> = probes
            .iter()
            .map(|p| (p.clone(), host.summarize(p)))
            .collect();
        let step = rec.apply_reply(&ans).unwrap();
        to_fetch.extend(step.fetch_keys);
        probes = step.next_probes;
    }

    let raw_entries: Vec<(Vec<u8>, Vec<u8>)> = to_fetch
        .iter()
        .map(|k| (k.clone(), host.get(k).unwrap().to_vec()))
        .collect();

    let measure = |entries: &[(Vec<u8>, Vec<u8>)], chunks: &[MerkleChunk]| {
        canonical::encode_wire(&(entries, chunks))
            .expect("wire frame encodes")
            .len()
    };

    let mut batches = pack_merkle_puts(raw_entries, budget, measure);
    for batch in &batches {
        let wire_len = measure(&batch.entries, &batch.chunks);
        assert!(
            wire_len <= budget,
            "encoded batch {wire_len} exceeded budget {budget}"
        );
    }

    // Reorder and duplicate batches before delivering to VerifiedReconciler.
    if tc.draw(gs::booleans()) {
        batches.reverse();
    }
    for batch in &batches {
        rec.apply_put(&batch.entries, &batch.chunks, &[]).unwrap();
        if tc.draw(gs::booleans()) {
            // Duplicate delivery must be an idempotent no-op.
            rec.apply_put(&batch.entries, &batch.chunks, &[]).unwrap();
        }
    }

    let converged = rec.finish().unwrap();
    assert_eq!(converged.root(), host.root());
    assert_eq!(converged, host);
}

use std::collections::{BTreeMap, BTreeSet};

use hegel::{TestCase, generators as gs};
use serde_json::{Value, json};
use heiko_crdt::{
    AwSet,
    BlobTree,
    CausalLwwMap,
    DotContext,
    ExecutedIntents,
    HlcClock,
    IntentLog,
    JoinSemilattice as _,
    LwwReg,
    MerkleMap,
    NibblePrefix,
    ReplicaId,
    RootDigest,
    SequenceTree,
    canonical,
    merkle::SeqRange,
    sync::{
        hash_crdt_state,
        hash_executed_intents,
        reconcile_merkle_reply,
    },
};

/// `BlobTree` (`blake3::hazmat`) matches `blake3::hash(bytes)` bit for bit
/// across arbitrary lengths (0..=12 KiB) and in-place chunk updates, and
/// rejects corrupted chunks via `verify_chunk`.
#[hegel::test(test_cases = 200)]
fn blob_tree_matches_standard_blake3_bit_for_bit(tc: TestCase) {
    let len = tc.draw(gs::integers::<usize>().max_value(12_000));
    let seed = tc.draw(gs::integers::<u8>());
    let mut data: Vec<u8> =
        (0..len).map(|i| seed.wrapping_add((i % 251) as u8)).collect();

    let mut tree = BlobTree::from_bytes(&data);
    assert_eq!(tree.root(), *blake3::hash(&data).as_bytes());
    assert_eq!(tree.to_bytes(), data);

    // Mutate one chunk in place and verify root still matches `blake3::hash`.
    if tree.chunk_count() > 0 {
        let idx = tc.draw(gs::integers::<usize>().max_value(tree.chunk_count() - 1));
        let mut replacement = tree.chunk(idx).unwrap().to_vec();
        if !replacement.is_empty() {
            replacement[0] ^= 0xff;
            let start = idx * blake3::CHUNK_LEN;
            data[start..start + replacement.len()].copy_from_slice(&replacement);
            tree.set_chunk(idx, replacement.clone());
            assert_eq!(tree.root(), *blake3::hash(&data).as_bytes());

            // Verify chunk authentication passes for true bytes and fails for tampered.
            let expected_cv = if tree.chunk_count() == 1 {
                // Single-chunk tree has no non-root CV; test chunk_cv via 2+ chunk check.
                return;
            } else {
                tree.range_cv(idx, idx + 1)
            };
            assert!(BlobTree::verify_chunk(idx, &replacement, &expected_cv));
            replacement[0] ^= 0x01;
            assert!(!BlobTree::verify_chunk(idx, &replacement, &expected_cv));
        }
    }
}

/// `SequenceTree` (`blake3::hazmat::merge_subtrees`) produces identical root
/// hashes whether built incrementally (push/set/truncate) or from scratch, and
/// binary-tree range diffing isolates strictly the changed indices.
#[hegel::test(test_cases = 200)]
fn sequence_tree_incremental_and_range_diff(tc: TestCase) {
    let mut seq = SequenceTree::new();
    let mut raw: Vec<Vec<u8>> = Vec::new();
    let ops = tc.draw(gs::integers::<usize>().min_value(1).max_value(40));
    for step in 0..ops {
        let payload = format!("item-{step}").into_bytes();
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                seq.push(payload.clone());
                raw.push(payload);
            }
            1 if !raw.is_empty() => {
                let idx = tc.draw(gs::integers::<usize>().max_value(raw.len() - 1));
                seq.set(idx, payload.clone());
                raw[idx] = payload;
            }
            _ if !raw.is_empty() => {
                let new_len = tc.draw(gs::integers::<usize>().max_value(raw.len()));
                seq.truncate(new_len);
                raw.truncate(new_len);
            }
            _ => {}
        }
    }

    let mut fresh = SequenceTree::new();
    for item in &raw {
        fresh.push(item.clone());
    }
    assert_eq!(seq.root(), fresh.root(), "incremental root must match fresh build");

    // Mutate up to 2 indices in `host` and verify binary-tree diff finds them.
    let mut host = seq.clone();
    let mut expected_diff = BTreeSet::new();
    if !host.is_empty() {
        for _ in 0..2 {
            let idx = tc.draw(gs::integers::<usize>().max_value(host.len() - 1));
            let mutated = format!("mutated-{idx}").into_bytes();
            if host.get(idx) != Some(mutated.as_slice()) {
                host.set(idx, mutated);
                expected_diff.insert(idx);
            }
        }
    }
    let mut found = BTreeSet::new();
    if host.root() != seq.root() && !host.is_empty() {
        let mut stack = vec![SeqRange {
            start: 0,
            end: host.len(),
        }];
        while let Some(range) = stack.pop() {
            if host.range_hash(range) == seq.range_hash(range) {
                continue;
            }
            match host.summarize(range) {
                heiko_crdt::merkle::SeqSummary::Empty => {}
                heiko_crdt::merkle::SeqSummary::Leaf { index, .. } => {
                    found.insert(index);
                }
                heiko_crdt::merkle::SeqSummary::Split { left, right, .. } => {
                    if seq.range_hash(left.0) != left.1 {
                        stack.push(left.0);
                    }
                    if seq.range_hash(right.0) != right.1 {
                        stack.push(right.0);
                    }
                }
            }
        }
    }
    assert_eq!(found, expected_diff);
}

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
                phone.insert(format!("stale-{c}").into_bytes(), b"old".to_vec());
            }
        }
    }
    for (k, v) in host.iter() {
        if phone.get(k) != Some(v) {
            expected_fetches += 1;
        }
    }

    let (rounds, fetched, _deleted) = run_merkle_reconcile(&host, &mut phone);
    assert_eq!(phone.root(), host.root(), "roots must match after reconcile");
    assert_eq!(phone, host, "maps must match identically after reconcile");
    assert_eq!(
        fetched, expected_fetches,
        "must fetch ONLY the exact differing keys (zero wasted transfers)"
    );
    assert!(rounds <= 8, "radix-16 diff must finish in few rounds: {rounds}");
}

// ---------------------------------------------------------------------------
// End-to-End Offline-First Host + 2 Phones Differential Hegel State Machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct SharedCrdt {
    ui: CausalLwwMap<String, Value>,
    hidden_repos: AwSet<String>,
    closed: BTreeMap<String, LwwReg<bool>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct SharedCrdtDelta {
    ui: heiko_crdt::types::CausalLwwMapDelta<String, Value>,
    hidden_repos: heiko_crdt::types::AwSetDelta<String>,
    closed: BTreeMap<String, LwwReg<bool>>,
}

impl SharedCrdt {
    fn context(&self) -> DotContext {
        let mut ctx = self.ui.context().clone();
        ctx.join(self.hidden_repos.context());
        ctx
    }

    fn delta_since(&self, remote_ui: &DotContext, remote_repos: &DotContext) -> SharedCrdtDelta {
        SharedCrdtDelta {
            ui: self.ui.delta_since(remote_ui),
            hidden_repos: self.hidden_repos.delta_since(remote_repos),
            closed: self.closed.clone(),
        }
    }

    fn join_delta(&mut self, delta: SharedCrdtDelta) {
        self.ui.join_delta(delta.ui);
        self.hidden_repos.join_delta(delta.hidden_repos);
        for (k, reg) in delta.closed {
            self.closed
                .entry(k)
                .and_modify(|cur| cur.join(reg.clone()))
                .or_insert(reg);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct PersistedPhone {
    replica_id: ReplicaId,
    clock: HlcClock,
    crdt: SharedCrdt,
    intents: IntentLog<String>,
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
    intents: IntentLog<String>,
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
            intents: IntentLog::new(replica_id),
            executed_ack: DotContext::new(),
            catalog: MerkleMap::new(),
            runs: MerkleMap::new(),
            views: MerkleMap::new(),
        }
    }

    fn root_digest(&self) -> RootDigest {
        RootDigest {
            crdt_state: hash_crdt_state(&self.crdt),
            intents_ack: hash_crdt_state(&self.executed_ack),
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
            catalog: self.catalog.iter().map(|(k, v)| (k.to_vec(), v.to_vec())).collect(),
            runs: self.runs.iter().map(|(k, v)| (k.to_vec(), v.to_vec())).collect(),
            views: self.views.iter().map(|(k, v)| (k.to_vec(), v.to_vec())).collect(),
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
            crdt_state: hash_crdt_state(&self.host_crdt),
            intents_ack: hash_executed_intents(&self.host_executed),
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

        // 1. Class A: Bidirectional optimal δ-CRDT exchange over canonical CBOR.
        let phone_delta = self.phones[idx].crdt.delta_since(
            self.host_crdt.ui.context(),
            self.host_crdt.hidden_repos.context(),
        );
        let phone_delta_wire = canonical::encode(&phone_delta).unwrap();
        let phone_delta_rx: SharedCrdtDelta =
            canonical::decode(&phone_delta_wire).unwrap();

        let host_delta = self.host_crdt.delta_since(
            self.phones[idx].crdt.ui.context(),
            self.phones[idx].crdt.hidden_repos.context(),
        );
        let host_delta_wire = canonical::encode(&host_delta).unwrap();
        let host_delta_rx: SharedCrdtDelta =
            canonical::decode(&host_delta_wire).unwrap();

        self.host_crdt.join_delta(phone_delta_rx);
        self.phones[idx].crdt.join_delta(host_delta_rx);

        // Advance HLC clocks on both sides from observed stamps.
        let phone_wall = self.phones[idx].wall_ms;
        for (_, (stamp, _)) in
            self.host_crdt.ui.inner.store.0.values().flat_map(|f| f.iter())
        {
            self.phones[idx].clock.receive(*stamp, phone_wall);
            self.host_clock.receive(*stamp, self.host_wall_ms);
        }

        // 2. Class C: Drain pending intents with exactly-once host execution
        //    (even if delivered twice or after re-pairing!).
        let pending = self.phones[idx]
            .intents
            .pending_for(self.host_executed.context());
        for entry in pending {
            if self.host_executed.take(entry.dot) {
                self.executed_log.push(entry.payload.clone());
                // Host side effect mutates Class B `runs`!
                self.host_runs.insert(
                    format!("effect-{}", entry.payload).into_bytes(),
                    canonical::encode(&entry.payload).unwrap(),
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
                        self.host_crdt.hidden_repos.insert(key, self.host_id);
                    } else {
                        self.host_crdt.hidden_repos.remove(&key);
                    }
                }
                _ => {
                    self.host_crdt
                        .closed
                        .entry(key)
                        .and_modify(|r| {
                            r.set(bool_val, stamp);
                        })
                        .or_insert_with(|| LwwReg::new(bool_val, stamp));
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
                        p.crdt.hidden_repos.insert(key, p.replica_id);
                    } else {
                        p.crdt.hidden_repos.remove(&key);
                    }
                }
                _ => {
                    p.crdt
                        .closed
                        .entry(key)
                        .and_modify(|r| {
                            r.set(bool_val, stamp);
                        })
                        .or_insert_with(|| LwwReg::new(bool_val, stamp));
                }
            }
        }
    }

    /// Host updates Class B host-derived state (runs, catalog, views).
    #[rule(weight = 4)]
    fn host_updates_derived_state(&mut self, tc: TestCase) {
        self.seq += 1;
        let key = format!("item-{}", tc.draw(gs::integers::<u8>().max_value(8)))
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
        let delta = tc.draw(gs::integers::<i64>().min_value(-5000).max_value(5000));
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                self.host_wall_ms = self.host_wall_ms.saturating_add_signed(delta);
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
            assert_eq!(p.crdt, self.host_crdt, "phone {idx} Class A CRDT diverged");
            assert_eq!(p.catalog, self.host_catalog, "phone {idx} catalog diverged");
            assert_eq!(p.runs, self.host_runs, "phone {idx} runs diverged");
            assert_eq!(p.views, self.host_views, "phone {idx} views diverged");
            assert!(p.intents.is_empty(), "phone {idx} still has unacked intents");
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

#[hegel::test(test_cases = 200)]
fn sequence_tree_reconciliation_fetches_strictly_changed_items(tc: TestCase) {
    use heiko_crdt::{
        merkle::{SeqRange, SequenceTree},
        sync::reconcile_seq_summary,
    };

    let base_len = tc.draw(gs::integers::<usize>().max_value(40));
    let mut host = SequenceTree::new();
    let mut phone = SequenceTree::new();
    for i in 0..base_len {
        let item = format!("item-{i}").into_bytes();
        host.push(item.clone());
        phone.push(item);
    }

    // Mutate some existing indices in place, append new items, or truncate.
    let mut expected_fetches = BTreeSet::new();
    let edits = tc.draw(gs::integers::<usize>().max_value(6));
    for e in 0..edits {
        if host.is_empty() {
            break;
        }
        let idx = tc.draw(gs::integers::<usize>().max_value(host.len() - 1));
        host.set(idx, format!("edited-{idx}-{e}").into_bytes());
        expected_fetches.insert(idx);
    }
    let appends = tc.draw(gs::integers::<usize>().max_value(16));
    for a in 0..appends {
        let idx = host.push(format!("appended-{a}").into_bytes());
        expected_fetches.insert(idx);
    }
    if !host.is_empty() && tc.draw(gs::weighted_booleans(0.2)) {
        let new_len = tc.draw(gs::integers::<usize>().max_value(host.len()));
        host.truncate(new_len);
        expected_fetches.retain(|&idx| idx < new_len);
    }

    let mut fetched = BTreeSet::new();
    if host.is_empty() {
        phone.truncate(0);
    } else {
        let mut ranges = vec![SeqRange {
            start: 0,
            end: host.len(),
        }];
        while !ranges.is_empty() {
            let summaries: Vec<_> =
                ranges.iter().map(|&r| host.summarize(r)).collect();
            let step = reconcile_seq_summary(&phone, host.len(), &summaries);
            if let Some(len) = step.truncate_to {
                phone.truncate(len);
            }
            for idx in step.fetch_indices {
                assert!(
                    fetched.insert(idx),
                    "index {idx} fetched more than once"
                );
            }
            ranges = step.next_ranges;
        }
        if phone.len() > host.len() {
            phone.truncate(host.len());
        }
        // Apply fetched items in ascending order (preserving push order).
        for &idx in &fetched {
            let payload = host.get(idx).unwrap().to_vec();
            phone.set(idx, payload);
        }
    }

    assert_eq!(phone.root(), host.root(), "SequenceTree roots must converge");
    assert_eq!(phone, host, "SequenceTree contents must be identical");
    assert_eq!(
        fetched, expected_fetches,
        "must fetch strictly the changed/appended indices"
    );
}

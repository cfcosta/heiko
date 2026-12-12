//! Stateless anti-entropy synchronization protocol (`heiko-remote` v4) built
//! on canonical CBOR, optimal $\delta$-CRDT deltas, exactly-once intents, and
//! interactive BLAKE3 Merkle reconciliation (ADR 0072).
//!
//! No sockets, no UI toolkit, no Tokio — pure state transitions that `heiko-remote`
//! drives over TLS WebSockets and Hegel models drive directly in process.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    canonical::{Hash, bytes as cbor_bytes},
    merkle::{MerkleMap, NibblePrefix, NodeSummary, SummaryVerifyError},
};

/// Default byte budget for a single encoded `MerklePut` wire frame (256 KiB,
/// well below `heiko-remote`'s 16 MiB WebSocket frame limit).
pub const DEFAULT_MERKLE_PUT_BUDGET: usize = 256 * 1024;

/// A single byte-range chunk of an oversize Merkle leaf value.
///
/// Reassembled by [`VerifiedReconciler`] in any order (tolerating duplicate
/// deliveries and final partial chunks) and verified against the leaf's
/// BLAKE3 `value_hash` before entering the staged [`MerkleMap`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MerkleChunk {
    #[serde(with = "cbor_bytes::vec")]
    pub key: Vec<u8>,
    pub offset: u64,
    pub total_len: u64,
    #[serde(with = "cbor_bytes::vec")]
    pub data: Vec<u8>,
}

/// One bounded `MerklePut` payload produced by [`pack_merkle_puts`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MerklePutBatch {
    pub entries: Vec<(Vec<u8>, Vec<u8>)>,
    pub chunks: Vec<MerkleChunk>,
}

/// Errors returned when verifying Merkle replies, puts, or chunks against a
/// pinned target root.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MerkleVerifyError {
    #[error("invalid node summary at prefix: {0}")]
    InvalidSummary(#[from] SummaryVerifyError),
    #[error("reply contained unexpected prefix that was not requested")]
    UnexpectedPrefix,
    #[error("reply contained duplicate prefix in the same batch")]
    DuplicatePrefix,
    #[error("duplicate reply conflicted with previously verified summary")]
    ConflictingDuplicateReply,
    #[error("put contained unexpected key that was not requested")]
    UnexpectedKey,
    #[error("put value bytes did not match verified leaf value_hash")]
    ValueHashMismatch,
    #[error("put attempted to delete a key committed in the pinned root")]
    UnexpectedDeletion,
    #[error("chunk offset/length out of bounds")]
    ChunkOutOfBounds,
    #[error("chunk conflicted with previously received bytes or total_len")]
    ChunkConflict,
    #[error("reconciled map root did not match pinned target root")]
    RootMismatch,
}

/// Wire protocol version for binary canonical-CBOR + delta-CRDT + Merkle sync.
pub const PROTOCOL_VERSION: u32 = 4;

/// Which Class B host-derived [`MerkleMap`] domain a probe targets.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
pub enum Domain {
    Catalog,
    Runs,
    Views,
}

/// Output of one phone-side step handling a host `MerkleReply`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReconcileStep {
    /// Deeper prefixes to probe on the host (only mismatched branches).
    pub next_probes: Vec<NibblePrefix>,
    /// Specific keys whose canonical values must be fetched from the host.
    pub fetch_keys: Vec<Vec<u8>>,
    /// Keys removed locally because the authoritative host no longer has them.
    pub deleted_keys: Vec<Vec<u8>>,
}

/// Compares a phone's local `MerkleMap` against a host's `MerkleReply` batch,
/// pruning deleted local subtrees and emitting strictly the next mismatched
/// prefixes (`next_probes`) and leaf keys (`fetch_keys`).
///
/// Repeating this step from `[NibblePrefix::root()]` until `next_probes` and
/// `fetch_keys` are empty converges `phone_map` to `host_map` in
/// $O(k \log_{16} N)$ work where $k$ is the number of differing entries.
pub fn reconcile_merkle_reply(
    phone_map: &mut MerkleMap,
    answers: &[(NibblePrefix, NodeSummary)],
) -> ReconcileStep {
    let mut step = ReconcileStep::default();
    let mut seen_probes = BTreeSet::new();
    let mut seen_fetches = BTreeSet::new();

    for (prefix, host_summary) in answers {
        let local_summary = phone_map.summarize(prefix);
        match (local_summary, host_summary) {
            // Exact match: skip entire subtree!
            (NodeSummary::Empty, NodeSummary::Empty) => {}
            (
                NodeSummary::Leaf { node_hash: lh, .. },
                NodeSummary::Leaf { node_hash: hh, .. },
            ) if lh == *hh => {}
            (
                NodeSummary::Branch { node_hash: lh, .. },
                NodeSummary::Branch { node_hash: hh, .. },
            ) if lh == *hh => {}

            // Host subtree is empty: delete all local keys under `prefix`.
            (_, NodeSummary::Empty) => {
                for key in phone_map.keys_under(prefix) {
                    if phone_map.remove(&key) {
                        step.deleted_keys.push(key);
                    }
                }
            }

            // Host has a single leaf under `prefix`: remove any stale local
            // keys under `prefix` other than `host_key`, and fetch `host_key`
            // if missing or hash-mismatched.
            (
                _,
                NodeSummary::Leaf {
                    key: host_key,
                    value_hash: host_vh,
                    ..
                },
            ) => {
                for local_key in phone_map.keys_under(prefix) {
                    if local_key != *host_key && phone_map.remove(&local_key) {
                        step.deleted_keys.push(local_key);
                    }
                }
                if phone_map.get_hash(host_key) != Some(*host_vh)
                    && seen_fetches.insert(host_key.clone())
                {
                    step.fetch_keys.push(host_key.clone());
                }
            }

            // Host has a branch: compare nibble-by-nibble against local.
            (
                NodeSummary::Branch {
                    children: local_children,
                    ..
                },
                NodeSummary::Branch {
                    children: host_children,
                    ..
                },
            ) => {
                let local_by_nibble: std::collections::BTreeMap<u8, Hash> =
                    local_children.into_iter().collect();
                let host_by_nibble: std::collections::BTreeMap<u8, Hash> =
                    host_children
                        .iter()
                        .copied()
                        .filter(|&(n, _)| n < 16)
                        .collect();

                if prefix.depth() >= 64 {
                    continue;
                }

                // Any local nibble absent on host: prune immediately!
                for &nibble in local_by_nibble.keys() {
                    if nibble < 16 && !host_by_nibble.contains_key(&nibble) {
                        let child_prefix = prefix.push(nibble);
                        for key in phone_map.keys_under(&child_prefix) {
                            if phone_map.remove(&key) {
                                step.deleted_keys.push(key);
                            }
                        }
                    }
                }
                // Any host nibble missing or hash-mismatched locally: descend!
                for (&nibble, &host_hash) in &host_by_nibble {
                    if local_by_nibble.get(&nibble) != Some(&host_hash) {
                        let child_prefix = prefix.push(nibble);
                        if seen_probes.insert(child_prefix.clone()) {
                            step.next_probes.push(child_prefix);
                        }
                    }
                }
            }

            // Local is Empty or Leaf while host is Branch: probe every
            // non-empty host child nibble (and prune local leaf if its nibble
            // does not exist on the host).
            (
                local,
                NodeSummary::Branch {
                    children: host_children,
                    ..
                },
            ) => {
                if prefix.depth() >= 64 {
                    continue;
                }
                let host_nibbles: BTreeSet<u8> = host_children
                    .iter()
                    .map(|(n, _)| *n)
                    .filter(|&n| n < 16)
                    .collect();
                if let NodeSummary::Leaf {
                    path,
                    key: local_key,
                    ..
                } = local
                {
                    let byte = path[prefix.depth() / 2];
                    let nibble = if prefix.depth().is_multiple_of(2) {
                        byte >> 4
                    } else {
                        byte & 0x0f
                    };
                    if !host_nibbles.contains(&nibble)
                        && phone_map.remove(&local_key)
                    {
                        step.deleted_keys.push(local_key);
                    }
                }
                for &(nibble, _) in host_children {
                    if nibble >= 16 {
                        continue;
                    }
                    let child_prefix = prefix.push(nibble);
                    if seen_probes.insert(child_prefix.clone()) {
                        step.next_probes.push(child_prefix);
                    }
                }
            }
        }
    }

    step
}

/// Reassembles an oversize Merkle leaf from arbitrarily ordered, possibly
/// duplicated [`MerkleChunk`]s.
#[derive(Debug, Clone)]
struct ChunkAssembler {
    total_len: usize,
    buf: Vec<u8>,
    received: Vec<bool>,
    received_bytes: usize,
}

impl ChunkAssembler {
    fn new(total_len: usize) -> Self {
        Self {
            total_len,
            buf: vec![0u8; total_len],
            received: vec![false; total_len],
            received_bytes: 0,
        }
    }

    fn apply_chunk(
        &mut self,
        offset: usize,
        total_len: usize,
        data: &[u8],
    ) -> Result<(), MerkleVerifyError> {
        if total_len != self.total_len {
            return Err(MerkleVerifyError::ChunkConflict);
        }
        let end = offset
            .checked_add(data.len())
            .filter(|&e| e <= self.total_len)
            .ok_or(MerkleVerifyError::ChunkOutOfBounds)?;
        // Check overlapping bytes before mutating.
        for (i, &b) in data.iter().enumerate() {
            let idx = offset + i;
            if self.received[idx] && self.buf[idx] != b {
                return Err(MerkleVerifyError::ChunkConflict);
            }
        }
        for (i, &b) in data.iter().enumerate() {
            let idx = offset + i;
            if !self.received[idx] {
                self.buf[idx] = b;
                self.received[idx] = true;
                self.received_bytes += 1;
            }
        }
        let _ = end;
        Ok(())
    }

    fn is_complete(&self) -> bool {
        self.received_bytes == self.total_len
    }
}

/// Stateful, cryptographically verified Merkle reconciliation session for a
/// single [`MerkleMap`] domain pinned to one immutable `target_root`.
///
/// - Stages all deletions and fetched values on a cloned [`MerkleMap`] so any
///   verification failure leaves the caller's visible and persisted state
///   completely untouched.
/// - Recomputes every `NodeSummary` hash from its fields and verifies it
///   against `target_root` or a previously verified parent branch child hash.
/// - Verifies every fetched leaf (whole or chunk-reassembled) against the
///   expected `value_hash` from a verified `NodeSummary::Leaf`.
/// - Treats valid duplicate `MerkleReply` and `MerklePut` deliveries as
///   idempotent no-ops.
#[derive(Debug, Clone)]
pub struct VerifiedReconciler {
    target_root: Hash,
    staged: MerkleMap,
    pending_probes: BTreeMap<NibblePrefix, Hash>,
    verified_probes: BTreeMap<NibblePrefix, NodeSummary>,
    expected_fetches: BTreeMap<Vec<u8>, Hash>,
    fulfilled_fetches: BTreeMap<Vec<u8>, Hash>,
    partial_chunks: BTreeMap<Vec<u8>, ChunkAssembler>,
}

impl VerifiedReconciler {
    /// Starts a verified reconciliation session from `local` toward
    /// `target_root`.
    pub fn new(local: MerkleMap, target_root: Hash) -> Self {
        let mut pending_probes = BTreeMap::new();
        if local.root() != target_root {
            pending_probes.insert(NibblePrefix::root(), target_root);
        }
        Self {
            target_root,
            staged: local,
            pending_probes,
            verified_probes: BTreeMap::new(),
            expected_fetches: BTreeMap::new(),
            fulfilled_fetches: BTreeMap::new(),
            partial_chunks: BTreeMap::new(),
        }
    }

    pub fn target_root(&self) -> Hash {
        self.target_root
    }

    /// Returns the initial probes to send (empty if already converged).
    pub fn initial_probes(&self) -> Vec<NibblePrefix> {
        self.pending_probes.keys().cloned().collect()
    }

    /// Returns true once all pending probes and fetches have completed and the
    /// staged map's root equals `target_root`.
    pub fn is_converged(&self) -> bool {
        self.pending_probes.is_empty()
            && self.expected_fetches.is_empty()
            && self.partial_chunks.is_empty()
            && self.staged.root() == self.target_root
    }

    /// Returns what this session still waits for: the probes not yet
    /// answered and the keys not yet fetched whole. A request may be lost
    /// on the way (a dropped connection, a host restart); asking again is
    /// safe because duplicate answers are idempotent.
    pub fn outstanding(&self) -> (Vec<NibblePrefix>, Vec<Vec<u8>>) {
        (
            self.pending_probes.keys().cloned().collect(),
            self.expected_fetches.keys().cloned().collect(),
        )
    }

    /// Returns a reference to the staged map (for inspection/testing).
    pub fn staged(&self) -> &MerkleMap {
        &self.staged
    }

    /// Consumes the reconciler and returns the converged [`MerkleMap`], or
    /// [`MerkleVerifyError::RootMismatch`] if reconciliation is incomplete.
    pub fn finish(self) -> Result<MerkleMap, MerkleVerifyError> {
        if !self.is_converged() {
            return Err(MerkleVerifyError::RootMismatch);
        }
        Ok(self.staged)
    }

    /// Verifies and applies a batch of `(prefix, NodeSummary)` answers from a
    /// host `MerkleReply`.
    ///
    /// Validation is atomic: if any answer fails verification, returns `Err`
    /// without mutating staged state or pending probe tracking.
    pub fn apply_reply(
        &mut self,
        answers: &[(NibblePrefix, NodeSummary)],
    ) -> Result<ReconcileStep, MerkleVerifyError> {
        // Phase 1: validate every answer before mutating anything.
        let mut seen_in_batch = BTreeSet::new();
        for (prefix, summary) in answers {
            if !seen_in_batch.insert(prefix) {
                return Err(MerkleVerifyError::DuplicatePrefix);
            }
            if let Some(&expected_hash) = self.pending_probes.get(prefix) {
                summary.verify(prefix, expected_hash)?;
            } else if let Some(prev) = self.verified_probes.get(prefix) {
                if prev != summary {
                    return Err(MerkleVerifyError::ConflictingDuplicateReply);
                }
            } else {
                return Err(MerkleVerifyError::UnexpectedPrefix);
            }
        }

        // Phase 2: apply verified answers to `self.staged`.
        let mut step = ReconcileStep::default();
        let mut seen_probes = BTreeSet::new();
        let mut seen_fetches = BTreeSet::new();

        for (prefix, host_summary) in answers {
            if self.verified_probes.contains_key(prefix) {
                // Valid idempotent duplicate delivery.
                continue;
            }
            self.pending_probes.remove(prefix);
            self.verified_probes
                .insert(prefix.clone(), host_summary.clone());

            let local_summary = self.staged.summarize(prefix);
            match (local_summary, host_summary) {
                (NodeSummary::Empty, NodeSummary::Empty) => {}
                (
                    NodeSummary::Leaf { node_hash: lh, .. },
                    NodeSummary::Leaf { node_hash: hh, .. },
                ) if lh == *hh => {}
                (
                    NodeSummary::Branch { node_hash: lh, .. },
                    NodeSummary::Branch { node_hash: hh, .. },
                ) if lh == *hh => {}

                (_, NodeSummary::Empty) => {
                    for key in self.staged.keys_under(prefix) {
                        if self.staged.remove(&key) {
                            step.deleted_keys.push(key);
                        }
                    }
                }

                (
                    _,
                    NodeSummary::Leaf {
                        key: host_key,
                        value_hash: host_vh,
                        ..
                    },
                ) => {
                    for local_key in self.staged.keys_under(prefix) {
                        if local_key != *host_key
                            && self.staged.remove(&local_key)
                        {
                            step.deleted_keys.push(local_key);
                        }
                    }
                    if self.staged.get_hash(host_key) != Some(*host_vh)
                        && !self.fulfilled_fetches.contains_key(host_key)
                    {
                        self.expected_fetches
                            .insert(host_key.clone(), *host_vh);
                        if seen_fetches.insert(host_key.clone()) {
                            step.fetch_keys.push(host_key.clone());
                        }
                    }
                }

                (
                    NodeSummary::Branch {
                        children: local_children,
                        ..
                    },
                    NodeSummary::Branch {
                        children: host_children,
                        ..
                    },
                ) => {
                    let local_by_nibble: BTreeMap<u8, Hash> =
                        local_children.into_iter().collect();
                    let host_by_nibble: BTreeMap<u8, Hash> =
                        host_children.iter().copied().collect();

                    for &nibble in local_by_nibble.keys() {
                        if !host_by_nibble.contains_key(&nibble) {
                            let child_prefix = prefix.push(nibble);
                            for key in self.staged.keys_under(&child_prefix) {
                                if self.staged.remove(&key) {
                                    step.deleted_keys.push(key);
                                }
                            }
                        }
                    }
                    for (&nibble, &host_hash) in &host_by_nibble {
                        if local_by_nibble.get(&nibble) != Some(&host_hash) {
                            let child_prefix = prefix.push(nibble);
                            if !self.verified_probes.contains_key(&child_prefix)
                            {
                                self.pending_probes
                                    .insert(child_prefix.clone(), host_hash);
                                if seen_probes.insert(child_prefix.clone()) {
                                    step.next_probes.push(child_prefix);
                                }
                            }
                        }
                    }
                }

                (
                    local,
                    NodeSummary::Branch {
                        children: host_children,
                        ..
                    },
                ) => {
                    let host_nibbles: BTreeSet<u8> =
                        host_children.iter().map(|(n, _)| *n).collect();
                    let local_leaf_child: Option<(u8, Hash)> =
                        if let NodeSummary::Leaf {
                            path,
                            key: local_key,
                            node_hash,
                            ..
                        } = local
                        {
                            let byte = path[prefix.depth() / 2];
                            let nibble = if prefix.depth().is_multiple_of(2) {
                                byte >> 4
                            } else {
                                byte & 0x0f
                            };
                            if !host_nibbles.contains(&nibble)
                                && self.staged.remove(&local_key)
                            {
                                step.deleted_keys.push(local_key);
                                None
                            } else {
                                Some((nibble, node_hash))
                            }
                        } else {
                            None
                        };

                    for &(nibble, host_hash) in host_children {
                        if local_leaf_child == Some((nibble, host_hash)) {
                            continue;
                        }
                        let child_prefix = prefix.push(nibble);
                        if !self.verified_probes.contains_key(&child_prefix) {
                            self.pending_probes
                                .insert(child_prefix.clone(), host_hash);
                            if seen_probes.insert(child_prefix.clone()) {
                                step.next_probes.push(child_prefix);
                            }
                        }
                    }
                }
            }
        }

        Ok(step)
    }

    /// Verifies and applies whole leaf entries and/or oversize byte chunks from
    /// a host `MerklePut`.
    ///
    /// Validation is atomic: if any entry, chunk, or unexpected deletion fails
    /// verification, returns `Err` without mutating staged state.
    pub fn apply_put(
        &mut self,
        entries: &[(Vec<u8>, Vec<u8>)],
        chunks: &[MerkleChunk],
        deleted: &[Vec<u8>],
    ) -> Result<(), MerkleVerifyError> {
        if !deleted.is_empty() {
            return Err(MerkleVerifyError::UnexpectedDeletion);
        }

        // Phase 1: validate all whole entries.
        let mut ready_entries: Vec<(Vec<u8>, Hash, Vec<u8>)> = Vec::new();
        for (key, bytes) in entries {
            let expected_hash = self
                .expected_fetches
                .get(key)
                .or_else(|| self.fulfilled_fetches.get(key))
                .copied()
                .ok_or(MerkleVerifyError::UnexpectedKey)?;
            let actual_hash = *blake3::hash(bytes).as_bytes();
            if actual_hash != expected_hash {
                return Err(MerkleVerifyError::ValueHashMismatch);
            }
            if self.expected_fetches.contains_key(key) {
                ready_entries.push((key.clone(), expected_hash, bytes.clone()));
            }
        }

        // Phase 1b: validate all chunks on a staged copy of affected assemblers.
        let mut staged_assemblers: BTreeMap<Vec<u8>, ChunkAssembler> =
            BTreeMap::new();
        let mut completed_from_chunks: BTreeMap<Vec<u8>, (Hash, Vec<u8>)> =
            BTreeMap::new();
        for chunk in chunks {
            let expected_hash = self
                .expected_fetches
                .get(&chunk.key)
                .or_else(|| self.fulfilled_fetches.get(&chunk.key))
                .copied()
                .ok_or(MerkleVerifyError::UnexpectedKey)?;

            let total_len = usize::try_from(chunk.total_len)
                .map_err(|_| MerkleVerifyError::ChunkOutOfBounds)?;
            let offset = usize::try_from(chunk.offset)
                .map_err(|_| MerkleVerifyError::ChunkOutOfBounds)?;
            if total_len == 0 {
                return Err(MerkleVerifyError::ChunkOutOfBounds);
            }
            let end = offset
                .checked_add(chunk.data.len())
                .filter(|&e| e <= total_len)
                .ok_or(MerkleVerifyError::ChunkOutOfBounds)?;

            // Duplicate chunk for an already-fulfilled key: must match bytes.
            if let Some(existing) = self.staged.get(&chunk.key)
                && self.fulfilled_fetches.contains_key(&chunk.key)
            {
                if existing.len() != total_len
                    || &existing[offset..end] != chunk.data.as_slice()
                {
                    return Err(MerkleVerifyError::ChunkConflict);
                }
                continue;
            }
            if let Some((_, assembled)) = completed_from_chunks.get(&chunk.key)
            {
                if assembled.len() != total_len
                    || &assembled[offset..end] != chunk.data.as_slice()
                {
                    return Err(MerkleVerifyError::ChunkConflict);
                }
                continue;
            }

            let assembler = staged_assemblers
                .entry(chunk.key.clone())
                .or_insert_with(|| {
                    self.partial_chunks
                        .get(&chunk.key)
                        .cloned()
                        .unwrap_or_else(|| ChunkAssembler::new(total_len))
                });
            assembler.apply_chunk(offset, total_len, &chunk.data)?;
            if assembler.is_complete() {
                let assembled = std::mem::take(&mut assembler.buf);
                let actual_hash = *blake3::hash(&assembled).as_bytes();
                if actual_hash != expected_hash {
                    return Err(MerkleVerifyError::ValueHashMismatch);
                }
                completed_from_chunks
                    .insert(chunk.key.clone(), (expected_hash, assembled));
                staged_assemblers.remove(&chunk.key);
            }
        }

        // Phase 2: commit all validated entries and chunk progress.
        for (key, expected_hash, bytes) in ready_entries {
            self.staged
                .try_insert_hashed(key.clone(), expected_hash, bytes)
                .map_err(|_| MerkleVerifyError::ValueHashMismatch)?;
            self.expected_fetches.remove(&key);
            self.partial_chunks.remove(&key);
            self.fulfilled_fetches.insert(key, expected_hash);
        }
        for (key, (expected_hash, assembled)) in completed_from_chunks {
            self.staged
                .try_insert_hashed(key.clone(), expected_hash, assembled)
                .map_err(|_| MerkleVerifyError::ValueHashMismatch)?;
            self.expected_fetches.remove(&key);
            self.partial_chunks.remove(&key);
            self.fulfilled_fetches.insert(key, expected_hash);
        }
        for (key, assembler) in staged_assemblers {
            if self.expected_fetches.contains_key(&key) {
                self.partial_chunks.insert(key, assembler);
            }
        }

        Ok(())
    }
}

/// Packs `(key, value_bytes)` leaf entries into one or more [`MerklePutBatch`]
/// frames such that the caller-measured encoded frame size (including envelope
/// and CBOR framing overhead) stays strictly within `max_frame_bytes`.
///
/// Entries that individually fit are batched together until adding the next
/// would exceed `max_frame_bytes`. Any single oversize entry is split into
/// [`MerkleChunk`] frames sized to fit within `max_frame_bytes`.
pub fn pack_merkle_puts<F>(
    entries: Vec<(Vec<u8>, Vec<u8>)>,
    max_frame_bytes: usize,
    measure_frame_bytes: F,
) -> Vec<MerklePutBatch>
where
    F: Fn(&[(Vec<u8>, Vec<u8>)], &[MerkleChunk]) -> usize,
{
    if entries.is_empty() {
        return Vec::new();
    }
    let mut batches: Vec<MerklePutBatch> = Vec::new();
    let mut current = MerklePutBatch::default();

    for (key, value) in entries {
        // Try appending to the current whole-entry batch first.
        if !current.entries.is_empty() {
            current.entries.push((key.clone(), value.clone()));
            if measure_frame_bytes(&current.entries, &current.chunks)
                <= max_frame_bytes
            {
                continue;
            }
            // Did not fit in current batch: pop and flush current batch.
            current.entries.pop();
            batches.push(std::mem::take(&mut current));
        }

        // Check if this entry fits alone in one whole-entry frame.
        let single = [(key.clone(), value.clone())];
        if measure_frame_bytes(&single, &[]) <= max_frame_bytes
            || value.is_empty()
        {
            current.entries.push((key, value));
            continue;
        }

        // Oversize single entry: split into bounded `MerkleChunk` frames.
        let total_len = value.len() as u64;
        // Measure exact envelope overhead using a 1-byte probe chunk at the
        // worst-case offset (`total_len`) so CBOR integer header sizes for
        // `offset` and `total_len` are accounted for.
        let probe_chunk = MerkleChunk {
            key: key.clone(),
            offset: total_len,
            total_len,
            data: Vec::new(),
        };
        let empty_chunk_overhead = measure_frame_bytes(&[], &[probe_chunk]);
        // Reserve 9 bytes for the CBOR `bstr` length header of `data`.
        let max_data_len = max_frame_bytes
            .saturating_sub(empty_chunk_overhead.saturating_add(9))
            .max(1);

        let mut offset = 0usize;
        while offset < value.len() {
            let mut take = (value.len() - offset).min(max_data_len);
            // Shrink if exact encoded size still exceeds `max_frame_bytes`
            // (e.g. tight test budgets).
            loop {
                let chunk = MerkleChunk {
                    key: key.clone(),
                    offset: offset as u64,
                    total_len,
                    data: value[offset..offset + take].to_vec(),
                };
                if take <= 1
                    || measure_frame_bytes(&[], std::slice::from_ref(&chunk))
                        <= max_frame_bytes
                {
                    batches.push(MerklePutBatch {
                        entries: Vec::new(),
                        chunks: vec![chunk],
                    });
                    break;
                }
                take = (take / 2).max(1);
            }
            offset += take;
        }
    }

    if !current.entries.is_empty() || !current.chunks.is_empty() {
        batches.push(current);
    }
    batches
}

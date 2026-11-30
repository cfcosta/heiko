//! Stateless anti-entropy synchronization protocol (`heiko-remote` v4) built
//! on canonical CBOR, optimal $\delta$-CRDT deltas, exactly-once intents, and
//! interactive BLAKE3 Merkle reconciliation (ADR 0072).
//!
//! No sockets, no GPUI, no Tokio — pure state transitions that `heiko-remote`
//! drives over TLS WebSockets and Hegel models drive directly in process.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    canonical::{Hash, hash_value},
    dot::{DotContext, ReplicaId},
    merkle::{
        MerkleMap,
        NibblePrefix,
        NodeSummary,
        RootDigest,
        SeqRange,
        SeqSummary,
        SequenceTree,
    },
    types::{ExecutedIntents, IntentEntry, IntentLog},
};

/// Wire protocol version for ADR 0072 binary CBOR + CRDT + BLAKE3 Merkle sync.
pub const PROTOCOL_VERSION: u32 = 4;

/// Which Class B host-derived [`MerkleMap`] domain a probe targets.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum Domain {
    Catalog,
    Runs,
    Views,
}

/// Handshake sent by a phone on connect/reconnect.
///
/// The 0-RTT fast path (`hello.root.root_hash() == welcome.root.root_hash()`)
/// applies ONLY when the phone also has zero unacknowledged intents
/// (`!hello.has_pending_intents`); otherwise the phone still drains its
/// `IntentLog` before entering steady-state streaming.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncHello {
    pub version: u32,
    pub replica_id: ReplicaId,
    pub crdt_ctx: DotContext,
    pub root: RootDigest,
    pub has_pending_intents: bool,
}

/// Handshake answer sent by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncWelcome {
    pub version: u32,
    pub host_replica_id: ReplicaId,
    pub crdt_ctx: DotContext,
    pub executed_intents: DotContext,
    pub root: RootDigest,
}

/// One binary-CBOR-encoded sync message exchanged between phone and host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncFrame<CrdtDelta, Intent> {
    /// Bidirectional optimal Class A $\delta$-CRDT delta.
    CrdtDelta(CrdtDelta),
    /// Phone → Host batch of pending Class C intents (`dot > executed`).
    Intents(Vec<IntentEntry<Intent>>),
    /// Host → Phone updated compressed context of executed intents.
    IntentsAck(DotContext),
    /// Phone → Host request for `NodeSummary` at one or more nibble prefixes.
    MerkleProbe {
        domain: Domain,
        prefixes: Vec<NibblePrefix>,
    },
    /// Host → Phone summaries answering a `MerkleProbe`.
    MerkleReply {
        domain: Domain,
        answers: Vec<(NibblePrefix, NodeSummary)>,
    },
    /// Phone → Host request for full leaf values of specific keys.
    FetchKeys {
        domain: Domain,
        keys: Vec<Vec<u8>>,
    },
    /// Host → Phone authoritative leaf values (and optional deletions).
    PutEntries {
        domain: Domain,
        entries: Vec<(Vec<u8>, Vec<u8>)>,
    },
    /// Host → Phone periodic 32-byte root commitment for drift detection.
    RootHeartbeat(RootDigest),
}

/// Output of one phone-side step handling a [`SyncFrame::MerkleReply`].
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
                NodeSummary::Leaf {
                    node_hash: lh, ..
                },
                NodeSummary::Leaf {
                    node_hash: hh, ..
                },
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
                    host_children.iter().copied().collect();

                // Any local nibble absent on host: prune immediately!
                for &nibble in local_by_nibble.keys() {
                    if !host_by_nibble.contains_key(&nibble) {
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
                let host_nibbles: BTreeSet<u8> =
                    host_children.iter().map(|(n, _)| *n).collect();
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

/// Output of one phone-side step handling a batch of [`SeqSummary`] answers
/// from a host [`SequenceTree`] (e.g. `RunView.items`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SeqReconcileStep {
    /// Deeper binary sub-ranges to probe on the host.
    pub next_ranges: Vec<SeqRange>,
    /// Specific item indices whose canonical payloads must be fetched.
    pub fetch_indices: Vec<usize>,
    /// If the host's sequence is shorter than local, truncate local to this len.
    pub truncate_to: Option<usize>,
}

/// Compares a phone's local [`SequenceTree`] against host [`SeqSummary`]
/// responses, emitting only mismatched sub-ranges and differing leaf indices
/// in $O(k \log N)$ work.
pub fn reconcile_seq_summary(
    local: &SequenceTree,
    host_len: usize,
    summaries: &[SeqSummary],
) -> SeqReconcileStep {
    let mut step = SeqReconcileStep::default();
    if local.len() > host_len {
        step.truncate_to = Some(host_len);
    }
    let mut seen_ranges = BTreeSet::new();
    let mut seen_indices = BTreeSet::new();
    for summary in summaries {
        match summary {
            SeqSummary::Empty => {}
            SeqSummary::Leaf { index, hash } => {
                let matches = *index < local.len()
                    && local.non_root_hash(SeqRange {
                        start: *index,
                        end: index + 1,
                    }) == *hash;
                if !matches && seen_indices.insert(*index) {
                    step.fetch_indices.push(*index);
                }
            }
            SeqSummary::Split {
                range,
                hash,
                left: (left_range, left_hash),
                right: (right_range, right_hash),
            } => {
                let full_match = if range.start == 0 && range.end == host_len {
                    local.len() == host_len && local.root() == *hash
                } else {
                    range.end <= local.len()
                        && local.non_root_hash(*range) == *hash
                };
                if full_match {
                    continue;
                }
                for &(sub_range, sub_hash) in
                    &[(*left_range, *left_hash), (*right_range, *right_hash)]
                {
                    let sub_matches = sub_range.end <= local.len()
                        && local.non_root_hash(sub_range) == sub_hash;
                    if sub_matches {
                        continue;
                    }
                    if sub_range.end - sub_range.start == 1 {
                        if seen_indices.insert(sub_range.start) {
                            step.fetch_indices.push(sub_range.start);
                        }
                    } else if seen_ranges
                        .insert((sub_range.start, sub_range.end))
                    {
                        step.next_ranges.push(sub_range);
                    }
                }
            }
        }
    }
    step
}

/// Computes the canonical BLAKE3 hash of an [`ExecutedIntents`] context for
/// [`RootDigest::intents_ack`].
pub fn hash_executed_intents(executed: &ExecutedIntents) -> Hash {
    hash_value(executed.context()).expect("DotContext encodes to canonical CBOR")
}

/// Computes the canonical BLAKE3 hash of any `Serialize` Class A CRDT state
/// for [`RootDigest::crdt_state`].
pub fn hash_crdt_state<S: Serialize>(state: &S) -> Hash {
    hash_value(state).expect("CRDT state encodes to canonical CBOR")
}

/// Helper for phones: builds the pending intent frame for a host's
/// `executed_intents` context (returns `None` when nothing is pending).
pub fn pending_intents_frame<CrdtDelta, I: Clone>(
    log: &IntentLog<I>,
    executed: &DotContext,
) -> Option<SyncFrame<CrdtDelta, I>> {
    let entries = log.pending_for(executed);
    (!entries.is_empty()).then_some(SyncFrame::Intents(entries))
}

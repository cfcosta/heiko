//! Stateless anti-entropy synchronization protocol (`heiko-remote` v4) built
//! on canonical CBOR, optimal $\delta$-CRDT deltas, exactly-once intents, and
//! interactive BLAKE3 Merkle reconciliation (ADR 0072).
//!
//! No sockets, no UI toolkit, no Tokio — pure state transitions that `heiko-remote`
//! drives over TLS WebSockets and Hegel models drive directly in process.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    canonical::Hash,
    merkle::{MerkleMap, NibblePrefix, NodeSummary},
};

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

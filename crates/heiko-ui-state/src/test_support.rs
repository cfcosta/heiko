//! Shared `#[cfg(test)]` fixture builders for `heiko-ui-state` unit tests.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_crdt::{
    dot::{DotContext, Hlc, ReplicaId},
    merkle::RootDigest,
};
use heiko_remote::{Credentials, Fingerprint};

use crate::{
    class_b::ClassBMerkleIndex,
    phones::PhoneUp,
    workspace::{Synced, headless::HeadlessWorkspace},
};

pub(crate) fn replica(byte: u8) -> ReplicaId {
    ReplicaId::from_bytes([byte; 16])
}

pub(crate) fn run_id(id: &str) -> RunId {
    RunId(id.into())
}

pub(crate) fn hlc_stamp(device: u8, millis: u64) -> Hlc {
    Hlc::new(millis, 0, replica(device))
}

pub(crate) fn credentials(
    host_byte: u8,
    host: &str,
    fingerprint_byte: u8,
) -> Credentials {
    Credentials {
        version: 1,
        host_id: replica(host_byte),
        host: host.into(),
        address: "127.0.0.1:7443".parse().unwrap(),
        fingerprint: Fingerprint([fingerprint_byte; 32]),
        device: "d".repeat(22),
        token: "t".repeat(43),
    }
}

pub(crate) fn default_credentials() -> Credentials {
    credentials(1, "desk", 2)
}

pub(crate) fn phone_digest(
    index: &mut ClassBMerkleIndex,
    synced: &Synced,
) -> (u64, RootDigest) {
    let (_, generation, root) = index
        .root_digests_for_devices(
            synced,
            &synced.crdt,
            vec![("phone".into(), DotContext::new(), BTreeMap::new())],
        )
        .swap_remove(0);
    (generation, root)
}

pub(crate) fn answer_phone_up(
    index: &ClassBMerkleIndex,
    phone: &mut HeadlessWorkspace,
    up: PhoneUp,
    budget: usize,
    now: u64,
) -> Option<Vec<PhoneUp>> {
    match up {
        PhoneUp::MerkleProbe {
            generation,
            domain,
            target_root,
            prefixes,
        } => {
            let ans = index.answer_probe_pinned(
                "phone",
                generation,
                domain,
                target_root,
                &prefixes,
            )?;
            Some(
                phone
                    .apply_merkle_reply(
                        generation,
                        domain,
                        target_root,
                        &ans,
                        now,
                    )
                    .ups,
            )
        }
        PhoneUp::MerkleFetch {
            generation,
            domain,
            target_root,
            keys,
        } => {
            let (batches, deleted) = index.answer_fetch_pinned(
                "phone",
                generation,
                domain,
                target_root,
                &keys,
                budget,
            )?;
            let mut ups = Vec::new();
            for b in batches {
                ups.extend(
                    phone
                        .apply_merkle_put(
                            generation,
                            domain,
                            target_root,
                            b.entries,
                            &b.chunks,
                            &deleted,
                            now,
                        )
                        .ups,
                );
            }
            Some(ups)
        }
        _ => Some(Vec::new()),
    }
}

pub(crate) fn drain_phone_reconcile(
    index: &ClassBMerkleIndex,
    phone: &mut HeadlessWorkspace,
    mut ups: Vec<PhoneUp>,
    budget: usize,
    now: u64,
    max_rounds: Option<usize>,
    mut after_up: impl FnMut(&HeadlessWorkspace),
) {
    let mut rounds = 0usize;
    while !ups.is_empty() {
        rounds += 1;
        if let Some(limit) = max_rounds {
            assert!(rounds <= limit, "quiescent reconciliation must terminate");
        }
        let mut next = Vec::new();
        for up in ups {
            next.extend(
                answer_phone_up(index, phone, up, budget, now)
                    .expect("pinned generation still retained"),
            );
            after_up(phone);
        }
        ups = next;
    }
}

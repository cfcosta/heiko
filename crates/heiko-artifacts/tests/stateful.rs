//! Hegel state-machine model for `heiko_artifacts::Bytes`: interleaves
//! publishing (plain and leased), range reads (UTF-8 and base64), quota
//! exhaustion, root-marked pruning, and reopening from disk against a
//! reference model.
#![allow(
    clippy::disallowed_methods,
    reason = "integration tests use sync setup"
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use hegel::{TestCase, generators as gs};
use heiko_artifacts::{Artifact, Bytes, Encoding, Error, Quotas};
use tokio_util::sync::CancellationToken;

const MAX_ARTIFACT: u64 = 128;
const TOTAL_QUOTA: u64 = 384;

struct ArtifactsMachine {
    dir: tempfile::TempDir,
    quotas: Quotas,
    store: Bytes,
    /// Currently live artifacts on disk (`id -> (artifact, raw_bytes)`).
    live: BTreeMap<String, (Artifact, Vec<u8>)>,
    /// Previously pruned artifacts that must now fail with `MissingArtifact`.
    pruned: Vec<Artifact>,
    /// Total bytes occupied by live objects on disk.
    live_bytes: u64,
}

impl ArtifactsMachine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let quotas = Quotas {
            max_artifact_bytes: MAX_ARTIFACT,
            total_bytes: TOTAL_QUOTA,
        };
        let store = Bytes::new(dir.path(), quotas).unwrap();
        Self {
            dir,
            quotas,
            store,
            live: BTreeMap::new(),
            pruned: Vec::new(),
            live_bytes: 0,
        }
    }

    fn read_whole(
        &self,
        artifact: &Artifact,
        encoding: Encoding,
        chunk: u32,
    ) -> Vec<u8> {
        let cancel = CancellationToken::new();
        let mut out = Vec::new();
        let mut offset = 0_u64;
        loop {
            let range = self
                .store
                .read_range(artifact, offset, chunk, encoding, &cancel)
                .unwrap();
            assert_eq!(range.id, artifact.id());
            assert_eq!(range.offset, offset);
            assert_eq!(range.size_bytes, artifact.size_bytes());
            match encoding {
                Encoding::Utf8 => out.extend_from_slice(range.data.as_bytes()),
                Encoding::Base64 => {
                    let decoded = STANDARD.decode(&range.data).unwrap();
                    out.extend_from_slice(&decoded);
                }
            }
            if range.eof {
                assert_eq!(range.next_offset, None);
                assert_eq!(range.complete, offset == 0);
                break;
            }
            let next =
                range.next_offset.expect("non-eof range has next_offset");
            assert!(next > offset, "progress: {next} <= {offset}");
            assert!(!range.complete);
            offset = next;
        }
        out
    }
}

#[hegel::state_machine]
impl ArtifactsMachine {
    /// Publish valid UTF-8 or arbitrary binary bytes (leased or unleased),
    /// verifying exact per-artifact and total quota enforcement.
    #[rule]
    fn publish(&mut self, tc: TestCase) {
        let kind = tc.draw(gs::integers::<u8>().min_value(0).max_value(3));
        let payload: Vec<u8> = match kind {
            0 => {
                // Valid UTF-8 including multi-byte characters.
                let units = ["a", "é", "語", "🦀", "\n", " "];
                let picks: Vec<usize> = tc.draw(
                    gs::vecs(
                        gs::integers::<usize>().max_value(units.len() - 1),
                    )
                    .max_size(24),
                );
                picks
                    .into_iter()
                    .flat_map(|i| units[i].as_bytes().iter().copied())
                    .collect()
            }
            1 => {
                // Arbitrary binary bytes within single-artifact quota.
                tc.draw(
                    gs::vecs(gs::integers::<u8>())
                        .max_size(MAX_ARTIFACT as usize),
                )
            }
            2 => {
                // Deliberately exceeds `max_artifact_bytes`.
                vec![b'x'; (MAX_ARTIFACT + 1) as usize]
            }
            _ => Vec::new(),
        };
        let leased = tc.draw(gs::booleans());
        let cancel = CancellationToken::new();
        let len = payload.len() as u64;

        let res = if leased {
            self.store
                .publish_leased_reader(Cursor::new(&payload), &cancel)
                .map(|(a, _lease)| a)
        } else {
            self.store.publish_reader(Cursor::new(&payload), &cancel)
        };

        if len > self.quotas.max_artifact_bytes {
            assert!(
                matches!(res, Err(Error::ArtifactTooLarge)),
                "expected ArtifactTooLarge for len={len}, got {res:?}"
            );
        } else if len > self.quotas.total_bytes.saturating_sub(self.live_bytes)
        {
            assert!(
                matches!(res, Err(Error::TotalQuotaExceeded)),
                "expected TotalQuotaExceeded for len={len}, live={}; got {res:?}",
                self.live_bytes
            );
        } else {
            let artifact = res.expect("publish within quota must succeed");
            assert_eq!(artifact.size_bytes(), len);
            self.live_bytes += len;
            self.live
                .insert(artifact.id().to_owned(), (artifact, payload));
        }
    }

    /// Read a live artifact end-to-end in random chunks via Base64 or UTF-8.
    #[rule]
    fn read_live_range(&mut self, tc: TestCase) {
        tc.assume(!self.live.is_empty());
        let ids: Vec<String> = self.live.keys().cloned().collect();
        let id = tc.draw(gs::sampled_from(ids));
        let (artifact, expected) = &self.live[&id];
        let is_utf8 = std::str::from_utf8(expected).is_ok();
        let use_utf8 = is_utf8 && tc.draw(gs::booleans());
        let encoding = if use_utf8 {
            Encoding::Utf8
        } else {
            Encoding::Base64
        };
        // UTF-8 reads need at least 4 bytes per chunk to fit any 4-byte emoji.
        let min_chunk = if use_utf8 { 4 } else { 1 };
        let chunk =
            tc.draw(gs::integers::<u32>().min_value(min_chunk).max_value(64));
        let actual = self.read_whole(artifact, encoding, chunk);
        assert_eq!(&actual, expected);
    }

    /// Prune with a drawn subset of live roots, verifying exact reclaimed
    /// counts/bytes and that pruned artifacts become unreadable while roots
    /// remain intact.
    #[rule]
    fn prune(&mut self, tc: TestCase) {
        let mut kept_ids = BTreeSet::new();
        let mut roots = Vec::new();
        for (id, (artifact, _)) in &self.live {
            if tc.draw(gs::booleans()) {
                kept_ids.insert(id.clone());
                roots.push(artifact.clone());
            }
        }
        let mut expected_removed = 0_u64;
        let mut expected_reclaimed = 0_u64;
        for (id, (artifact, _)) in &self.live {
            if !kept_ids.contains(id) {
                expected_removed += 1;
                expected_reclaimed += artifact.size_bytes();
            }
        }

        let lease = self.store.lock_publication().unwrap();
        let report = self.store.prune_with_roots(roots, &lease).unwrap();
        drop(lease);

        assert_eq!(report.removed_objects, expected_removed);
        assert_eq!(report.reclaimed_bytes, expected_reclaimed);
        self.live_bytes -= expected_reclaimed;

        let mut remaining = BTreeMap::new();
        for (id, pair) in std::mem::take(&mut self.live) {
            if kept_ids.contains(&id) {
                remaining.insert(id, pair);
            } else {
                self.pruned.push(pair.0);
            }
        }
        self.live = remaining;
    }

    /// Reopen the artifact store from disk and verify persistence across
    /// handles.
    #[rule]
    fn reopen(&mut self, _tc: TestCase) {
        self.store = Bytes::new(self.dir.path(), self.quotas).unwrap();
    }

    /// Invariant: total retained bytes never exceed quota, every live artifact
    /// reads back identically, and every pruned artifact reports MissingArtifact.
    #[invariant(always_run)]
    fn quotas_and_visibility_hold(&self, _tc: TestCase) {
        assert!(self.live_bytes <= self.quotas.total_bytes);
        let cancel = CancellationToken::new();
        for (artifact, expected) in self.live.values() {
            let actual = self.read_whole(artifact, Encoding::Base64, 64);
            assert_eq!(&actual, expected);
        }
        for gone in &self.pruned {
            let err = self
                .store
                .read_range(gone, 0, 16, Encoding::Base64, &cancel)
                .unwrap_err();
            assert!(
                matches!(err, Error::MissingArtifact),
                "expected MissingArtifact for pruned {}, got {err:?}",
                gone.id()
            );
        }
    }
}

#[hegel::test(test_cases = 50)]
fn artifacts_state_machine(tc: TestCase) {
    hegel::stateful::machine(ArtifactsMachine::new())
        .steps(20)
        .run(tc);
}

#[hegel::test(profile = "nightly_slow")]
#[ignore = "nightly"]
fn artifacts_state_machine_nightly(tc: TestCase) {
    hegel::stateful::machine(ArtifactsMachine::new())
        .steps(30)
        .run(tc);
}

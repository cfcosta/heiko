//! Class B host-authoritative BLAKE3 Merkle sync and offline phone replica
//! persistence (`replica.cbor`, ADR 0072 Phase 4).
//!
//! Every host-derived piece of phone-visible state (`runs`, `catalog`,
//! auxiliary synced maps, and ADR 0046 `ViewCache` entries) is committed into
//! deterministic, insertion-order-independent BLAKE3 [`MerkleMap`]s over
//! canonical RFC 8949 §4.2.1 CBOR payloads.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
};

use heiko_agent::tool::RunId;
use heiko_crdt::{
    canonical::{self, CanonicalError},
    dot::{DotContext, HlcClock},
    merkle::{MerkleMap, NibblePrefix, NodeSummary, RootDigest},
    sync::Domain,
};
use heiko_ui_plugin::{
    ProjectId,
    UiState,
    wire::{Built, ViewKey},
};
use serde::{Deserialize, Serialize};

use crate::{
    catalog::Catalog,
    class_a::ClassAState,
    project_workspace::ProjectWorkspaceSnapshot,
    pull_request::PullRequest,
    view::{CodeState, RunStatus, RunView},
    workspace::Synced,
};

/// Canonical `(key_bytes, cbor_value_bytes)` entries returned by a Merkle fetch.
pub type MerkleEntries = Vec<(Vec<u8>, Vec<u8>)>;

/// File name of a phone's persisted offline replica (canonical binary CBOR).
pub const REPLICA_FILE: &str = "replica.cbor";

const KEY_CATALOG: &[u8] = b"catalog";
const KEY_RUN_ORDER: &[u8] = b"run_order";
const KEY_QUEUED: &[u8] = b"queued";
const KEY_RESUMING: &[u8] = b"resuming";
const KEY_CLOSED: &[u8] = b"closed";
const KEY_KEPT_BRANCH: &[u8] = b"kept_branch";
const KEY_PROPOSED: &[u8] = b"proposed";
const KEY_PULL_REQUESTS: &[u8] = b"pull_requests";
const KEY_BRANCH_CODE: &[u8] = b"branch_code";
const KEY_QUERY_RESULT: &[u8] = b"query_result";
const KEY_UI_STATE: &[u8] = b"ui_state";
const KEY_PROJECT_WORKSPACES: &[u8] = b"project_workspaces";

/// Strips computer-only plugin contributions from one `(key, built)` pair in
/// place, matching [`crate::update::HostUpdate::for_phones`].
pub(crate) fn strip_built_in_place(key: &ViewKey, built: &mut Built) {
    let kept = |plugin: &str| !crate::update::computer_only(plugin);
    if key.view.plugin().is_some_and(|plugin| !kept(plugin)) {
        *built = Built::Nothing;
        return;
    }
    if let Built::Outs { outs } = built {
        outs.retain(|out| kept(&out.plugin));
    }
    if let Built::Commands { commands } = built {
        commands.retain(|(plugin, _)| kept(plugin));
    }
}

/// Strips computer-only plugin contributions from one `(key, built)` pair,
/// matching [`crate::update::HostUpdate::for_phones`].
pub(crate) fn strip_built_for_phones(key: &ViewKey, built: &Built) -> Built {
    let mut out = built.clone();
    strip_built_in_place(key, &mut out);
    out
}

/// Strips computer-only plugin contributions from a `ViewKey -> Built` map so
/// host and phone compute identical `views` Merkle roots, matching
/// [`crate::update::HostUpdate::for_phones`].
pub fn strip_views_for_phones(
    views: &BTreeMap<ViewKey, Built>,
) -> BTreeMap<ViewKey, Built> {
    views
        .iter()
        .map(|(key, built)| (key.clone(), strip_built_for_phones(key, built)))
        .collect()
}

/// Builds a canonical BLAKE3 [`MerkleMap`] over `ViewKey -> Built` entries,
/// stripping computer-only contributions on the fly without allocating an
/// intermediate map.
pub fn views_merkle_map(views: &BTreeMap<ViewKey, Built>) -> MerkleMap {
    let mut map = MerkleMap::new();
    for (key, built) in views {
        let stripped = strip_built_for_phones(key, built);
        let k =
            canonical::encode(key).expect("ViewKey encodes to canonical CBOR");
        let v = canonical::encode(&stripped)
            .expect("Built view encodes to canonical CBOR");
        map.insert(k, v);
    }
    map
}

/// Host-authoritative Class B BLAKE3 Merkle state spanning the three Class B
/// domains (`catalog`, `runs`, `views`) of ADR 0072 §3.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClassBMerkle {
    pub catalog: MerkleMap,
    pub runs: MerkleMap,
    pub views: MerkleMap,
}

impl ClassBMerkle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a phone-visible [`ClassBMerkle`] from `synced` and `views`.
    ///
    /// Computer-only plugin state is stripped and every unordered `HashMap` /
    /// `HashSet` is canonicalized (`BTreeMap` / `BTreeSet` + RFC 8949 §4.2.1
    /// canonical CBOR) so desktop and phone always derive bit-for-bit equal
    /// 32-byte BLAKE3 roots regardless of hash seed or history.
    pub fn from_synced(
        synced: &Synced,
        views: &BTreeMap<ViewKey, Built>,
    ) -> Self {
        Self::from_synced_owned(synced.clone(), views)
    }

    /// Owned counterpart to [`Self::from_synced`], avoiding an extra clone of
    /// `Synced` when the caller already built an owned snapshot.
    pub fn from_synced_owned(
        mut phone_synced: Synced,
        views: &BTreeMap<ViewKey, Built>,
    ) -> Self {
        phone_synced.strip_for_phones();

        let mut catalog = MerkleMap::new();
        insert_cbor(&mut catalog, KEY_CATALOG, &phone_synced.catalog);
        let run_order: Vec<&RunId> =
            phone_synced.runs.iter().map(|r| &r.id).collect();
        insert_cbor(&mut catalog, KEY_RUN_ORDER, &run_order);
        let queued: BTreeMap<&RunId, &Vec<String>> =
            phone_synced.queued.iter().collect();
        insert_cbor(&mut catalog, KEY_QUEUED, &queued);
        let resuming: BTreeMap<&RunId, &RunStatus> =
            phone_synced.resuming.iter().collect();
        insert_cbor(&mut catalog, KEY_RESUMING, &resuming);
        let closed: BTreeSet<&RunId> = phone_synced.closed.iter().collect();
        insert_cbor(&mut catalog, KEY_CLOSED, &closed);
        insert_cbor(&mut catalog, KEY_KEPT_BRANCH, &phone_synced.kept_branch);
        let proposed: BTreeSet<&RunId> = phone_synced.proposed.iter().collect();
        insert_cbor(&mut catalog, KEY_PROPOSED, &proposed);
        let pull_requests: BTreeMap<&RunId, &PullRequest> =
            phone_synced.pull_requests.iter().collect();
        insert_cbor(&mut catalog, KEY_PULL_REQUESTS, &pull_requests);
        let branch_code: BTreeMap<&(RunId, RunId), &CodeState> =
            phone_synced.branch_code.iter().collect();
        insert_cbor(&mut catalog, KEY_BRANCH_CODE, &branch_code);
        insert_cbor(&mut catalog, KEY_QUERY_RESULT, &phone_synced.query_result);
        insert_cbor(&mut catalog, KEY_UI_STATE, &phone_synced.ui_state);
        insert_cbor(
            &mut catalog,
            KEY_PROJECT_WORKSPACES,
            &phone_synced.project_workspaces,
        );

        let mut runs = MerkleMap::new();
        for run in &phone_synced.runs {
            let value = canonical::encode(run)
                .expect("RunView encodes to canonical CBOR");
            runs.insert(run.id.0.as_bytes().to_vec(), value);
        }

        Self {
            catalog,
            runs,
            views: views_merkle_map(views),
        }
    }

    /// Reconstructs a full [`Synced`] from this Merkle replica plus `crdt`.
    pub fn to_synced(
        &self,
        crdt: ClassAState,
    ) -> Result<Synced, CanonicalError> {
        let catalog: Catalog = decode_or_default(&self.catalog, KEY_CATALOG)?;
        let run_order: Vec<RunId> =
            decode_or_default(&self.catalog, KEY_RUN_ORDER)?;
        let queued: BTreeMap<RunId, Vec<String>> =
            decode_or_default(&self.catalog, KEY_QUEUED)?;
        let resuming: BTreeMap<RunId, RunStatus> =
            decode_or_default(&self.catalog, KEY_RESUMING)?;
        let closed: BTreeSet<RunId> =
            decode_or_default(&self.catalog, KEY_CLOSED)?;
        let kept_branch: Option<RunId> =
            decode_or_default(&self.catalog, KEY_KEPT_BRANCH)?;
        let proposed: BTreeSet<RunId> =
            decode_or_default(&self.catalog, KEY_PROPOSED)?;
        let pull_requests: BTreeMap<RunId, PullRequest> =
            decode_or_default(&self.catalog, KEY_PULL_REQUESTS)?;
        let branch_code: BTreeMap<(RunId, RunId), CodeState> =
            decode_or_default(&self.catalog, KEY_BRANCH_CODE)?;
        let query_result: Option<Result<heiko_store::Table, String>> =
            decode_or_default(&self.catalog, KEY_QUERY_RESULT)?;
        let ui_state: UiState = decode_or_default(&self.catalog, KEY_UI_STATE)?;
        let project_workspaces: BTreeMap<ProjectId, ProjectWorkspaceSnapshot> =
            decode_or_default(&self.catalog, KEY_PROJECT_WORKSPACES)?;

        let mut by_id: BTreeMap<RunId, RunView> = BTreeMap::new();
        for (_, bytes) in self.runs.iter() {
            let run: RunView = canonical::decode(bytes)?;
            by_id.insert(run.id.clone(), run);
        }
        let mut runs = Vec::with_capacity(by_id.len());
        for id in run_order {
            if let Some(run) = by_id.remove(&id) {
                runs.push(run);
            }
        }
        runs.extend(by_id.into_values());

        Ok(Synced {
            runs,
            catalog,
            queued: queued.into_iter().collect::<HashMap<_, _>>(),
            resuming: resuming.into_iter().collect::<HashMap<_, _>>(),
            closed: closed.into_iter().collect::<HashSet<_>>(),
            kept_branch,
            proposed: proposed.into_iter().collect::<HashSet<_>>(),
            pull_requests: pull_requests.into_iter().collect::<HashMap<_, _>>(),
            branch_code: branch_code.into_iter().collect::<HashMap<_, _>>(),
            query_result,
            ui_state,
            crdt,
            project_workspaces,
        })
    }

    /// Decodes all cached `ViewKey -> Built` entries stored in `self.views`.
    pub fn views_map(
        &self,
    ) -> Result<BTreeMap<ViewKey, Built>, CanonicalError> {
        let mut out = BTreeMap::new();
        for (k, v) in self.views.iter() {
            let key: ViewKey = canonical::decode(k)?;
            let built: Built = canonical::decode(v)?;
            out.insert(key, built);
        }
        Ok(out)
    }

    pub fn map(&self, domain: Domain) -> &MerkleMap {
        match domain {
            Domain::Catalog => &self.catalog,
            Domain::Runs => &self.runs,
            Domain::Views => &self.views,
        }
    }

    pub fn map_mut(&mut self, domain: Domain) -> &mut MerkleMap {
        match domain {
            Domain::Catalog => &mut self.catalog,
            Domain::Runs => &mut self.runs,
            Domain::Views => &mut self.views,
        }
    }

    /// Host-side handler for a phone's `MerkleProbe`.
    pub fn answer_probe(
        &self,
        domain: Domain,
        prefixes: &[NibblePrefix],
    ) -> Vec<(NibblePrefix, NodeSummary)> {
        let map = self.map(domain);
        prefixes
            .iter()
            .map(|prefix| (prefix.clone(), map.summarize(prefix)))
            .collect()
    }

    /// Host-side handler for a phone's `MerkleFetch`. Returns
    /// `(present_entries, deleted_keys)`.
    pub fn answer_fetch(
        &self,
        domain: Domain,
        keys: &[Vec<u8>],
    ) -> (MerkleEntries, Vec<Vec<u8>>) {
        let map = self.map(domain);
        let mut entries = Vec::new();
        let mut deleted = Vec::new();
        for key in keys {
            match map.get(key) {
                Some(bytes) => entries.push((key.clone(), bytes.to_vec())),
                None => deleted.push(key.clone()),
            }
        }
        (entries, deleted)
    }

    /// Phone-side handler for a host's `MerklePut`.
    pub fn apply_put(
        &mut self,
        domain: Domain,
        entries: Vec<(Vec<u8>, Vec<u8>)>,
        deleted: &[Vec<u8>],
    ) {
        let map = self.map_mut(domain);
        for key in deleted {
            map.remove(key);
        }
        for (key, bytes) in entries {
            map.insert(key, bytes);
        }
    }

    /// Computes the unified 5-domain BLAKE3 [`RootDigest`] commitment
    /// (ADR 0072 §3) combining Class A CRDT state, executed Class C intents,
    /// and the three Class B Merkle maps (`catalog`, `runs`, `views`).
    pub fn root_digest(
        &self,
        crdt: &ClassAState,
        executed_intents: &DotContext,
    ) -> RootDigest {
        let mut phone_crdt = crdt.clone();
        phone_crdt.strip_for_phones(crate::update::computer_only);
        RootDigest {
            crdt_state: phone_crdt.root_hash(),
            intents_ack: canonical::hash_value(executed_intents)
                .expect("DotContext encodes to canonical CBOR"),
            catalog: self.catalog.root(),
            runs: self.runs.root(),
            views: self.views.root(),
        }
    }

    /// Computes per-device [`RootDigest`]s sharing a single `catalog`, `runs`,
    /// and `crdt_state` hash pass across all connected phones, computing each
    /// phone's scoped `intents_ack` and `views` hashes individually so no
    /// phone sees a false empty frontier or another phone's intent state.
    pub fn root_digests_for_devices(
        synced: Synced,
        crdt: &ClassAState,
        per_device: Vec<(String, DotContext, BTreeMap<ViewKey, Built>)>,
    ) -> Vec<(String, RootDigest)> {
        let base = Self::from_synced_owned(synced, &BTreeMap::new())
            .root_digest(crdt, &DotContext::new());
        per_device
            .into_iter()
            .map(|(device, executed_intents, views)| {
                let mut digest = base;
                digest.intents_ack = canonical::hash_value(&executed_intents)
                    .expect("DotContext encodes to canonical CBOR");
                digest.views = views_merkle_map(&views).root();
                (device, digest)
            })
            .collect()
    }
}

fn insert_cbor<T: Serialize + ?Sized>(
    map: &mut MerkleMap,
    key: &[u8],
    value: &T,
) {
    let bytes = canonical::encode(value)
        .expect("Synced field encodes to canonical CBOR");
    map.insert(key.to_vec(), bytes);
}

fn decode_or_default<T: for<'de> Deserialize<'de> + Default>(
    map: &MerkleMap,
    key: &[u8],
) -> Result<T, CanonicalError> {
    match map.get(key) {
        Some(bytes) => canonical::decode(bytes),
        None => Ok(T::default()),
    }
}

/// On-disk offline phone replica persisted atomically as canonical binary CBOR
/// in `replica.cbor` (ADR 0072 §5, zero SQLite in the mobile APK).
///
/// Cold-start loads this file immediately so the phone renders cached runs,
/// transcripts, catalog, Class A edits, and ADR 0046 plugin views in airplane
/// mode before any network connection is established.
const REPLICA_FORMAT_VERSION: u32 = 1;

fn replica_format_version() -> u32 {
    REPLICA_FORMAT_VERSION
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistedReplica {
    #[serde(default = "replica_format_version")]
    pub version: u32,
    /// This phone's monotonic [`HlcClock`] (Class A CRDT state lives once in
    /// `synced.crdt`, avoiding duplicate serialization).
    pub hlc: HlcClock,
    pub synced: Synced,
    pub views: BTreeMap<ViewKey, Built>,
}

impl PersistedReplica {
    /// Creates a versioned [`PersistedReplica`] snapshot.
    pub fn new(
        hlc: HlcClock,
        synced: Synced,
        views: BTreeMap<ViewKey, Built>,
    ) -> Self {
        Self {
            version: REPLICA_FORMAT_VERSION,
            hlc,
            synced,
            views,
        }
    }

    /// Loads `replica.cbor` from `dir`, keeping its clock's time under a
    /// fresh replica id ([`HlcClock::with_fresh_replica`]): the phone may
    /// have minted and sent dots after this file was last written. Returns
    /// `None` if absent or unreadable (backing up corrupt files to
    /// `replica.cbor.corrupt`).
    pub fn load(dir: &Path) -> Option<Self> {
        let path = dir.join(REPLICA_FILE);
        let bytes = std::fs::read(&path).ok()?;
        let mut persisted = match canonical::decode::<Self>(&bytes) {
            Ok(persisted) => persisted,
            Err(error) => {
                heiko_ai::files::backup_corrupt(&path, &error);
                return None;
            }
        };
        persisted.hlc = persisted.hlc.with_fresh_replica();
        Some(persisted)
    }

    /// Atomically persists `replica.cbor` in `dir` with owner-only permissions.
    pub fn store(&self, dir: &Path) -> std::io::Result<()> {
        let bytes = canonical::encode(self)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        heiko_ai::files::write_private(&dir.join(REPLICA_FILE), &bytes)
    }

    /// Async counterpart to [`Self::store`] that performs encoding and `fsync`
    /// off the UI thread (ADR 0028).
    pub async fn store_async(&self, dir: &Path) -> std::io::Result<()> {
        let bytes = canonical::encode(self)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        heiko_ai::files::write_private_async(&dir.join(REPLICA_FILE), &bytes)
            .await
    }

    /// Computes the 5-domain BLAKE3 [`RootDigest`] of this persisted replica.
    pub fn root_digest(&self, executed_intents: &DotContext) -> RootDigest {
        let merkle = ClassBMerkle::from_synced(&self.synced, &self.views);
        merkle.root_digest(&self.synced.crdt, executed_intents)
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_crdt::{dot::ReplicaId, sync::reconcile_merkle_reply};
    use heiko_ui_plugin::wire::{Contributed, Layout, View};
    use serde_json::json;

    use super::*;
    use crate::view::Item;

    fn sample_run(id: &str, text: &str) -> RunView {
        let mut run =
            RunView::new(RunId(id.into()), "title", "coder", "model-a");
        run.items.push(Item::Text(text.into()));
        run
    }

    #[test]
    fn class_b_merkle_round_trips_synced_and_views_deterministically() {
        let mut synced = Synced::default();
        synced.runs.push(sample_run("r1", "hello"));
        synced.runs.push(sample_run("r2", "world"));
        synced.closed.insert(RunId("r2".into()));
        synced.closed.insert(RunId("r1".into()));
        synced.proposed.insert(RunId("r1".into()));
        synced.ui_state.apply(&heiko_ui_plugin::UiEvent {
            plugin: "plugin-a".into(),
            key: "draft".into(),
            value: Some(json!("text")),
        });
        synced.project_workspaces.insert(
            ProjectId("proj-a".into()),
            ProjectWorkspaceSnapshot {
                project: ProjectId("proj-a".into()),
                revision: 3,
                repo_names: vec!["api".into()],
                ..ProjectWorkspaceSnapshot::default()
            },
        );

        let mut views = BTreeMap::new();
        views.insert(
            ViewKey {
                view: View::Point {
                    point: "run.banner".into(),
                    at: heiko_ui_plugin::wire::AtKey::Run {
                        run: RunId("r1".into()),
                    },
                },
                layout: Layout::of(true, 400.),
            },
            Built::Outs {
                outs: vec![Contributed {
                    plugin: "plugin-a".into(),
                    out: heiko_ui_plugin::wire::WireOut::Node(Box::new(
                        heiko_ui_plugin::tree::Node::text("banner"),
                    )),
                }],
            },
        );

        let m1 = ClassBMerkle::from_synced(&synced, &views);
        let restored = m1.to_synced(ClassAState::new()).unwrap();
        assert_eq!(restored, synced);
        assert_eq!(m1.views_map().unwrap(), views);

        // Reversing HashSet insertion order produces the exact same root hash.
        let mut synced2 = synced.clone();
        synced2.closed = [RunId("r1".into()), RunId("r2".into())]
            .into_iter()
            .collect();
        let m2 = ClassBMerkle::from_synced(&synced2, &views);
        assert_eq!(
            m1.root_digest(&ClassAState::new(), &DotContext::new())
                .root_hash(),
            m2.root_digest(&ClassAState::new(), &DotContext::new())
                .root_hash(),
        );
    }

    #[test]
    fn persisted_replica_round_trips_through_canonical_cbor_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let replica = ReplicaId::random();
        let mut synced = Synced::default();
        synced.runs.push(sample_run("r1", "cached offline"));
        let mut hlc = HlcClock::new(replica);
        let stamp = hlc.tick(1000);
        synced.crdt.set_ui(
            "plugin-a",
            "draft",
            Some(json!("offline")),
            replica,
            stamp,
        );
        let mut views = BTreeMap::new();
        views.insert(
            ViewKey {
                view: View::Title {
                    plugin: "plugin-a".into(),
                    page: "home".into(),
                    params: BTreeMap::new(),
                },
                layout: Layout::of(true, 400.),
            },
            Built::Title { title: "ok".into() },
        );
        let persisted = PersistedReplica {
            version: REPLICA_FORMAT_VERSION,
            hlc,
            synced,
            views,
        };
        persisted.store(dir.path()).unwrap();
        let loaded = PersistedReplica::load(dir.path()).unwrap();
        // Everything but the replica id, which is new at each load.
        assert_eq!(loaded.hlc.last().millis, persisted.hlc.last().millis);
        assert_eq!(loaded.hlc.last().logical, persisted.hlc.last().logical);
        assert_ne!(loaded.hlc.replica(), replica);
        assert_eq!(
            PersistedReplica {
                hlc: persisted.hlc,
                ..loaded.clone()
            },
            persisted
        );
        assert_eq!(
            loaded.root_digest(&DotContext::new()).root_hash(),
            persisted.root_digest(&DotContext::new()).root_hash()
        );
    }

    #[hegel::test(test_cases = 100)]
    fn incremental_merkle_sync_fetches_only_changed_runs(tc: TestCase) {
        let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(16));
        let mut base = Synced::default();
        for i in 0..count {
            base.runs.push(sample_run(&format!("run-{i:02}"), "v0"));
        }
        let mut host_synced = base.clone();
        let edits = tc.draw(gs::integers::<usize>().max_value(4));
        let mut expected_keys = BTreeSet::new();
        for e in 0..edits {
            let idx = tc.draw(gs::integers::<usize>().max_value(count - 1));
            host_synced.runs[idx]
                .items
                .push(Item::Text(format!("e{e}")));
            expected_keys
                .insert(host_synced.runs[idx].id.0.as_bytes().to_vec());
        }
        if tc.draw(gs::booleans()) {
            let extra = sample_run("run-new", "fresh");
            expected_keys.insert(extra.id.0.as_bytes().to_vec());
            host_synced.runs.push(extra);
        }

        let host = ClassBMerkle::from_synced(&host_synced, &BTreeMap::new());
        let mut phone = ClassBMerkle::from_synced(&base, &BTreeMap::new());

        let mut fetched_keys = BTreeSet::new();
        for domain in [Domain::Catalog, Domain::Runs, Domain::Views] {
            let mut probes = vec![NibblePrefix::root()];
            while !probes.is_empty() {
                let answers = host.answer_probe(domain, &probes);
                let step =
                    reconcile_merkle_reply(phone.map_mut(domain), &answers);
                if !step.fetch_keys.is_empty() {
                    if domain == Domain::Runs {
                        fetched_keys.extend(step.fetch_keys.iter().cloned());
                    }
                    let (entries, deleted) =
                        host.answer_fetch(domain, &step.fetch_keys);
                    phone.apply_put(domain, entries, &deleted);
                }
                probes = step.next_probes;
            }
        }

        assert_eq!(
            phone.root_digest(&ClassAState::new(), &DotContext::new()),
            host.root_digest(&ClassAState::new(), &DotContext::new()),
        );
        assert_eq!(phone.to_synced(ClassAState::new()).unwrap(), host_synced);
        assert_eq!(
            fetched_keys, expected_keys,
            "runs Merkle sync fetched unchanged runs"
        );
    }

    /// Multi-domain (`Catalog`, `Runs`, `Views`) incremental Merkle sync with
    /// inserts, updates, deletions, duplicated/reordered replies, and
    /// `PersistedReplica` crash/reload converges to identical digests and
    /// never exposes computer-only plugin views.
    #[hegel::test(test_cases = 100)]
    fn multi_domain_merkle_sync_handles_deletions_reordering_and_persistence(
        tc: TestCase,
    ) {
        let make_key = |plugin: &str, page: &str| ViewKey {
            view: View::Title {
                plugin: plugin.into(),
                page: page.into(),
                params: BTreeMap::new(),
            },
            layout: Layout::of(true, 400.),
        };
        let make_view = |label: &str| Built::Title {
            title: label.to_owned(),
        };

        let mut base = Synced::default();
        base.catalog.agent = "coder".into();
        base.catalog.open_projects.push("repo-a".into());
        for i in 0..4 {
            base.runs.push(sample_run(&format!("run-{i}"), "init"));
        }
        let mut base_views = BTreeMap::new();
        base_views.insert(make_key("heiko-issues", "board"), make_view("v0"));
        base_views.insert(make_key("heiko-memory", "notes"), make_view("m0"));

        let mut host_synced = base.clone();
        let mut host_views = base_views.clone();

        // Random mutations across Runs (add/edit/delete), Catalog (add/remove
        // open_projects), and Views (edit/delete/add).
        if tc.draw(gs::booleans()) {
            let rm = tc.draw(gs::integers::<usize>().max_value(3));
            host_synced.runs.remove(rm);
        }
        if tc.draw(gs::booleans()) && !host_synced.runs.is_empty() {
            let idx = tc.draw(
                gs::integers::<usize>().max_value(host_synced.runs.len() - 1),
            );
            host_synced.runs[idx]
                .items
                .push(Item::Text("edited".into()));
        }
        if tc.draw(gs::booleans()) {
            host_synced.runs.push(sample_run("run-added", "new"));
        }
        if tc.draw(gs::booleans()) {
            host_synced.catalog.open_projects.push("repo-b".into());
        }
        if tc.draw(gs::booleans()) {
            host_views.remove(&make_key("heiko-memory", "notes"));
        }
        if tc.draw(gs::booleans()) {
            host_views
                .insert(make_key("heiko-issues", "board"), make_view("v1"));
        }
        let phone_host_views = strip_views_for_phones(&host_views);

        let host = ClassBMerkle::from_synced(&host_synced, &phone_host_views);
        let mut phone = ClassBMerkle::from_synced(&base, &base_views);

        // Reconcile all 3 domains, reversing reply order and applying puts twice
        // (idempotence under duplicate delivery).
        for domain in [Domain::Catalog, Domain::Runs, Domain::Views] {
            let mut probes = vec![NibblePrefix::root()];
            let mut rounds = 0;
            while !probes.is_empty() {
                rounds += 1;
                assert!(
                    rounds <= 32,
                    "probe loop did not terminate for {domain:?}"
                );
                let mut answers = host.answer_probe(domain, &probes);
                if tc.draw(gs::booleans()) {
                    answers.reverse();
                }
                let step =
                    reconcile_merkle_reply(phone.map_mut(domain), &answers);
                if !step.fetch_keys.is_empty() {
                    let (entries, deleted) =
                        host.answer_fetch(domain, &step.fetch_keys);
                    phone.apply_put(domain, entries.clone(), &deleted);
                    if tc.draw(gs::booleans()) {
                        // Duplicate delivery must be idempotent.
                        phone.apply_put(domain, entries, &deleted);
                    }
                }
                probes = step.next_probes;
            }
        }

        assert_eq!(
            phone.root_digest(&ClassAState::new(), &DotContext::new()),
            host.root_digest(&ClassAState::new(), &DotContext::new()),
        );
        let synced_out = phone.to_synced(ClassAState::new()).unwrap();
        let views_out = phone.views_map().unwrap();
        assert_eq!(synced_out, host_synced);
        assert_eq!(views_out, phone_host_views);

        // Crash/reload through PersistedReplica preserves exact root hash.
        let dir = tempfile::tempdir().unwrap();
        let replica = ReplicaId::from_bytes([7; 16]);
        let persisted = PersistedReplica {
            version: REPLICA_FORMAT_VERSION,
            hlc: HlcClock::new(replica),
            synced: synced_out,
            views: views_out,
        };
        persisted.store(dir.path()).unwrap();
        let loaded = PersistedReplica::load(dir.path()).unwrap();
        assert_eq!(
            loaded.root_digest(&DotContext::new()).root_hash(),
            host.root_digest(&ClassAState::new(), &DotContext::new())
                .root_hash(),
        );
    }
}

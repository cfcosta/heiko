//! Class B host-authoritative BLAKE3 Merkle sync and offline phone replica
//! persistence (`replica.cbor`, ADR 0072 Phase 4).
//!
//! Every host-derived piece of phone-visible state (`runs`, `catalog`,
//! auxiliary synced maps, and ADR 0046 `ViewCache` entries) is committed into
//! deterministic, insertion-order-independent BLAKE3 [`MerkleMap`]s over
//! canonical RFC 8949 §4.2.1 CBOR payloads.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    path::Path,
    sync::Arc,
};

use heiko_agent::tool::RunId;
use heiko_crdt::{
    Hash,
    canonical::{self, CanonicalError},
    dot::{DotContext, HlcClock},
    merkle::{MerkleMap, NibblePrefix, NodeSummary, RootDigest},
    sync::{Domain, MerklePutBatch, pack_merkle_puts},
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
    update::HostUpdate,
    view::{CodeState, Item, RunStatus, RunView},
    workspace::Synced,
};

/// Canonical `(key_bytes, cbor_value_bytes)` entries returned by a Merkle fetch.
pub type MerkleEntries = Vec<(Vec<u8>, Vec<u8>)>;

/// File name of a phone's persisted offline replica (canonical binary CBOR).
pub const REPLICA_FILE: &str = "replica.cbor";

/// Maximum number of recent immutable Class B generations retained on the host
/// to answer in-flight Merkle reconciliation rounds without hybrid state.
pub const MAX_RETAINED_GENERATIONS: usize = 8;

const RUN_META_TAG: u8 = b'm';
const RUN_ITEM_TAG: u8 = b'i';

/// Canonical leaf payload for a run's metadata (everything on [`RunView`]
/// except `items`, which are stored as individual [`run_item_key`] leaves so
/// a single-item change transfers only that item).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct RunMetaLeaf {
    run: RunView,
    item_count: usize,
}

/// Canonical `Domain::Runs` Merkle key for a run's metadata leaf.
pub fn run_meta_key(run_id: &RunId) -> Vec<u8> {
    let bytes = run_id.0.as_bytes();
    let mut key = Vec::with_capacity(1 + bytes.len());
    key.push(RUN_META_TAG);
    key.extend_from_slice(bytes);
    key
}

/// Canonical `Domain::Runs` Merkle key for one item inside a run.
pub fn run_item_key(run_id: &RunId, index: usize) -> Vec<u8> {
    let bytes = run_id.0.as_bytes();
    let mut key = Vec::with_capacity(1 + 4 + bytes.len() + 4);
    key.push(RUN_ITEM_TAG);
    key.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    key.extend_from_slice(bytes);
    key.extend_from_slice(&(index as u32).to_be_bytes());
    key
}

fn parse_run_item_key(key: &[u8]) -> Option<(RunId, usize)> {
    if key.len() < 1 + 4 + 4 || key[0] != RUN_ITEM_TAG {
        return None;
    }
    let id_len = u32::from_be_bytes(key[1..5].try_into().ok()?) as usize;
    if key.len() != 1 + 4 + id_len + 4 {
        return None;
    }
    let id_str = std::str::from_utf8(&key[5..5 + id_len]).ok()?;
    let idx =
        u32::from_be_bytes(key[5 + id_len..5 + id_len + 4].try_into().ok()?)
            as usize;
    Some((RunId(id_str.into()), idx))
}

fn run_meta_only(run: &RunView) -> RunView {
    let mut meta = run.clone();
    meta.items.clear();
    meta
}

fn encode_run_meta_leaf(run: &RunView, item_count: usize) -> Vec<u8> {
    let leaf = RunMetaLeaf {
        run: run_meta_only(run),
        item_count,
    };
    canonical::encode(&leaf).expect("RunMetaLeaf encodes to canonical CBOR")
}

fn encode_run_item_leaf(item: &Item) -> Vec<u8> {
    canonical::encode(item).expect("Item encodes to canonical CBOR")
}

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
            let meta_bytes = encode_run_meta_leaf(run, run.items.len());
            runs.insert(run_meta_key(&run.id), meta_bytes);
            for (idx, item) in run.items.iter().enumerate() {
                runs.insert(
                    run_item_key(&run.id, idx),
                    encode_run_item_leaf(item),
                );
            }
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

        let mut metas: BTreeMap<RunId, (RunView, usize)> = BTreeMap::new();
        let mut items_by_run: BTreeMap<RunId, BTreeMap<usize, Item>> =
            BTreeMap::new();
        for (key, bytes) in self.runs.iter() {
            match key.first().copied() {
                Some(RUN_META_TAG) => {
                    let meta: RunMetaLeaf = canonical::decode(bytes)?;
                    if key != run_meta_key(&meta.run.id).as_slice() {
                        return Err(CanonicalError::Decode(
                            "run meta key does not match RunMetaLeaf.run.id"
                                .into(),
                        ));
                    }
                    metas.insert(
                        meta.run.id.clone(),
                        (meta.run, meta.item_count),
                    );
                }
                Some(RUN_ITEM_TAG) => {
                    let (run_id, idx) =
                        parse_run_item_key(key).ok_or_else(|| {
                            CanonicalError::Decode(
                                "malformed run item Merkle key".into(),
                            )
                        })?;
                    let item: Item = canonical::decode(bytes)?;
                    items_by_run.entry(run_id).or_default().insert(idx, item);
                }
                _ => {
                    return Err(CanonicalError::Decode(
                        "unknown Domain::Runs Merkle key tag".into(),
                    ));
                }
            }
        }
        let mut by_id: BTreeMap<RunId, RunView> = BTreeMap::new();
        for (run_id, (mut run, item_count)) in metas {
            let mut item_map = items_by_run.remove(&run_id).unwrap_or_default();
            if item_map.len() != item_count {
                return Err(CanonicalError::Decode(format!(
                    "run {} item count mismatch: expected {item_count}, got {}",
                    run_id.0,
                    item_map.len()
                )));
            }
            run.items = Vec::with_capacity(item_count);
            for idx in 0..item_count {
                let item = item_map.remove(&idx).ok_or_else(|| {
                    CanonicalError::Decode(format!(
                        "run {} missing item index {idx}",
                        run_id.0
                    ))
                })?;
                run.items.push(item);
            }
            by_id.insert(run_id, run);
        }
        if !items_by_run.is_empty() {
            return Err(CanonicalError::Decode(
                "orphan run item leaf without matching run meta leaf".into(),
            ));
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

    /// Host-side handler for a pinned `MerkleFetch`, packing present entries
    /// into one or more [`MerklePutBatch`] frames whose encoded
    /// `HostUpdate::MerklePut` CBOR size stays within `max_frame_bytes`
    /// (splitting oversize single values into [`heiko_crdt::MerkleChunk`]s).
    pub fn answer_fetch_bounded(
        &self,
        generation: u64,
        domain: Domain,
        target_root: Hash,
        keys: &[Vec<u8>],
        max_frame_bytes: usize,
    ) -> (Vec<MerklePutBatch>, Vec<Vec<u8>>) {
        answer_map_fetch_bounded(
            self.map(domain),
            generation,
            domain,
            target_root,
            keys,
            max_frame_bytes,
        )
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

fn answer_map_fetch_bounded(
    map: &MerkleMap,
    generation: u64,
    domain: Domain,
    target_root: Hash,
    keys: &[Vec<u8>],
    max_frame_bytes: usize,
) -> (Vec<MerklePutBatch>, Vec<Vec<u8>>) {
    let mut entries = Vec::new();
    let mut deleted = Vec::new();
    for key in keys {
        match map.get(key) {
            Some(bytes) => entries.push((key.clone(), bytes.to_vec())),
            None => deleted.push(key.clone()),
        }
    }
    let batches = pack_merkle_puts(entries, max_frame_bytes, |ents, chks| {
        let frame = HostUpdate::MerklePut {
            generation,
            domain,
            target_root,
            entries: ents.to_vec(),
            chunks: chks.to_vec(),
            deleted: Vec::new(),
        };
        canonical::encode_wire(&frame)
            .expect("HostUpdate::MerklePut encodes to CBOR")
            .len()
    });
    (batches, deleted)
}

/// Deterministic counters for [`ClassBMerkleIndex`] local work (issue #82).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClassBMerkleMetrics {
    pub runs_meta_encoded: u64,
    pub runs_items_encoded: u64,
    pub catalog_fields_encoded: u64,
    pub views_encoded: u64,
    pub snapshot_generations_published: u64,
}

/// One immutable host Class B generation retained to answer in-flight pinned
/// `MerkleProbe` and `MerkleFetch` rounds without mixing revisions.
#[derive(Debug, Clone)]
struct RetainedGeneration {
    generation: u64,
    catalog: Arc<MerkleMap>,
    runs: Arc<MerkleMap>,
    views_by_device: HashMap<String, Arc<MerkleMap>>,
}

#[derive(Debug, Clone)]
struct CachedCatalogFields {
    raw_catalog: Catalog,
    run_order: Vec<RunId>,
    queued: BTreeMap<RunId, Vec<String>>,
    resuming: BTreeMap<RunId, RunStatus>,
    closed: BTreeSet<RunId>,
    kept_branch: Option<RunId>,
    proposed: BTreeSet<RunId>,
    pull_requests: BTreeMap<RunId, PullRequest>,
    branch_code: BTreeMap<(RunId, RunId), CodeState>,
    query_result: Option<Result<heiko_store::Table, String>>,
    raw_ui_state: UiState,
    project_workspaces: BTreeMap<ProjectId, ProjectWorkspaceSnapshot>,
}

#[derive(Debug, Clone)]
struct CachedRun {
    raw_meta: RunView,
    items: Vec<Item>,
}

#[derive(Debug, Clone, Default)]
struct CachedDeviceViews {
    raw_views: BTreeMap<ViewKey, Built>,
    merkle: Arc<MerkleMap>,
}

/// Incremental, generation-pinned host Class B BLAKE3 Merkle index (issues
/// #78 and #82).
///
/// Reuses the shared `catalog` and `runs` [`MerkleMap`]s and per-device
/// `views` [`MerkleMap`]s across heartbeats and reconciliation requests,
/// canonical-encoding only fields/items/views that actually changed, and
/// retaining the last [`MAX_RETAINED_GENERATIONS`] immutable snapshots so
/// in-flight phone probes and fetches never observe hybrid state.
#[derive(Debug, Default)]
pub struct ClassBMerkleIndex {
    generation: u64,
    catalog: MerkleMap,
    runs: MerkleMap,
    cached_catalog: Option<CachedCatalogFields>,
    cached_runs: BTreeMap<RunId, CachedRun>,
    device_views: HashMap<String, CachedDeviceViews>,
    retained: VecDeque<RetainedGeneration>,
    metrics: ClassBMerkleMetrics,
}

impl ClassBMerkleIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn metrics(&self) -> &ClassBMerkleMetrics {
        &self.metrics
    }

    pub fn reset_metrics(&mut self) {
        self.metrics = ClassBMerkleMetrics::default();
    }

    /// Removes cached view state for a disconnected/forgotten device.
    pub fn invalidate_device(&mut self, device: &str) {
        self.device_views.remove(device);
    }

    /// Incrementally updates the shared `catalog` and `runs` Merkle maps from
    /// `synced`, canonical-encoding only fields, run headers, and run items
    /// that actually changed. Publishes a new immutable generation only when
    /// at least one leaf changed (or on initial publication).
    pub fn sync_shared(&mut self, synced: &Synced) -> u64 {
        let mut changed = false;

        // 1. Incremental `catalog` domain update.
        let run_order: Vec<RunId> =
            synced.runs.iter().map(|r| r.id.clone()).collect();
        let queued: BTreeMap<RunId, Vec<String>> = synced
            .queued
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let resuming: BTreeMap<RunId, RunStatus> = synced
            .resuming
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let closed: BTreeSet<RunId> = synced.closed.iter().cloned().collect();
        let proposed: BTreeSet<RunId> =
            synced.proposed.iter().cloned().collect();
        let pull_requests: BTreeMap<RunId, PullRequest> = synced
            .pull_requests
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let branch_code: BTreeMap<(RunId, RunId), CodeState> = synced
            .branch_code
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        if let Some(prev) = &mut self.cached_catalog {
            if prev.raw_catalog != synced.catalog {
                let mut stripped = synced.catalog.clone();
                stripped.strip_for_phones();
                insert_cbor(&mut self.catalog, KEY_CATALOG, &stripped);
                self.metrics.catalog_fields_encoded += 1;
                prev.raw_catalog = synced.catalog.clone();
                changed = true;
            }
            if prev.run_order != run_order {
                insert_cbor(&mut self.catalog, KEY_RUN_ORDER, &run_order);
                self.metrics.catalog_fields_encoded += 1;
                prev.run_order = run_order;
                changed = true;
            }
            if prev.queued != queued {
                insert_cbor(&mut self.catalog, KEY_QUEUED, &queued);
                self.metrics.catalog_fields_encoded += 1;
                prev.queued = queued;
                changed = true;
            }
            if prev.resuming != resuming {
                insert_cbor(&mut self.catalog, KEY_RESUMING, &resuming);
                self.metrics.catalog_fields_encoded += 1;
                prev.resuming = resuming;
                changed = true;
            }
            if prev.closed != closed {
                insert_cbor(&mut self.catalog, KEY_CLOSED, &closed);
                self.metrics.catalog_fields_encoded += 1;
                prev.closed = closed;
                changed = true;
            }
            if prev.kept_branch != synced.kept_branch {
                insert_cbor(
                    &mut self.catalog,
                    KEY_KEPT_BRANCH,
                    &synced.kept_branch,
                );
                self.metrics.catalog_fields_encoded += 1;
                prev.kept_branch = synced.kept_branch.clone();
                changed = true;
            }
            if prev.proposed != proposed {
                insert_cbor(&mut self.catalog, KEY_PROPOSED, &proposed);
                self.metrics.catalog_fields_encoded += 1;
                prev.proposed = proposed;
                changed = true;
            }
            if prev.pull_requests != pull_requests {
                insert_cbor(
                    &mut self.catalog,
                    KEY_PULL_REQUESTS,
                    &pull_requests,
                );
                self.metrics.catalog_fields_encoded += 1;
                prev.pull_requests = pull_requests;
                changed = true;
            }
            if prev.branch_code != branch_code {
                insert_cbor(&mut self.catalog, KEY_BRANCH_CODE, &branch_code);
                self.metrics.catalog_fields_encoded += 1;
                prev.branch_code = branch_code;
                changed = true;
            }
            if prev.query_result != synced.query_result {
                insert_cbor(
                    &mut self.catalog,
                    KEY_QUERY_RESULT,
                    &synced.query_result,
                );
                self.metrics.catalog_fields_encoded += 1;
                prev.query_result = synced.query_result.clone();
                changed = true;
            }
            if prev.raw_ui_state != synced.ui_state {
                let mut stripped = synced.ui_state.clone();
                crate::update::strip_ui_state(&mut stripped);
                insert_cbor(&mut self.catalog, KEY_UI_STATE, &stripped);
                self.metrics.catalog_fields_encoded += 1;
                prev.raw_ui_state = synced.ui_state.clone();
                changed = true;
            }
            if prev.project_workspaces != synced.project_workspaces {
                insert_cbor(
                    &mut self.catalog,
                    KEY_PROJECT_WORKSPACES,
                    &synced.project_workspaces,
                );
                self.metrics.catalog_fields_encoded += 1;
                prev.project_workspaces = synced.project_workspaces.clone();
                changed = true;
            }
        } else {
            let mut stripped_catalog = synced.catalog.clone();
            stripped_catalog.strip_for_phones();
            insert_cbor(&mut self.catalog, KEY_CATALOG, &stripped_catalog);
            insert_cbor(&mut self.catalog, KEY_RUN_ORDER, &run_order);
            insert_cbor(&mut self.catalog, KEY_QUEUED, &queued);
            insert_cbor(&mut self.catalog, KEY_RESUMING, &resuming);
            insert_cbor(&mut self.catalog, KEY_CLOSED, &closed);
            insert_cbor(
                &mut self.catalog,
                KEY_KEPT_BRANCH,
                &synced.kept_branch,
            );
            insert_cbor(&mut self.catalog, KEY_PROPOSED, &proposed);
            insert_cbor(&mut self.catalog, KEY_PULL_REQUESTS, &pull_requests);
            insert_cbor(&mut self.catalog, KEY_BRANCH_CODE, &branch_code);
            insert_cbor(
                &mut self.catalog,
                KEY_QUERY_RESULT,
                &synced.query_result,
            );
            let mut stripped_ui = synced.ui_state.clone();
            crate::update::strip_ui_state(&mut stripped_ui);
            insert_cbor(&mut self.catalog, KEY_UI_STATE, &stripped_ui);
            insert_cbor(
                &mut self.catalog,
                KEY_PROJECT_WORKSPACES,
                &synced.project_workspaces,
            );
            self.metrics.catalog_fields_encoded += 12;
            self.cached_catalog = Some(CachedCatalogFields {
                raw_catalog: synced.catalog.clone(),
                run_order,
                queued,
                resuming,
                closed,
                kept_branch: synced.kept_branch.clone(),
                proposed,
                pull_requests,
                branch_code,
                query_result: synced.query_result.clone(),
                raw_ui_state: synced.ui_state.clone(),
                project_workspaces: synced.project_workspaces.clone(),
            });
            changed = true;
        }

        // 2. Incremental `runs` domain update (per-run meta + per-item leaves).
        let live_ids: BTreeSet<&RunId> =
            synced.runs.iter().map(|r| &r.id).collect();
        let removed_ids: Vec<RunId> = self
            .cached_runs
            .keys()
            .filter(|id| !live_ids.contains(*id))
            .cloned()
            .collect();
        for id in removed_ids {
            if let Some(old) = self.cached_runs.remove(&id) {
                self.runs.remove(&run_meta_key(&id));
                for idx in 0..old.items.len() {
                    self.runs.remove(&run_item_key(&id, idx));
                }
                changed = true;
            }
        }

        for run in &synced.runs {
            let raw_meta = run_meta_only(run);
            match self.cached_runs.get_mut(&run.id) {
                Some(prev) => {
                    let meta_changed = prev.raw_meta != raw_meta
                        || prev.items.len() != run.items.len();
                    if meta_changed {
                        let mut stripped = raw_meta.clone();
                        stripped.strip_for_phones();
                        self.runs.insert(
                            run_meta_key(&run.id),
                            encode_run_meta_leaf(&stripped, run.items.len()),
                        );
                        self.metrics.runs_meta_encoded += 1;
                        prev.raw_meta = raw_meta;
                        changed = true;
                    }
                    // Update changed or appended items.
                    for (idx, item) in run.items.iter().enumerate() {
                        if prev.items.get(idx) != Some(item) {
                            self.runs.insert(
                                run_item_key(&run.id, idx),
                                encode_run_item_leaf(item),
                            );
                            self.metrics.runs_items_encoded += 1;
                            changed = true;
                        }
                    }
                    // Remove truncated tail items.
                    if run.items.len() < prev.items.len() {
                        for idx in run.items.len()..prev.items.len() {
                            self.runs.remove(&run_item_key(&run.id, idx));
                        }
                        changed = true;
                    }
                    if prev.items != run.items {
                        prev.items = run.items.clone();
                    }
                }
                None => {
                    let mut stripped = raw_meta.clone();
                    stripped.strip_for_phones();
                    self.runs.insert(
                        run_meta_key(&run.id),
                        encode_run_meta_leaf(&stripped, run.items.len()),
                    );
                    self.metrics.runs_meta_encoded += 1;
                    for (idx, item) in run.items.iter().enumerate() {
                        self.runs.insert(
                            run_item_key(&run.id, idx),
                            encode_run_item_leaf(item),
                        );
                        self.metrics.runs_items_encoded += 1;
                    }
                    self.cached_runs.insert(
                        run.id.clone(),
                        CachedRun {
                            raw_meta,
                            items: run.items.clone(),
                        },
                    );
                    changed = true;
                }
            }
        }

        if changed || self.generation == 0 {
            self.publish_generation();
        }
        self.generation
    }

    fn publish_generation(&mut self) {
        self.generation += 1;
        self.metrics.snapshot_generations_published += 1;
        let views_by_device = self
            .device_views
            .iter()
            .map(|(dev, cached)| (dev.clone(), Arc::clone(&cached.merkle)))
            .collect();
        self.retained.push_back(RetainedGeneration {
            generation: self.generation,
            catalog: Arc::new(self.catalog.clone()),
            runs: Arc::new(self.runs.clone()),
            views_by_device,
        });
        while self.retained.len() > MAX_RETAINED_GENERATIONS {
            self.retained.pop_front();
        }
    }

    /// Incrementally updates `device`'s scoped `views` [`MerkleMap`], encoding
    /// only added or modified `ViewKey -> Built` entries.
    fn sync_device_views(
        &mut self,
        device: &str,
        views: &BTreeMap<ViewKey, Built>,
    ) -> (Arc<MerkleMap>, bool) {
        let entry = self.device_views.entry(device.to_owned()).or_default();
        if entry.raw_views == *views {
            return (Arc::clone(&entry.merkle), false);
        }

        let mut next_map = (*entry.merkle).clone();
        // Remove deleted view keys.
        for old_key in entry.raw_views.keys() {
            if !views.contains_key(old_key) {
                let k = canonical::encode(old_key)
                    .expect("ViewKey encodes to canonical CBOR");
                next_map.remove(&k);
            }
        }
        // Insert added or changed view keys.
        for (key, built) in views {
            if entry.raw_views.get(key) != Some(built) {
                let stripped = strip_built_for_phones(key, built);
                let k = canonical::encode(key)
                    .expect("ViewKey encodes to canonical CBOR");
                let v = canonical::encode(&stripped)
                    .expect("Built view encodes to canonical CBOR");
                next_map.insert(k, v);
                self.metrics.views_encoded += 1;
            }
        }
        entry.raw_views = views.clone();
        let arc = Arc::new(next_map);
        entry.merkle = Arc::clone(&arc);
        (arc, true)
    }

    /// Computes per-device `(device, generation, RootDigest)` triples using the
    /// incremental index without re-encoding unchanged runs, catalog fields, or
    /// device views.
    pub fn root_digests_for_devices(
        &mut self,
        synced: &Synced,
        crdt: &ClassAState,
        per_device: Vec<(String, DotContext, BTreeMap<ViewKey, Built>)>,
    ) -> Vec<(String, u64, RootDigest)> {
        let gen_before = self.generation;
        self.sync_shared(synced);
        let shared_bumped = self.generation != gen_before;

        let mut any_views_changed = false;
        let mut device_arcs: Vec<(String, DotContext, Arc<MerkleMap>)> =
            Vec::with_capacity(per_device.len());
        for (device, executed_intents, views) in per_device {
            let (arc, changed) = self.sync_device_views(&device, &views);
            any_views_changed |= changed;
            device_arcs.push((device, executed_intents, arc));
        }

        if any_views_changed && !shared_bumped {
            // Bump generation sharing O(1) Arc clones of catalog & runs so the
            // new views root is immutably pinned under its own generation.
            let (catalog_arc, runs_arc) = self
                .retained
                .back()
                .map(|g| (Arc::clone(&g.catalog), Arc::clone(&g.runs)))
                .unwrap_or_else(|| {
                    (
                        Arc::new(self.catalog.clone()),
                        Arc::new(self.runs.clone()),
                    )
                });
            self.generation += 1;
            self.metrics.snapshot_generations_published += 1;
            let views_map = self
                .device_views
                .iter()
                .map(|(dev, cached)| (dev.clone(), Arc::clone(&cached.merkle)))
                .collect();
            self.retained.push_back(RetainedGeneration {
                generation: self.generation,
                catalog: catalog_arc,
                runs: runs_arc,
                views_by_device: views_map,
            });
            while self.retained.len() > MAX_RETAINED_GENERATIONS {
                self.retained.pop_front();
            }
        } else if let Some(latest) = self.retained.back_mut() {
            for (device, _, arc) in &device_arcs {
                latest
                    .views_by_device
                    .insert(device.clone(), Arc::clone(arc));
            }
        }

        let mut phone_crdt = crdt.clone();
        phone_crdt.strip_for_phones(crate::update::computer_only);
        let crdt_state = phone_crdt.root_hash();
        let catalog_root = self.catalog.root();
        let runs_root = self.runs.root();
        let gen_id = self.generation;

        device_arcs
            .into_iter()
            .map(|(device, executed_intents, views_arc)| {
                let intents_ack = canonical::hash_value(&executed_intents)
                    .expect("DotContext encodes to canonical CBOR");
                let digest = RootDigest {
                    crdt_state,
                    intents_ack,
                    catalog: catalog_root,
                    runs: runs_root,
                    views: views_arc.root(),
                };
                (device, gen_id, digest)
            })
            .collect()
    }

    fn pinned_map(
        &self,
        device: &str,
        generation: u64,
        domain: Domain,
        target_root: Hash,
    ) -> Option<&MerkleMap> {
        let snap = self.retained.iter().find(|g| g.generation == generation)?;
        let map: &MerkleMap = match domain {
            Domain::Catalog => &snap.catalog,
            Domain::Runs => &snap.runs,
            Domain::Views => snap.views_by_device.get(device)?.as_ref(),
        };
        (map.root() == target_root).then_some(map)
    }

    /// Answers a `MerkleProbe` strictly from the pinned immutable `generation`
    /// snapshot (zero encoding, zero rebuild). Returns `None` if `generation`
    /// was evicted or `target_root` does not match that generation.
    pub fn answer_probe_pinned(
        &self,
        device: &str,
        generation: u64,
        domain: Domain,
        target_root: Hash,
        prefixes: &[NibblePrefix],
    ) -> Option<Vec<(NibblePrefix, NodeSummary)>> {
        let map = self.pinned_map(device, generation, domain, target_root)?;
        Some(
            prefixes
                .iter()
                .map(|prefix| (prefix.clone(), map.summarize(prefix)))
                .collect(),
        )
    }

    /// Answers a `MerkleFetch` strictly from the pinned immutable `generation`
    /// snapshot, packing replies within `max_frame_bytes` (zero rebuild).
    /// Returns `None` if `generation` was evicted or `target_root` mismatches.
    pub fn answer_fetch_pinned(
        &self,
        device: &str,
        generation: u64,
        domain: Domain,
        target_root: Hash,
        keys: &[Vec<u8>],
        max_frame_bytes: usize,
    ) -> Option<(Vec<MerklePutBatch>, Vec<Vec<u8>>)> {
        let map = self.pinned_map(device, generation, domain, target_root)?;
        Some(answer_map_fetch_bounded(
            map,
            generation,
            domain,
            target_root,
            keys,
            max_frame_bytes,
        ))
    }

    /// Builds a [`ClassBMerkle`] view of the latest generation for `device`
    /// (O(1) clone of cached maps, zero re-encoding on unchanged state).
    pub fn class_b_merkle_for(
        &mut self,
        synced: &Synced,
        device: &str,
        views: &BTreeMap<ViewKey, Built>,
    ) -> ClassBMerkle {
        self.sync_shared(synced);
        let (views_arc, _) = self.sync_device_views(device, views);
        ClassBMerkle {
            catalog: self.catalog.clone(),
            runs: self.runs.clone(),
            views: (*views_arc).clone(),
        }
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
    #[serde(
        default,
        skip_serializing_if = "heiko_ui_client::release::NoticeHistory::is_empty"
    )]
    pub client_release: heiko_ui_client::release::NoticeHistory,
    #[serde(
        default,
        skip_serializing_if = "crate::client_graph_replica::Replica::is_empty"
    )]
    pub client_graph: crate::client_graph_replica::Replica,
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
            client_release: Default::default(),
            client_graph: Default::default(),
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
        persisted.client_release.validate();
        persisted.client_graph.validate();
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
mod release_tests;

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
            client_release: Default::default(),
            client_graph: Default::default(),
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
            let item_idx = host_synced.runs[idx].items.len();
            host_synced.runs[idx]
                .items
                .push(Item::Text(format!("e{e}")));
            expected_keys.insert(run_meta_key(&host_synced.runs[idx].id));
            expected_keys
                .insert(run_item_key(&host_synced.runs[idx].id, item_idx));
        }
        if tc.draw(gs::booleans()) {
            let extra = sample_run("run-new", "fresh");
            expected_keys.insert(run_meta_key(&extra.id));
            expected_keys.insert(run_item_key(&extra.id, 0));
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
            client_release: Default::default(),
            client_graph: Default::default(),
        };
        persisted.store(dir.path()).unwrap();
        let loaded = PersistedReplica::load(dir.path()).unwrap();
        assert_eq!(
            loaded.root_digest(&DotContext::new()).root_hash(),
            host.root_digest(&ClassAState::new(), &DotContext::new())
                .root_hash(),
        );
    }

    // -----------------------------------------------------------------------
    // Issue #82: Incremental ClassBMerkleIndex reuse & deterministic budgets
    // -----------------------------------------------------------------------

    #[test]
    fn class_b_merkle_index_reuses_unchanged_runs_and_pinned_snapshots() {
        let mut synced = Synced::default();
        for r in 0..40 {
            let mut run = RunView::new(
                RunId(format!("run-{r:02}").into()),
                format!("Run {r}"),
                "coder",
                "model-a",
            );
            for i in 0..10 {
                run.items.push(Item::Text(format!("run {r} item {i}")));
            }
            synced.runs.push(run);
        }
        let mut views = BTreeMap::new();
        views.insert(
            ViewKey {
                view: View::Title {
                    plugin: "heiko-issues".into(),
                    page: "board".into(),
                    params: BTreeMap::new(),
                },
                layout: Layout::of(true, 400.),
            },
            Built::Title { title: "v0".into() },
        );

        let mut index = ClassBMerkleIndex::new();
        let initial = index.root_digests_for_devices(
            &synced,
            &synced.crdt,
            vec![("phone-1".into(), DotContext::new(), views.clone())],
        );
        let (_, gen1, root1) = initial[0];
        assert_eq!(gen1, 1);

        // 1. Unchanged heartbeat: ZERO encodings, same generation!
        index.reset_metrics();
        let second = index.root_digests_for_devices(
            &synced,
            &synced.crdt,
            vec![("phone-1".into(), DotContext::new(), views.clone())],
        );
        assert_eq!(second[0].1, gen1);
        assert_eq!(second[0].2, root1);
        assert_eq!(index.metrics().runs_meta_encoded, 0);
        assert_eq!(index.metrics().runs_items_encoded, 0);
        assert_eq!(index.metrics().catalog_fields_encoded, 0);
        assert_eq!(index.metrics().views_encoded, 0);
        assert_eq!(index.metrics().snapshot_generations_published, 0);

        // 2. Answering one prefix and one key from pinned generation: ZERO encodings!
        let ans = index
            .answer_probe_pinned(
                "phone-1",
                gen1,
                Domain::Runs,
                root1.runs,
                &[NibblePrefix::root()],
            )
            .expect("pinned generation retained");
        assert_eq!(ans.len(), 1);
        let (batches, deleted) = index
            .answer_fetch_pinned(
                "phone-1",
                gen1,
                Domain::Runs,
                root1.runs,
                &[run_item_key(&RunId("run-05".into()), 3)],
                heiko_crdt::DEFAULT_MERKLE_PUT_BUDGET,
            )
            .expect("pinned fetch retained");
        assert_eq!(batches.len(), 1);
        assert!(deleted.is_empty());
        assert_eq!(index.metrics().runs_meta_encoded, 0);
        assert_eq!(index.metrics().runs_items_encoded, 0);

        // 3. Mutate ONE item in ONE run out of 40 runs (400 items):
        //    only 1 item encoded, 0 metas encoded, 0 catalog fields encoded!
        synced.runs[17].items[4] = Item::Text("edited-item-4".into());
        let third = index.root_digests_for_devices(
            &synced,
            &synced.crdt,
            vec![("phone-1".into(), DotContext::new(), views.clone())],
        );
        let (_, gen2, root2) = third[0];
        assert_eq!(gen2, 2);
        assert_ne!(root2.runs, root1.runs);
        assert_eq!(root2.catalog, root1.catalog);
        assert_eq!(root2.views, root1.views);
        assert_eq!(index.metrics().runs_meta_encoded, 0);
        assert_eq!(index.metrics().runs_items_encoded, 1);
        assert_eq!(index.metrics().catalog_fields_encoded, 0);
        assert_eq!(index.metrics().views_encoded, 0);

        // Full rebuild oracle matches bit-for-bit.
        let full = ClassBMerkle::from_synced(&synced, &views)
            .root_digest(&synced.crdt, &DotContext::new());
        assert_eq!(root2, full);
    }

    #[hegel::test(test_cases = 100)]
    fn class_b_merkle_index_matches_full_rebuild_over_random_mutations(
        tc: TestCase,
    ) {
        let make_key = |idx: u8| ViewKey {
            view: View::Title {
                plugin: "heiko-issues".into(),
                page: format!("p-{idx}"),
                params: BTreeMap::new(),
            },
            layout: Layout::of(true, 400.),
        };

        let mut synced = Synced::default();
        let mut views_a: BTreeMap<ViewKey, Built> = BTreeMap::new();
        let mut views_b: BTreeMap<ViewKey, Built> = BTreeMap::new();
        let mut index = ClassBMerkleIndex::new();

        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(25));
        for step in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(6)) {
                0 => {
                    // Add or append to a run.
                    let rid = RunId(
                        format!(
                            "r-{}",
                            tc.draw(gs::integers::<u8>().max_value(5))
                        )
                        .into(),
                    );
                    if let Some(run) =
                        synced.runs.iter_mut().find(|r| r.id == rid)
                    {
                        run.items.push(Item::Text(format!("s{step}")));
                    } else {
                        synced
                            .runs
                            .push(sample_run(&rid.0, &format!("init-{step}")));
                    }
                }
                1 => {
                    // Edit an existing item in place.
                    if !synced.runs.is_empty() {
                        let r = tc.draw(
                            gs::integers::<usize>()
                                .max_value(synced.runs.len() - 1),
                        );
                        if !synced.runs[r].items.is_empty() {
                            let i = tc.draw(
                                gs::integers::<usize>()
                                    .max_value(synced.runs[r].items.len() - 1),
                            );
                            synced.runs[r].items[i] =
                                Item::Text(format!("edit-{step}"));
                        }
                    }
                }
                2 => {
                    // Truncate or remove a run.
                    if !synced.runs.is_empty() {
                        let r = tc.draw(
                            gs::integers::<usize>()
                                .max_value(synced.runs.len() - 1),
                        );
                        if tc.draw(gs::booleans())
                            && !synced.runs[r].items.is_empty()
                        {
                            synced.runs[r].items.pop();
                        } else {
                            synced.runs.remove(r);
                        }
                    }
                }
                3 => {
                    // Catalog / closed mutation.
                    let rid = RunId(
                        format!(
                            "r-{}",
                            tc.draw(gs::integers::<u8>().max_value(5))
                        )
                        .into(),
                    );
                    if tc.draw(gs::booleans()) {
                        synced.closed.insert(rid);
                    } else {
                        synced.closed.remove(&rid);
                    }
                }
                4 => {
                    // Device A view scope change.
                    let vk =
                        make_key(tc.draw(gs::integers::<u8>().max_value(3)));
                    if tc.draw(gs::booleans()) {
                        views_a.insert(
                            vk,
                            Built::Title {
                                title: format!("a-{step}"),
                            },
                        );
                    } else {
                        views_a.remove(&vk);
                    }
                }
                5 => {
                    // Device B view scope change.
                    let vk =
                        make_key(tc.draw(gs::integers::<u8>().max_value(3)));
                    if tc.draw(gs::booleans()) {
                        views_b.insert(
                            vk,
                            Built::Title {
                                title: format!("b-{step}"),
                            },
                        );
                    } else {
                        views_b.remove(&vk);
                    }
                }
                _ => {
                    // Device invalidation / reconnect.
                    index.invalidate_device("dev-b");
                }
            }

            let digests = index.root_digests_for_devices(
                &synced,
                &synced.crdt,
                vec![
                    ("dev-a".into(), DotContext::new(), views_a.clone()),
                    ("dev-b".into(), DotContext::new(), views_b.clone()),
                ],
            );
            for (dev, gen_id, got) in digests {
                let views = if dev == "dev-a" { &views_a } else { &views_b };
                let full = ClassBMerkle::from_synced(&synced, views);
                let expected =
                    full.root_digest(&synced.crdt, &DotContext::new());
                assert_eq!(
                    got, expected,
                    "step {step} {dev} root digest diverged"
                );
                for domain in [Domain::Catalog, Domain::Runs, Domain::Views] {
                    let target = match domain {
                        Domain::Catalog => got.catalog,
                        Domain::Runs => got.runs,
                        Domain::Views => got.views,
                    };
                    let pinned = index
                        .answer_probe_pinned(
                            &dev,
                            gen_id,
                            domain,
                            target,
                            &[NibblePrefix::root()],
                        )
                        .expect("current generation must be retained");
                    assert_eq!(
                        pinned,
                        full.answer_probe(domain, &[NibblePrefix::root()])
                    );
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Issue #83: Sub-run granularity & bounded Merkle fetch bytes
    // -----------------------------------------------------------------------

    #[test]
    fn one_item_change_in_large_run_transfers_sub_run_bytes_and_caps_oversize()
    {
        let mut base = Synced::default();
        let mut long_run = RunView::new(
            RunId("long-run".into()),
            "Long Run",
            "coder",
            "model-a",
        );
        for i in 0..120 {
            long_run
                .items
                .push(Item::Text(format!("turn-{i:03}: {}", "x".repeat(400))));
        }
        base.runs.push(long_run);

        let mut updated = base.clone();
        // Change ONE item in place in the 120-item run.
        updated.runs[0].items[77] = Item::Text("single-item-edit".into());

        let host = ClassBMerkle::from_synced(&updated, &BTreeMap::new());
        let mut phone = ClassBMerkle::from_synced(&base, &BTreeMap::new());
        let mut rec = heiko_crdt::VerifiedReconciler::new(
            phone.runs.clone(),
            host.runs.root(),
        );
        let mut probes = rec.initial_probes();
        let mut fetched_keys = Vec::new();
        let mut reply_bytes = 0usize;
        while !probes.is_empty() {
            let ans = host.answer_probe(Domain::Runs, &probes);
            let step = rec.apply_reply(&ans).unwrap();
            if !step.fetch_keys.is_empty() {
                fetched_keys.extend(step.fetch_keys.iter().cloned());
                let (batches, deleted) = host.answer_fetch_bounded(
                    1,
                    Domain::Runs,
                    host.runs.root(),
                    &step.fetch_keys,
                    heiko_crdt::DEFAULT_MERKLE_PUT_BUDGET,
                );
                for b in batches {
                    let frame = HostUpdate::MerklePut {
                        generation: 1,
                        domain: Domain::Runs,
                        target_root: host.runs.root(),
                        entries: b.entries.clone(),
                        chunks: b.chunks.clone(),
                        deleted: Vec::new(),
                    };
                    reply_bytes +=
                        canonical::encode_wire(&frame).unwrap().len();
                    rec.apply_put(&b.entries, &b.chunks, &deleted).unwrap();
                }
            }
            probes = step.next_probes;
        }
        phone.runs = rec.finish().unwrap();
        assert_eq!(phone.to_synced(ClassAState::new()).unwrap(), updated);
        // Only the 1 changed item leaf was fetched (not the other 119 items or meta!).
        assert_eq!(
            fetched_keys,
            vec![run_item_key(&RunId("long-run".into()), 77)]
        );
        let whole_run_bytes =
            canonical::encode(&updated.runs[0]).unwrap().len();
        assert!(
            reply_bytes * 20 < whole_run_bytes,
            "1-item change ({reply_bytes} B) must be << whole run ({whole_run_bytes} B)"
        );

        // Oversize single item + tight frame budget (512 bytes): every emitted
        // HostUpdate::MerklePut frame stays <= budget and reassembles cleanly.
        let tight_budget = 512usize;
        let mut oversize = updated.clone();
        oversize.runs[0].items.push(Item::Text("Z".repeat(4_096)));
        let host2 = ClassBMerkle::from_synced(&oversize, &BTreeMap::new());
        let mut rec2 = heiko_crdt::VerifiedReconciler::new(
            phone.runs.clone(),
            host2.runs.root(),
        );
        let mut probes = rec2.initial_probes();
        let mut frame_count = 0usize;
        while !probes.is_empty() {
            let ans = host2.answer_probe(Domain::Runs, &probes);
            let step = rec2.apply_reply(&ans).unwrap();
            if !step.fetch_keys.is_empty() {
                let (batches, deleted) = host2.answer_fetch_bounded(
                    2,
                    Domain::Runs,
                    host2.runs.root(),
                    &step.fetch_keys,
                    tight_budget,
                );
                assert!(
                    batches.len() > 1,
                    "oversize item must split into multiple bounded frames"
                );
                for b in batches {
                    frame_count += 1;
                    let frame = HostUpdate::MerklePut {
                        generation: 2,
                        domain: Domain::Runs,
                        target_root: host2.runs.root(),
                        entries: b.entries.clone(),
                        chunks: b.chunks.clone(),
                        deleted: Vec::new(),
                    };
                    let encoded_len =
                        canonical::encode_wire(&frame).unwrap().len();
                    assert!(
                        encoded_len <= tight_budget,
                        "frame {encoded_len} exceeded tight budget {tight_budget}"
                    );
                    rec2.apply_put(&b.entries, &b.chunks, &deleted).unwrap();
                }
            }
            probes = step.next_probes;
        }
        assert!(frame_count > 1);
        phone.runs = rec2.finish().unwrap();
        assert_eq!(phone.to_synced(ClassAState::new()).unwrap(), oversize);
    }

    // -----------------------------------------------------------------------
    // Issue #78: Three-key moving-host witness & atomic staged publication
    // -----------------------------------------------------------------------

    #[test]
    fn moving_host_three_key_witness_never_publishes_hybrid_state() {
        use crate::{phones::PhoneUp, workspace::headless::HeadlessWorkspace};

        let make_synced = |v: &str| {
            let mut s = Synced::default();
            for id in ["run-a", "run-b", "run-c"] {
                s.runs.push(sample_run(id, v));
            }
            s
        };

        let s0 = make_synced("0");
        let s1 = make_synced("1");
        let s2 = make_synced("2");

        let mut host_index = ClassBMerkleIndex::new();
        let mut phone = HeadlessWorkspace::new(ReplicaId::from_bytes([9; 16]));
        phone.apply(&HostUpdate::Snapshot(Box::new(s0.clone())), 1);

        // Host publishes generation 1 ([1, 1, 1]).
        let d1 = host_index.root_digests_for_devices(
            &s1,
            &s1.crdt,
            vec![("phone".into(), DotContext::new(), BTreeMap::new())],
        );
        let (_, gen1, root1) = d1[0];
        let mut ups = phone.reconcile_heartbeat(gen1, &root1);
        assert!(!ups.is_empty());

        // Answer first probe round from gen1, then host moves to gen2 ([2, 2, 2])!
        let d2 = host_index.root_digests_for_devices(
            &s2,
            &s2.crdt,
            vec![("phone".into(), DotContext::new(), BTreeMap::new())],
        );
        let (_, gen2, root2) = d2[0];
        assert_eq!(gen2, gen1 + 1);

        // Even though host has moved to gen2, gen1's remaining probes/fetches
        // are answered from retained immutable gen1 (never mixed with gen2!).
        let valid_roots = [
            ClassBMerkle::from_synced(&s0, &BTreeMap::new())
                .root_digest(&s0.crdt, &DotContext::new()),
            root1,
            root2,
        ];
        while !ups.is_empty() {
            let mut next = Vec::new();
            for up in ups {
                match up {
                    PhoneUp::MerkleProbe {
                        generation,
                        domain,
                        target_root,
                        prefixes,
                    } => {
                        let ans = host_index
                            .answer_probe_pinned(
                                "phone",
                                generation,
                                domain,
                                target_root,
                                &prefixes,
                            )
                            .expect("gen1 still retained");
                        let applied = phone.apply_merkle_reply(
                            generation,
                            domain,
                            target_root,
                            &ans,
                            2,
                        );
                        next.extend(applied.ups);
                    }
                    PhoneUp::MerkleFetch {
                        generation,
                        domain,
                        target_root,
                        keys,
                    } => {
                        let (batches, deleted) = host_index
                            .answer_fetch_pinned(
                                "phone",
                                generation,
                                domain,
                                target_root,
                                &keys,
                                heiko_crdt::DEFAULT_MERKLE_PUT_BUDGET,
                            )
                            .expect("gen1 still retained");
                        for b in batches {
                            let applied = phone.apply_merkle_put(
                                generation,
                                domain,
                                target_root,
                                b.entries,
                                &b.chunks,
                                &deleted,
                                2,
                            );
                            next.extend(applied.ups);
                        }
                    }
                    _ => {}
                }
                // At EVERY intermediate step, visible state must be one of the
                // coherent advertised generations — NEVER a hybrid [1, 2, 2]!
                let vis = phone.root_digest();
                assert!(
                    valid_roots.contains(&vis),
                    "phone exposed hybrid state mid-reconciliation!"
                );
            }
            ups = next;
        }
        assert_eq!(phone.root_digest(), root1);
        assert_eq!(phone.confirmed_generation(), gen1);
        assert_eq!(phone.synced, s1);

        // Now deliver gen2 heartbeat and reconcile to final settled state [2, 2, 2].
        let mut ups2 = phone.reconcile_heartbeat(gen2, &root2);
        while !ups2.is_empty() {
            let mut next = Vec::new();
            for up in ups2 {
                match up {
                    PhoneUp::MerkleProbe {
                        generation,
                        domain,
                        target_root,
                        prefixes,
                    } => {
                        let ans = host_index
                            .answer_probe_pinned(
                                "phone",
                                generation,
                                domain,
                                target_root,
                                &prefixes,
                            )
                            .unwrap();
                        let applied = phone.apply_merkle_reply(
                            generation,
                            domain,
                            target_root,
                            &ans,
                            3,
                        );
                        next.extend(applied.ups);
                    }
                    PhoneUp::MerkleFetch {
                        generation,
                        domain,
                        target_root,
                        keys,
                    } => {
                        let (batches, deleted) = host_index
                            .answer_fetch_pinned(
                                "phone",
                                generation,
                                domain,
                                target_root,
                                &keys,
                                heiko_crdt::DEFAULT_MERKLE_PUT_BUDGET,
                            )
                            .unwrap();
                        for b in batches {
                            let applied = phone.apply_merkle_put(
                                generation,
                                domain,
                                target_root,
                                b.entries,
                                &b.chunks,
                                &deleted,
                                3,
                            );
                            next.extend(applied.ups);
                        }
                    }
                    _ => {}
                }
            }
            ups2 = next;
        }
        assert_eq!(phone.root_digest(), root2);
        assert_eq!(phone.confirmed_generation(), gen2);
        assert_eq!(phone.synced, s2);
    }

    #[test]
    fn live_stream_updates_during_reconciliation_are_not_rolled_back() {
        use crate::{phones::PhoneUp, workspace::headless::HeadlessWorkspace};

        let mut s1 = Synced::default();
        s1.runs.push(sample_run("r1", "v1"));
        let mut host_index = ClassBMerkleIndex::new();
        let d1 = host_index.root_digests_for_devices(
            &s1,
            &s1.crdt,
            vec![("phone".into(), DotContext::new(), BTreeMap::new())],
        );
        let (_, gen1, root1) = d1[0];

        let mut phone = HeadlessWorkspace::new(ReplicaId::from_bytes([8; 16]));
        let mut ups = phone.reconcile_heartbeat(gen1, &root1);
        assert!(!ups.is_empty());

        // While gen1 reconciliation is in flight, a newer live HostUpdate::Run arrives!
        let newer_run = sample_run("r1", "v2-streamed");
        phone.apply(&HostUpdate::Run(Box::new(newer_run.clone())), 5);

        // Finish delivering gen1's probes/puts: must NOT roll back `v2-streamed`!
        while !ups.is_empty() {
            let mut next = Vec::new();
            for up in ups {
                match up {
                    PhoneUp::MerkleProbe {
                        generation,
                        domain,
                        target_root,
                        prefixes,
                    } => {
                        let ans = host_index
                            .answer_probe_pinned(
                                "phone",
                                generation,
                                domain,
                                target_root,
                                &prefixes,
                            )
                            .unwrap();
                        let applied = phone.apply_merkle_reply(
                            generation,
                            domain,
                            target_root,
                            &ans,
                            6,
                        );
                        next.extend(applied.ups);
                    }
                    PhoneUp::MerkleFetch {
                        generation,
                        domain,
                        target_root,
                        keys,
                    } => {
                        let (batches, deleted) = host_index
                            .answer_fetch_pinned(
                                "phone",
                                generation,
                                domain,
                                target_root,
                                &keys,
                                heiko_crdt::DEFAULT_MERKLE_PUT_BUDGET,
                            )
                            .unwrap();
                        for b in batches {
                            let applied = phone.apply_merkle_put(
                                generation,
                                domain,
                                target_root,
                                b.entries,
                                &b.chunks,
                                &deleted,
                                6,
                            );
                            next.extend(applied.ups);
                        }
                    }
                    _ => {}
                }
            }
            ups = next;
        }
        assert_eq!(phone.synced.runs, vec![newer_run]);
    }

    /// The case the moving-host model found: one run appears, the phone
    /// probes, one answer arrives and every follow-up request is lost.
    /// The host does not move, so its next heartbeat repeats the same
    /// generation; the phone must ask again for what it still waits on
    /// instead of holding a session that can never finish.
    #[test]
    fn repeated_heartbeat_reasks_requests_lost_mid_reconcile() {
        use crate::{phones::PhoneUp, workspace::headless::HeadlessWorkspace};

        let mut host_synced = Synced::default();
        host_synced.runs.push(sample_run("r-0", "s-2"));
        let mut host_index = ClassBMerkleIndex::new();
        let digests = |index: &mut ClassBMerkleIndex, synced: &Synced| {
            index
                .root_digests_for_devices(
                    synced,
                    &synced.crdt,
                    vec![("phone".into(), DotContext::new(), BTreeMap::new())],
                )
                .swap_remove(0)
        };
        let (_, generation, root) = digests(&mut host_index, &host_synced);
        let mut phone = HeadlessWorkspace::new(ReplicaId::from_bytes([12; 16]));

        let answer = |index: &ClassBMerkleIndex,
                      phone: &mut HeadlessWorkspace,
                      up: PhoneUp|
         -> Vec<PhoneUp> {
            match up {
                PhoneUp::MerkleProbe {
                    generation,
                    domain,
                    target_root,
                    prefixes,
                } => {
                    let ans = index
                        .answer_probe_pinned(
                            "phone",
                            generation,
                            domain,
                            target_root,
                            &prefixes,
                        )
                        .unwrap();
                    phone
                        .apply_merkle_reply(
                            generation,
                            domain,
                            target_root,
                            &ans,
                            1,
                        )
                        .ups
                }
                PhoneUp::MerkleFetch {
                    generation,
                    domain,
                    target_root,
                    keys,
                } => {
                    let (batches, deleted) = index
                        .answer_fetch_pinned(
                            "phone",
                            generation,
                            domain,
                            target_root,
                            &keys,
                            512,
                        )
                        .unwrap();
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
                                    1,
                                )
                                .ups,
                        );
                    }
                    ups
                }
                _ => Vec::new(),
            }
        };

        let mut first = phone.reconcile_heartbeat(generation, &root);
        assert!(!first.is_empty());
        // One answer arrives; everything else, and what it asks next, is lost.
        let _lost = answer(&host_index, &mut phone, first.remove(0));
        drop(first);

        let (_, same_generation, same_root) =
            digests(&mut host_index, &host_synced);
        assert_eq!((same_generation, same_root), (generation, root));
        let mut ups = phone.reconcile_heartbeat(generation, &root);
        assert!(!ups.is_empty(), "the repeated heartbeat asks again");
        for _ in 0..64 {
            if ups.is_empty() {
                break;
            }
            ups = ups
                .into_iter()
                .flat_map(|up| answer(&host_index, &mut phone, up))
                .collect();
        }
        assert!(ups.is_empty(), "reconcile terminates");
        assert_eq!(phone.root_digest(), root);
        assert_eq!(phone.synced, host_synced);
        assert_eq!(phone.confirmed_generation(), generation);
    }

    #[hegel::test(test_cases = 80)]
    fn moving_host_schedule_never_publishes_hybrid_and_converges_when_quiescent(
        tc: TestCase,
    ) {
        use crate::{phones::PhoneUp, workspace::headless::HeadlessWorkspace};

        let mut host_synced = Synced::default();
        let mut host_index = ClassBMerkleIndex::new();
        let mut phone = HeadlessWorkspace::new(ReplicaId::from_bytes([12; 16]));
        let mut valid_roots: Vec<RootDigest> = vec![phone.root_digest()];

        let mut in_flight: Vec<PhoneUp> = Vec::new();
        let mut last_confirmed = 0u64;

        let steps = tc.draw(gs::integers::<usize>().min_value(3).max_value(20));
        for step in 0..steps {
            // Host mutates state (creates new generations, possibly evicting old ones).
            if tc.draw(gs::booleans()) {
                let id =
                    format!("r-{}", tc.draw(gs::integers::<u8>().max_value(5)));
                let rid = RunId(id.as_str().into());
                if tc.draw(gs::integers::<u8>().max_value(3)) == 0 {
                    host_synced.runs.retain(|r| r.id != rid);
                } else if let Some(run) =
                    host_synced.runs.iter_mut().find(|r| r.id == rid)
                {
                    run.items.push(Item::Text(format!("m-{step}")));
                } else {
                    host_synced
                        .runs
                        .push(sample_run(&id, &format!("s-{step}")));
                }
                let d = host_index.root_digests_for_devices(
                    &host_synced,
                    &host_synced.crdt,
                    vec![("phone".into(), DotContext::new(), BTreeMap::new())],
                );
                let (_, gen_id, root) = d[0];
                valid_roots.push(root);
                if tc.draw(gs::booleans()) {
                    in_flight.extend(phone.reconcile_heartbeat(gen_id, &root));
                }
            }

            // Deliver one in-flight request (if any).
            if !in_flight.is_empty() {
                let idx = tc.draw(
                    gs::integers::<usize>().max_value(in_flight.len() - 1),
                );
                let up = in_flight.remove(idx);
                match up {
                    PhoneUp::MerkleProbe {
                        generation,
                        domain,
                        target_root,
                        prefixes,
                    } => {
                        if let Some(ans) = host_index.answer_probe_pinned(
                            "phone",
                            generation,
                            domain,
                            target_root,
                            &prefixes,
                        ) {
                            let applied = phone.apply_merkle_reply(
                                generation,
                                domain,
                                target_root,
                                &ans,
                                step as u64 + 1,
                            );
                            in_flight.extend(applied.ups);
                        }
                    }
                    PhoneUp::MerkleFetch {
                        generation,
                        domain,
                        target_root,
                        keys,
                    } => {
                        if let Some((batches, deleted)) = host_index
                            .answer_fetch_pinned(
                                "phone",
                                generation,
                                domain,
                                target_root,
                                &keys,
                                512,
                            )
                        {
                            for b in batches {
                                let applied = phone.apply_merkle_put(
                                    generation,
                                    domain,
                                    target_root,
                                    b.entries,
                                    &b.chunks,
                                    &deleted,
                                    step as u64 + 1,
                                );
                                in_flight.extend(applied.ups);
                            }
                        }
                    }
                    _ => {}
                }
            }

            // Always-on invariants: monotone confirmed generation, zero hybrid roots!
            assert!(phone.confirmed_generation() >= last_confirmed);
            last_confirmed = phone.confirmed_generation();
            assert!(
                valid_roots.contains(&phone.root_digest()),
                "hybrid root published at step {step}"
            );
        }

        // Quiesce: host settles, deliver final heartbeat and drain to exact equality.
        let d_final = host_index.root_digests_for_devices(
            &host_synced,
            &host_synced.crdt,
            vec![("phone".into(), DotContext::new(), BTreeMap::new())],
        );
        let (_, final_gen, final_root) = d_final[0];
        valid_roots.push(final_root);
        let mut ups = phone.reconcile_heartbeat(final_gen, &final_root);
        let mut rounds = 0usize;
        while !ups.is_empty() {
            rounds += 1;
            assert!(rounds <= 64, "quiescent reconciliation must terminate");
            let mut next = Vec::new();
            for up in ups {
                match up {
                    PhoneUp::MerkleProbe {
                        generation,
                        domain,
                        target_root,
                        prefixes,
                    } => {
                        let ans = host_index
                            .answer_probe_pinned(
                                "phone",
                                generation,
                                domain,
                                target_root,
                                &prefixes,
                            )
                            .unwrap();
                        let applied = phone.apply_merkle_reply(
                            generation,
                            domain,
                            target_root,
                            &ans,
                            1000,
                        );
                        next.extend(applied.ups);
                    }
                    PhoneUp::MerkleFetch {
                        generation,
                        domain,
                        target_root,
                        keys,
                    } => {
                        let (batches, deleted) = host_index
                            .answer_fetch_pinned(
                                "phone",
                                generation,
                                domain,
                                target_root,
                                &keys,
                                512,
                            )
                            .unwrap();
                        for b in batches {
                            let applied = phone.apply_merkle_put(
                                generation,
                                domain,
                                target_root,
                                b.entries,
                                &b.chunks,
                                &deleted,
                                1000,
                            );
                            next.extend(applied.ups);
                        }
                    }
                    _ => {}
                }
                assert!(valid_roots.contains(&phone.root_digest()));
            }
            ups = next;
        }
        assert_eq!(phone.root_digest(), final_root);
        assert_eq!(phone.synced, host_synced);
        assert!(phone.confirmed_generation() >= last_confirmed);
    }
}

//! Class B host-authoritative BLAKE3 Merkle sync and offline phone replica
//! persistence (`replica.cbor`, ADR 0072 Phase 4).
//!
//! Both devices derive the catalog and session maps from the same
//! phone-visible data. Each client renders its plugins from those maps.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    path::Path,
};

use heiko_agent::tool::RunId;
use heiko_crdt::{
    Hash,
    canonical::{self, CanonicalError},
    dot::{DotContext, HlcClock, ReplicaId},
    merkle::{MerkleMap, NibblePrefix, NodeSummary, RootDigest},
    sync::{Domain, MerklePutBatch, pack_merkle_puts},
};
use heiko_ui_plugin::UiState;
use serde::{Deserialize, Serialize};

use crate::{
    catalog::Catalog,
    class_a::ClassAState,
    pull_request::ChangeReview,
    update::HostUpdate,
    view::{Item, RunView},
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
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
struct RunMetaLeaf {
    #[n(0)]
    run: RunView,
    #[n(1)]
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
const KEY_REVIEWS: &[u8] = b"reviews";
const KEY_QUERY_RESULT: &[u8] = b"query_result";
const KEY_UI_STATE: &[u8] = b"ui_state";

/// The catalog and sessions the computer publishes to every paired phone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClassBMerkle {
    pub catalog: MerkleMap,
    pub runs: MerkleMap,
}

impl ClassBMerkle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a phone-visible snapshot from the current synced state.
    ///
    /// Computer-only plugin state is stripped and every unordered `HashMap` /
    /// `HashSet` is canonicalized (`BTreeMap` / `BTreeSet` + RFC 8949 §4.2.1
    /// canonical CBOR) so desktop and phone always derive bit-for-bit equal
    /// 32-byte BLAKE3 roots regardless of hash seed or history.
    pub fn from_synced(synced: &Synced) -> Self {
        let mut phone_synced = synced.clone();
        phone_synced.strip_for_phones();

        let mut catalog = MerkleMap::new();
        insert_cbor(&mut catalog, KEY_CATALOG, &phone_synced.catalog);
        let run_order: Vec<&RunId> =
            phone_synced.runs.iter().map(|r| &r.id).collect();
        insert_cbor(&mut catalog, KEY_RUN_ORDER, &run_order);
        let reviews: BTreeMap<&RunId, &ChangeReview> =
            phone_synced.reviews.iter().collect();
        insert_cbor(&mut catalog, KEY_REVIEWS, &reviews);
        insert_cbor(&mut catalog, KEY_QUERY_RESULT, &phone_synced.query_result);
        insert_cbor(&mut catalog, KEY_UI_STATE, &phone_synced.ui_state);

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

        Self { catalog, runs }
    }

    /// Reconstructs a full [`Synced`] from this Merkle replica plus `crdt`.
    pub fn to_synced(
        &self,
        crdt: ClassAState,
    ) -> Result<Synced, CanonicalError> {
        let catalog: Catalog = decode_or_default(&self.catalog, KEY_CATALOG)?;
        let run_order: Vec<RunId> =
            decode_or_default(&self.catalog, KEY_RUN_ORDER)?;
        let reviews: BTreeMap<RunId, ChangeReview> =
            decode_or_default(&self.catalog, KEY_REVIEWS)?;
        let query_result: Option<Result<heiko_store::Table, String>> =
            decode_or_default(&self.catalog, KEY_QUERY_RESULT)?;
        let ui_state: UiState = decode_or_default(&self.catalog, KEY_UI_STATE)?;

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
            reviews: reviews.into_iter().collect::<HashMap<_, _>>(),
            query_result,
            ui_state,
            crdt,
        })
    }

    pub fn map(&self, domain: Domain) -> &MerkleMap {
        match domain {
            Domain::Catalog => &self.catalog,
            Domain::Runs => &self.runs,
        }
    }

    pub fn map_mut(&mut self, domain: Domain) -> &mut MerkleMap {
        match domain {
            Domain::Catalog => &mut self.catalog,
            Domain::Runs => &mut self.runs,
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

    /// Compute the shared roots once and add each phone's acknowledgements.
    fn digest_for(
        &self,
        crdt: &ClassAState,
    ) -> impl Fn(&DotContext) -> RootDigest + use<> {
        let mut visible = crdt.clone();
        visible.strip_for_phones(crate::update::computer_only);
        let crdt_state = visible.root_hash();
        let catalog = self.catalog.root();
        let runs = self.runs.root();
        move |executed| RootDigest {
            crdt_state,
            catalog,
            runs,
            intents_ack: canonical::hash_value(executed)
                .expect("DotContext encodes to canonical CBOR"),
        }
    }

    pub fn root_digest(
        &self,
        crdt: &ClassAState,
        executed: &DotContext,
    ) -> RootDigest {
        self.digest_for(crdt)(executed)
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
        canonical::encode(&frame)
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
    pub snapshot_generations_published: u64,
}

/// One immutable host Class B generation retained to answer in-flight pinned
/// `MerkleProbe` and `MerkleFetch` rounds without mixing revisions.
#[derive(Debug, Clone)]
struct RetainedGeneration {
    generation: u64,
    state: ClassBMerkle,
}

#[derive(Debug, Clone)]
struct CachedCatalogFields {
    raw_catalog: Catalog,
    run_order: Vec<RunId>,
    reviews: BTreeMap<RunId, ChangeReview>,
    query_result: Option<Result<heiko_store::Table, String>>,
    raw_ui_state: UiState,
}

#[derive(Debug, Clone)]
struct CachedRun {
    raw_meta: RunView,
    items: Vec<Item>,
}

/// Incremental index. Each published generation keeps its own immutable
/// catalog and run maps so in-flight responses cannot mix revisions.
#[derive(Debug, Default)]
pub struct ClassBMerkleIndex {
    generation: u64,
    current: ClassBMerkle,
    cached_catalog: Option<CachedCatalogFields>,
    cached_runs: BTreeMap<RunId, CachedRun>,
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

    /// Incrementally updates the shared `catalog` and `runs` Merkle maps from
    /// `synced`, canonical-encoding only fields, run headers, and run items
    /// that actually changed. Publishes a new immutable generation only when
    /// at least one leaf changed (or on initial publication).
    pub fn sync_shared(&mut self, synced: &Synced) -> u64 {
        let mut changed = false;

        // 1. Incremental `catalog` domain update.
        let run_order: Vec<RunId> =
            synced.runs.iter().map(|r| r.id.clone()).collect();
        let reviews: BTreeMap<RunId, ChangeReview> = synced
            .reviews
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        if let Some(prev) = &mut self.cached_catalog {
            if prev.raw_catalog != synced.catalog {
                let mut stripped = synced.catalog.clone();
                stripped.strip_for_phones();
                insert_cbor(&mut self.current.catalog, KEY_CATALOG, &stripped);
                self.metrics.catalog_fields_encoded += 1;
                prev.raw_catalog = synced.catalog.clone();
                changed = true;
            }
            if prev.run_order != run_order {
                insert_cbor(
                    &mut self.current.catalog,
                    KEY_RUN_ORDER,
                    &run_order,
                );
                self.metrics.catalog_fields_encoded += 1;
                prev.run_order = run_order;
                changed = true;
            }
            if prev.reviews != reviews {
                insert_cbor(&mut self.current.catalog, KEY_REVIEWS, &reviews);
                self.metrics.catalog_fields_encoded += 1;
                prev.reviews = reviews;
                changed = true;
            }
            if prev.query_result != synced.query_result {
                insert_cbor(
                    &mut self.current.catalog,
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
                insert_cbor(&mut self.current.catalog, KEY_UI_STATE, &stripped);
                self.metrics.catalog_fields_encoded += 1;
                prev.raw_ui_state = synced.ui_state.clone();
                changed = true;
            }
        } else {
            let mut stripped_catalog = synced.catalog.clone();
            stripped_catalog.strip_for_phones();
            insert_cbor(
                &mut self.current.catalog,
                KEY_CATALOG,
                &stripped_catalog,
            );
            insert_cbor(&mut self.current.catalog, KEY_RUN_ORDER, &run_order);
            insert_cbor(&mut self.current.catalog, KEY_REVIEWS, &reviews);
            insert_cbor(
                &mut self.current.catalog,
                KEY_QUERY_RESULT,
                &synced.query_result,
            );
            let mut stripped_ui = synced.ui_state.clone();
            crate::update::strip_ui_state(&mut stripped_ui);
            insert_cbor(&mut self.current.catalog, KEY_UI_STATE, &stripped_ui);
            self.metrics.catalog_fields_encoded +=
                self.current.catalog.len() as u64;
            self.cached_catalog = Some(CachedCatalogFields {
                raw_catalog: synced.catalog.clone(),
                run_order,
                reviews,
                query_result: synced.query_result.clone(),
                raw_ui_state: synced.ui_state.clone(),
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
                self.current.runs.remove(&run_meta_key(&id));
                for idx in 0..old.items.len() {
                    self.current.runs.remove(&run_item_key(&id, idx));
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
                        Self::insert_run_meta(
                            &mut self.current.runs,
                            &mut self.metrics,
                            &run.id,
                            &raw_meta,
                            run.items.len(),
                        );
                        prev.raw_meta = raw_meta;
                        changed = true;
                    }
                    // Update changed or appended items.
                    for (idx, item) in run.items.iter().enumerate() {
                        if prev.items.get(idx) != Some(item) {
                            self.current.runs.insert(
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
                            self.current
                                .runs
                                .remove(&run_item_key(&run.id, idx));
                        }
                        changed = true;
                    }
                    if prev.items != run.items {
                        prev.items = run.items.clone();
                    }
                }
                None => {
                    Self::insert_run_meta(
                        &mut self.current.runs,
                        &mut self.metrics,
                        &run.id,
                        &raw_meta,
                        run.items.len(),
                    );
                    for (idx, item) in run.items.iter().enumerate() {
                        self.current.runs.insert(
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

    fn insert_run_meta(
        runs: &mut MerkleMap,
        metrics: &mut ClassBMerkleMetrics,
        id: &RunId,
        raw_meta: &RunView,
        item_count: usize,
    ) {
        let mut stripped = raw_meta.clone();
        stripped.strip_for_phones();
        runs.insert(
            run_meta_key(id),
            encode_run_meta_leaf(&stripped, item_count),
        );
        metrics.runs_meta_encoded += 1;
    }

    fn publish_generation(&mut self) {
        self.generation += 1;
        self.metrics.snapshot_generations_published += 1;
        self.retained.push_back(RetainedGeneration {
            generation: self.generation,
            state: self.current.clone(),
        });
        while self.retained.len() > MAX_RETAINED_GENERATIONS {
            self.retained.pop_front();
        }
    }

    pub fn root_digests_for_devices(
        &mut self,
        synced: &Synced,
        per_device: impl IntoIterator<Item = (String, DotContext)>,
    ) -> Vec<(String, u64, RootDigest)> {
        let generation = self.sync_shared(synced);
        let digest = self.current.digest_for(&synced.crdt);
        per_device
            .into_iter()
            .map(|(device, executed)| (device, generation, digest(&executed)))
            .collect()
    }

    fn pinned_map(
        &self,
        generation: u64,
        domain: Domain,
        target_root: Hash,
    ) -> Option<&MerkleMap> {
        let snap = self.retained.iter().find(|g| g.generation == generation)?;
        let map = snap.state.map(domain);
        (map.root() == target_root).then_some(map)
    }

    /// Answers a `MerkleProbe` strictly from the pinned immutable `generation`
    /// snapshot (zero encoding, zero rebuild). Returns `None` if `generation`
    /// was evicted or `target_root` does not match that generation.
    pub fn answer_probe_pinned(
        &self,
        generation: u64,
        domain: Domain,
        target_root: Hash,
        prefixes: &[NibblePrefix],
    ) -> Option<Vec<(NibblePrefix, NodeSummary)>> {
        let map = self.pinned_map(generation, domain, target_root)?;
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
        generation: u64,
        domain: Domain,
        target_root: Hash,
        keys: &[Vec<u8>],
        max_frame_bytes: usize,
    ) -> Option<(Vec<MerklePutBatch>, Vec<Vec<u8>>)> {
        let map = self.pinned_map(generation, domain, target_root)?;
        Some(answer_map_fetch_bounded(
            map,
            generation,
            domain,
            target_root,
            keys,
            max_frame_bytes,
        ))
    }

    pub fn snapshot(&mut self, synced: &Synced) -> ClassBMerkle {
        self.sync_shared(synced);
        self.current.clone()
    }
}

fn insert_cbor<T: minicbor::Encode<()> + ?Sized>(
    map: &mut MerkleMap,
    key: &[u8],
    value: &T,
) {
    let bytes = canonical::encode(value)
        .expect("Synced field encodes to canonical CBOR");
    map.insert(key.to_vec(), bytes);
}

fn decode_or_default<T: for<'b> minicbor::Decode<'b, ()> + Default>(
    map: &MerkleMap,
    key: &[u8],
) -> Result<T, CanonicalError> {
    match map.get(key) {
        Some(bytes) => canonical::decode(bytes),
        None => Ok(T::default()),
    }
}

/// The outbox and replica are separate files and may survive different
/// writes. The snapshot must identify its own computer, even offline.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
enum ReplicaOwner {
    #[n(0)]
    Unpaired,
    #[n(1)]
    Computer(#[n(0)] ReplicaId),
}

impl From<Option<ReplicaId>> for ReplicaOwner {
    fn from(host: Option<ReplicaId>) -> Self {
        host.map_or(Self::Unpaired, Self::Computer)
    }
}

/// Snapshot of a phone workspace, including drafts and
/// conversations to restore offline from `replica.cbor`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct PersistedReplica {
    #[n(0)]
    owner: ReplicaOwner,
    /// This phone's monotonic [`HlcClock`] (Class A CRDT state lives once in
    /// `synced.crdt`, avoiding duplicate serialization).
    #[n(1)]
    pub hlc: HlcClock,
    #[n(2)]
    pub synced: Synced,
}

impl PersistedReplica {
    pub(crate) fn belongs_to(&self, host: Option<ReplicaId>) -> bool {
        self.owner == ReplicaOwner::from(host)
    }

    pub fn new(host: Option<ReplicaId>, hlc: HlcClock, synced: Synced) -> Self {
        Self {
            owner: host.into(),
            hlc,
            synced,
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

    /// Computes the four-domain BLAKE3 [`RootDigest`] of this persisted replica.
    pub fn root_digest(&self, executed_intents: &DotContext) -> RootDigest {
        let merkle = ClassBMerkle::from_synced(&self.synced);
        merkle.root_digest(&self.synced.crdt, executed_intents)
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_crdt::sync::reconcile_merkle_reply;
    use serde_json::json;

    use super::*;
    use crate::{
        phones::PhoneUp,
        test_support::{
            answer_phone_up,
            drain_phone_reconcile,
            phone_digest,
            replica,
            run_id,
        },
        view::Item,
        workspace::headless::HeadlessWorkspace,
    };

    fn sample_run(id: &str, text: &str) -> RunView {
        let mut run = RunView::new(run_id(id), "title", "coder", "model-a");
        run.items.push(Item::Text(text.into()));
        run
    }

    #[test]
    fn class_b_merkle_round_trips_synced_deterministically() {
        let mut synced = Synced::default();
        synced.runs.push(sample_run("r1", "hello"));
        synced.runs.push(sample_run("r2", "world"));
        synced.ui_state.apply(&heiko_ui_plugin::UiEvent {
            plugin: "plugin-a".into(),
            key: "draft".into(),
            value: Some(json!("text")),
        });

        let m1 = ClassBMerkle::from_synced(&synced);
        let restored = m1.to_synced(ClassAState::new()).unwrap();
        assert_eq!(restored, synced);

        // Closing a run changes only the causal state. A delayed host
        // snapshot cannot override the phone's own winning toggle.
        let mut clock = HlcClock::new(ReplicaId::from_bytes([1; 16]));
        let run = run_id("r1");
        synced.crdt.set_closed(
            &run,
            true,
            clock.replica(),
            clock.tick(heiko_crdt::WallNanos::from_nanos(123)),
        );
        let after = ClassBMerkle::from_synced(&synced);
        assert_eq!(after.catalog.root(), m1.catalog.root());
        let restored = m1.to_synced(synced.crdt).unwrap();
        assert!(restored.is_closed(&run));
    }

    #[test]
    fn persisted_replica_round_trips_through_canonical_cbor_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let replica = ReplicaId::random();
        let mut synced = Synced::default();
        synced.runs.push(sample_run("r1", "cached offline"));
        let mut hlc = HlcClock::new(replica);
        let stamp = hlc.tick(heiko_crdt::WallNanos::from_nanos(1000));
        synced.crdt.set_ui(
            "plugin-a",
            "draft",
            Some(json!("offline")),
            replica,
            stamp,
        );
        let persisted = PersistedReplica {
            owner: ReplicaOwner::Computer(replica),
            hlc,
            synced,
        };
        persisted.store(dir.path()).unwrap();
        let loaded = PersistedReplica::load(dir.path()).unwrap();
        // Everything but the replica id, which is new at each load.
        assert_eq!(loaded.hlc.last().wall, persisted.hlc.last().wall);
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

        let host = ClassBMerkle::from_synced(&host_synced);
        let mut phone = ClassBMerkle::from_synced(&base);

        let mut fetched_keys = BTreeSet::new();
        for domain in [Domain::Catalog, Domain::Runs] {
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

    /// Multi-domain (`Catalog`, `Runs`) incremental Merkle sync with
    /// inserts, updates, deletions, duplicated/reordered replies, and
    /// `PersistedReplica` crash/reload converges to identical digests and
    /// preserves offline data through a reopen.
    #[hegel::test(test_cases = 100)]
    fn multi_domain_merkle_sync_handles_deletions_reordering_and_persistence(
        tc: TestCase,
    ) {
        let mut base = Synced::default();
        base.catalog.agent = "coder".into();
        for i in 0..4 {
            base.runs.push(sample_run(&format!("run-{i}"), "init"));
        }

        let mut host_synced = base.clone();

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
            host_synced.catalog.agent = "writer".into();
        }

        let host = ClassBMerkle::from_synced(&host_synced);
        let mut phone = ClassBMerkle::from_synced(&base);

        // Reconcile both domains, reversing reply order and applying puts twice
        // (idempotence under duplicate delivery).
        for domain in [Domain::Catalog, Domain::Runs] {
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
        assert_eq!(synced_out, host_synced);

        // Crash/reload through PersistedReplica preserves exact root hash.
        let dir = tempfile::tempdir().unwrap();
        let replica = replica(7);
        let persisted = PersistedReplica {
            owner: ReplicaOwner::Computer(replica),
            hlc: HlcClock::new(replica),
            synced: synced_out,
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

        let mut index = ClassBMerkleIndex::new();
        let initial = index.root_digests_for_devices(
            &synced,
            vec![("phone-1".into(), DotContext::new())],
        );
        let (_, gen1, root1) = initial[0];
        assert_eq!(gen1, 1);

        // 1. Unchanged heartbeat: ZERO encodings, same generation!
        index.reset_metrics();
        let second = index.root_digests_for_devices(
            &synced,
            vec![("phone-1".into(), DotContext::new())],
        );
        assert_eq!(second[0].1, gen1);
        assert_eq!(second[0].2, root1);
        assert_eq!(index.metrics().runs_meta_encoded, 0);
        assert_eq!(index.metrics().runs_items_encoded, 0);
        assert_eq!(index.metrics().catalog_fields_encoded, 0);
        assert_eq!(index.metrics().snapshot_generations_published, 0);

        // 2. Answering one prefix and one key from pinned generation: ZERO encodings!
        let ans = index
            .answer_probe_pinned(
                gen1,
                Domain::Runs,
                root1.runs,
                &[NibblePrefix::root()],
            )
            .expect("pinned generation retained");
        assert_eq!(ans.len(), 1);
        let (batches, deleted) = index
            .answer_fetch_pinned(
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
            vec![("phone-1".into(), DotContext::new())],
        );
        let (_, gen2, root2) = third[0];
        assert_eq!(gen2, 2);
        assert_ne!(root2.runs, root1.runs);
        assert_eq!(root2.catalog, root1.catalog);
        assert_eq!(index.metrics().runs_meta_encoded, 0);
        assert_eq!(index.metrics().runs_items_encoded, 1);
        assert_eq!(index.metrics().catalog_fields_encoded, 0);

        // Full rebuild oracle matches bit-for-bit.
        let full = ClassBMerkle::from_synced(&synced)
            .root_digest(&synced.crdt, &DotContext::new());
        assert_eq!(root2, full);
    }

    #[hegel::test(test_cases = 100)]
    fn class_b_merkle_index_matches_full_rebuild_over_random_mutations(
        tc: TestCase,
    ) {
        let mut synced = Synced::default();
        let mut index = ClassBMerkleIndex::new();

        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(25));
        for step in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(3)) {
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
                _ => {
                    synced.catalog.person = format!("person-{step}");
                }
            }

            let digests = index.root_digests_for_devices(
                &synced,
                vec![
                    ("dev-a".into(), DotContext::new()),
                    ("dev-b".into(), DotContext::new()),
                ],
            );
            for (dev, gen_id, got) in digests {
                let full = ClassBMerkle::from_synced(&synced);
                let expected =
                    full.root_digest(&synced.crdt, &DotContext::new());
                assert_eq!(
                    got, expected,
                    "step {step} {dev} root digest diverged"
                );
                for domain in [Domain::Catalog, Domain::Runs] {
                    let target = match domain {
                        Domain::Catalog => got.catalog,
                        Domain::Runs => got.runs,
                    };
                    let pinned = index
                        .answer_probe_pinned(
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

        let host = ClassBMerkle::from_synced(&updated);
        let mut phone = ClassBMerkle::from_synced(&base);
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
                    reply_bytes += canonical::encode(&frame).unwrap().len();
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
        let host2 = ClassBMerkle::from_synced(&oversize);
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
                    let encoded_len = canonical::encode(&frame).unwrap().len();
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
        let mut phone = HeadlessWorkspace::new(replica(9));
        phone.apply(&HostUpdate::Snapshot(Box::new(s0.clone())), 1);

        // Host publishes generation 1 ([1, 1, 1]).
        let (gen1, root1) = phone_digest(&mut host_index, &s1);
        let ups = phone.reconcile_heartbeat(gen1, &root1);
        assert!(!ups.is_empty());

        // Answer first probe round from gen1, then host moves to gen2 ([2, 2, 2])!
        let (gen2, root2) = phone_digest(&mut host_index, &s2);
        assert_eq!(gen2, gen1 + 1);

        // Even though host has moved to gen2, gen1's remaining probes/fetches
        // are answered from retained immutable gen1 (never mixed with gen2!).
        let valid_roots = [
            ClassBMerkle::from_synced(&s0)
                .root_digest(&s0.crdt, &DotContext::new()),
            root1,
            root2,
        ];
        drain_phone_reconcile(
            &host_index,
            &mut phone,
            ups,
            heiko_crdt::DEFAULT_MERKLE_PUT_BUDGET,
            2,
            None,
            |phone| {
                // At EVERY intermediate step, visible state must be one of the
                // coherent advertised generations — NEVER a hybrid [1, 2, 2]!
                let vis = phone.root_digest();
                assert!(
                    valid_roots.contains(&vis),
                    "phone exposed hybrid state mid-reconciliation!"
                );
            },
        );
        assert_eq!(phone.root_digest(), root1);
        assert_eq!(phone.confirmed_generation(), gen1);
        assert_eq!(phone.synced, s1);

        // Now deliver gen2 heartbeat and reconcile to final settled state [2, 2, 2].
        let ups2 = phone.reconcile_heartbeat(gen2, &root2);
        drain_phone_reconcile(
            &host_index,
            &mut phone,
            ups2,
            heiko_crdt::DEFAULT_MERKLE_PUT_BUDGET,
            3,
            None,
            |_| {},
        );
        assert_eq!(phone.root_digest(), root2);
        assert_eq!(phone.confirmed_generation(), gen2);
        assert_eq!(phone.synced, s2);
    }

    #[test]
    fn live_stream_updates_during_reconciliation_are_not_rolled_back() {
        let mut s1 = Synced::default();
        s1.runs.push(sample_run("r1", "v1"));
        let mut host_index = ClassBMerkleIndex::new();
        let (gen1, root1) = phone_digest(&mut host_index, &s1);

        let mut phone = HeadlessWorkspace::new(replica(8));
        let ups = phone.reconcile_heartbeat(gen1, &root1);
        assert!(!ups.is_empty());

        // While gen1 reconciliation is in flight, a newer live HostUpdate::Run arrives!
        let newer_run = sample_run("r1", "v2-streamed");
        phone.apply(&HostUpdate::Run(Box::new(newer_run.clone())), 5);

        // Finish delivering gen1's probes/puts: must NOT roll back `v2-streamed`!
        drain_phone_reconcile(
            &host_index,
            &mut phone,
            ups,
            heiko_crdt::DEFAULT_MERKLE_PUT_BUDGET,
            6,
            None,
            |_| {},
        );
        assert_eq!(phone.synced.runs, vec![newer_run]);
    }

    /// The case the moving-host model found: one run appears, the phone
    /// probes, one answer arrives and every follow-up request is lost.
    /// The host does not move, so its next heartbeat repeats the same
    /// generation; the phone must ask again for what it still waits on
    /// instead of holding a session that can never finish.
    #[test]
    fn repeated_heartbeat_reasks_requests_lost_mid_reconcile() {
        let mut host_synced = Synced::default();
        host_synced.runs.push(sample_run("r-0", "s-2"));
        let mut host_index = ClassBMerkleIndex::new();
        let (generation, root) = phone_digest(&mut host_index, &host_synced);
        let mut phone = HeadlessWorkspace::new(replica(12));

        let mut first = phone.reconcile_heartbeat(generation, &root);
        assert!(!first.is_empty());
        // One answer arrives; everything else, and what it asks next, is lost.
        let _lost =
            answer_phone_up(&host_index, &mut phone, first.remove(0), 512, 1)
                .unwrap();
        drop(first);

        let (same_generation, same_root) =
            phone_digest(&mut host_index, &host_synced);
        assert_eq!((same_generation, same_root), (generation, root));
        let ups = phone.reconcile_heartbeat(generation, &root);
        assert!(!ups.is_empty(), "the repeated heartbeat asks again");
        drain_phone_reconcile(
            &host_index,
            &mut phone,
            ups,
            512,
            1,
            Some(64),
            |_| {},
        );
        assert_eq!(phone.root_digest(), root);
        assert_eq!(phone.synced, host_synced);
        assert_eq!(phone.confirmed_generation(), generation);
    }

    #[hegel::test(test_cases = 80)]
    fn moving_host_schedule_never_publishes_hybrid_and_converges_when_quiescent(
        tc: TestCase,
    ) {
        let mut host_synced = Synced::default();
        let mut host_index = ClassBMerkleIndex::new();
        let mut phone = HeadlessWorkspace::new(replica(12));
        let mut valid_roots: Vec<RootDigest> = vec![phone.root_digest()];

        let mut in_flight: Vec<PhoneUp> = Vec::new();
        let mut last_confirmed = 0u64;

        let steps = tc.draw(gs::integers::<usize>().min_value(3).max_value(20));
        for step in 0..steps {
            // Host mutates state (creates new generations, possibly evicting old ones).
            if tc.draw(gs::booleans()) {
                let id =
                    format!("r-{}", tc.draw(gs::integers::<u8>().max_value(5)));
                let rid = run_id(&id);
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
                let (gen_id, root) =
                    phone_digest(&mut host_index, &host_synced);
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
                if let Some(more) = answer_phone_up(
                    &host_index,
                    &mut phone,
                    up,
                    512,
                    step as u64 + 1,
                ) {
                    in_flight.extend(more);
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
        let (final_gen, final_root) =
            phone_digest(&mut host_index, &host_synced);
        valid_roots.push(final_root);
        let ups = phone.reconcile_heartbeat(final_gen, &final_root);
        drain_phone_reconcile(
            &host_index,
            &mut phone,
            ups,
            512,
            1000,
            Some(64),
            |phone| assert!(valid_roots.contains(&phone.root_digest())),
        );
        assert_eq!(phone.root_digest(), final_root);
        assert_eq!(phone.synced, host_synced);
        assert!(phone.confirmed_generation() >= last_confirmed);
    }
}

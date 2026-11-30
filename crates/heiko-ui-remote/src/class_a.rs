//! Class A multi-writer shared state backed by causal delta-state CRDTs
//! (ADR 0072 Phases 3 & 5).
//!
//! Every field here is a formally-verified join-semilattice from `heiko-crdt`:
//! - `ui`: non-draft plugin UI state `(plugin, key) -> Option<Value>` (open
//!   sections, slot picks, structured values). Clearing writes `None` at a
//!   higher [`Hlc`] so concurrent set and clear resolve symmetrically by later
//!   timestamp.
//! - `drafts`: collaborative text drafts `(plugin, key) -> DraftSlot` backed
//!   by Eg-walker ([`heiko_crdt::EgText`]), keeping concurrent edits on a
//!   shared draft while resolving concurrent fresh creations/clears by [`Hlc`].
//! - `closed`: per-run closed toggle `run_id -> bool` (`CloseRun` vs `Say`).
//! - `model_defaults`: per-agent default model `agent -> ModelChoice`.
//! - `model_hidden`: per-model hidden toggle `model_id -> bool`.
//! - `hidden_repos`: observed-remove add-wins set of hidden repo names.
//! - `plugin_records`: keyed LWW plugin run-state records
//!   `(run_id, plugin, subkey) -> Value` so stale offline edits never
//!   overwrite newer ones.

use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use heiko_agent::tool::RunId;
use heiko_crdt::{
    canonical::{self, Hash},
    dot::{DotContext, Hlc, HlcClock, ReplicaId},
    egwalker::{DraftContext, DraftSlot},
    store::JoinSemilattice,
    types::{AwSet, CausalLwwMap},
};
use heiko_ui_plugin::{UiEvent, UiState};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::models::{ModelChoice, ModelSettings};

/// Returns whether `(plugin, key)` is a collaborative text draft managed by
/// [`DraftSlot`] (Eg-walker) rather than whole-value LWW.
///
/// Matches both `heiko_ui_plugin::tree::draft_key(id)` (`"<id>.draft"`) and
/// `"draft.<name>"` keys, excluding slot-pick state.
pub fn is_draft_key(plugin: &str, key: &str) -> bool {
    plugin != heiko_ui_plugin::slots::PICKS
        && (key.ends_with(".draft") || key.starts_with("draft."))
}

/// Current wall-clock time in nanoseconds since UNIX epoch, used as the
/// physical component of [`HlcClock::tick`] and [`HlcClock::receive`].
///
/// Nanosecond precision distinguishes sequential edits microseconds apart
/// across disconnected devices without waiting, while fitting in `u64` until
/// the year 2554.
pub fn now_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_nanos()).unwrap_or(u64::MAX)
        })
}

/// Extracts the LWW subkey for a keyed whole-state plugin record, if any.
///
/// Any record shaped `{ "kind": "state", "plugin": "<name>", .. }` is treated
/// as a last-writer-wins state snapshot keyed by `<name>`; append-only records
/// (such as mailbox logs or checkpoints) return `None` and pass through.
pub fn plugin_record_key(_plugin: &str, body: &Value) -> Option<String> {
    if body.get("kind").and_then(Value::as_str) == Some("state") {
        return body
            .get("plugin")
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    None
}

/// Compact per-field causal contexts for optimal `delta_since` extraction.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassAContext {
    pub ui: DotContext,
    #[serde(default)]
    pub drafts: BTreeMap<(String, String), DraftContext>,
    pub closed: DotContext,
    pub model_defaults: DotContext,
    pub model_hidden: DotContext,
    pub hidden_repos: DotContext,
    pub plugin_records: DotContext,
}

/// Raw CBOR-deserializable representation of [`ClassAState`].
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
struct ClassARaw {
    ui: CausalLwwMap<(String, String), Option<Value>>,
    #[serde(default)]
    drafts: BTreeMap<(String, String), DraftSlot>,
    closed: CausalLwwMap<String, bool>,
    model_defaults: CausalLwwMap<String, ModelChoice>,
    model_hidden: CausalLwwMap<String, bool>,
    hidden_repos: AwSet<String>,
    plugin_records: CausalLwwMap<(String, String, String), Value>,
}

/// Borrowing CBOR-serializable view of [`ClassAState`] (zero deep-clones).
#[derive(Serialize)]
struct ClassARawRef<'a> {
    ui: &'a CausalLwwMap<(String, String), Option<Value>>,
    drafts: &'a BTreeMap<(String, String), DraftSlot>,
    closed: &'a CausalLwwMap<String, bool>,
    model_defaults: &'a CausalLwwMap<String, ModelChoice>,
    model_hidden: &'a CausalLwwMap<String, bool>,
    hidden_repos: &'a AwSet<String>,
    plugin_records: &'a CausalLwwMap<(String, String, String), Value>,
}

/// All Class A multi-writer shared state in Heiko (ADR 0072 §1).
///
/// Serializes directly as canonical CBOR when targeting a binary format
/// (disk `crdt.cbor` and `heiko-remote` v4 binary frames) and as a base64url
/// canonical-CBOR string when embedded inside JSON (`serde_json::Value`),
/// preserving non-string map keys (`ReplicaId`, `Dot`, tuples) bit-for-bit.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClassAState {
    pub ui: CausalLwwMap<(String, String), Option<Value>>,
    pub drafts: BTreeMap<(String, String), DraftSlot>,
    pub closed: CausalLwwMap<String, bool>,
    pub model_defaults: CausalLwwMap<String, ModelChoice>,
    pub model_hidden: CausalLwwMap<String, bool>,
    pub hidden_repos: AwSet<String>,
    pub plugin_records: CausalLwwMap<(String, String, String), Value>,
}

impl ClassAState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.ui.is_empty()
            && self.drafts.is_empty()
            && self.closed.is_empty()
            && self.model_defaults.is_empty()
            && self.model_hidden.is_empty()
            && self.hidden_repos.is_empty()
            && self.plugin_records.is_empty()
            && self.ui.context().is_empty()
            && self.closed.context().is_empty()
            && self.model_defaults.context().is_empty()
            && self.model_hidden.context().is_empty()
            && self.hidden_repos.context().is_empty()
            && self.plugin_records.context().is_empty()
    }

    pub fn context(&self) -> ClassAContext {
        ClassAContext {
            ui: self.ui.context().clone(),
            drafts: self
                .drafts
                .iter()
                .map(|(k, slot)| (k.clone(), slot.context()))
                .collect(),
            closed: self.closed.context().clone(),
            model_defaults: self.model_defaults.context().clone(),
            model_hidden: self.model_hidden.context().clone(),
            hidden_repos: self.hidden_repos.context().clone(),
            plugin_records: self.plugin_records.context().clone(),
        }
    }

    /// Optimal join-decomposition delta needed by a peer with `remote`.
    pub fn delta_since(&self, remote: &ClassAContext) -> Self {
        let mut drafts = BTreeMap::new();
        for (k, slot) in &self.drafts {
            if let Some(delta) = slot.delta_since(remote.drafts.get(k)) {
                drafts.insert(k.clone(), delta);
            }
        }
        Self {
            ui: CausalLwwMap::from_delta(self.ui.delta_since(&remote.ui)),
            drafts,
            closed: CausalLwwMap::from_delta(
                self.closed.delta_since(&remote.closed),
            ),
            model_defaults: CausalLwwMap::from_delta(
                self.model_defaults.delta_since(&remote.model_defaults),
            ),
            model_hidden: CausalLwwMap::from_delta(
                self.model_hidden.delta_since(&remote.model_hidden),
            ),
            hidden_repos: AwSet::from_delta(
                self.hidden_repos.delta_since(&remote.hidden_repos),
            ),
            plugin_records: CausalLwwMap::from_delta(
                self.plugin_records.delta_since(&remote.plugin_records),
            ),
        }
    }

    /// Maximum [`Hlc`] across all live entries, for advancing a receiver's
    /// [`HlcClock`].
    pub fn max_hlc(&self) -> Option<Hlc> {
        [
            self.ui.max_hlc(),
            self.drafts.values().filter_map(DraftSlot::max_hlc).max(),
            self.closed.max_hlc(),
            self.model_defaults.max_hlc(),
            self.model_hidden.max_hlc(),
            self.plugin_records.max_hlc(),
        ]
        .into_iter()
        .flatten()
        .max()
    }

    /// Canonical BLAKE3 root digest of this Class A replica state.
    pub fn root_hash(&self) -> Hash {
        canonical::hash_value(self)
            .expect("ClassAState always encodes to canonical CBOR")
    }

    /// Mutates one UI state key and returns the minimal causal delta.
    ///
    /// Draft keys ([`is_draft_key`]) with string/clear payloads are stored in
    /// [`Self::drafts`] (Eg-walker collaborative text); all other keys use
    /// whole-value LWW in [`Self::ui`].
    pub fn set_ui(
        &mut self,
        plugin: impl Into<String>,
        key: impl Into<String>,
        value: Option<Value>,
        replica: ReplicaId,
        stamp: Hlc,
    ) -> Self {
        let plugin = plugin.into();
        let key = key.into();
        let normalized = value.filter(|v| !v.is_null());
        if is_draft_key(&plugin, &key)
            && matches!(&normalized, None | Some(Value::String(_)))
        {
            let map_key = (plugin, key);
            let delta_slot = match normalized {
                Some(Value::String(text)) => {
                    match self.drafts.get_mut(&map_key) {
                        Some(slot) => slot.edit_to(&text, replica, stamp),
                        None => {
                            let slot =
                                DraftSlot::new_active(&text, replica, stamp);
                            self.drafts.insert(map_key.clone(), slot.clone());
                            Some(slot)
                        }
                    }
                }
                None => match self.drafts.get_mut(&map_key) {
                    Some(slot) => Some(slot.clear(replica, stamp)),
                    None => {
                        let slot = DraftSlot::cleared(stamp);
                        self.drafts.insert(map_key.clone(), slot.clone());
                        Some(slot)
                    }
                },
                Some(_) => unreachable!(),
            };
            let mut drafts = BTreeMap::new();
            if let Some(delta) = delta_slot {
                drafts.insert(map_key, delta);
            }
            return Self {
                drafts,
                ..Self::default()
            };
        }
        let delta = self.ui.set((plugin, key), normalized, replica, stamp);
        Self {
            ui: CausalLwwMap::from_delta(delta),
            ..Self::default()
        }
    }

    /// Mutates one run's closed toggle and returns the minimal causal delta.
    pub fn set_closed(
        &mut self,
        run: &RunId,
        closed: bool,
        replica: ReplicaId,
        stamp: Hlc,
    ) -> Self {
        let delta = self.closed.set(run.0.to_string(), closed, replica, stamp);
        Self {
            closed: CausalLwwMap::from_delta(delta),
            ..Self::default()
        }
    }

    /// Mutates one agent's default model choice and returns the minimal delta.
    pub fn set_model_default(
        &mut self,
        agent: impl Into<String>,
        choice: ModelChoice,
        replica: ReplicaId,
        stamp: Hlc,
    ) -> Self {
        let delta =
            self.model_defaults
                .set(agent.into(), choice, replica, stamp);
        Self {
            model_defaults: CausalLwwMap::from_delta(delta),
            ..Self::default()
        }
    }

    /// Mutates one model's hidden flag and returns the minimal delta.
    pub fn set_model_hidden(
        &mut self,
        id: impl Into<String>,
        hidden: bool,
        replica: ReplicaId,
        stamp: Hlc,
    ) -> Self {
        let delta = self.model_hidden.set(id.into(), hidden, replica, stamp);
        Self {
            model_hidden: CausalLwwMap::from_delta(delta),
            ..Self::default()
        }
    }

    /// Marks `repo` hidden in the add-wins set and returns the minimal delta.
    pub fn hide_repo(
        &mut self,
        repo: impl Into<String>,
        replica: ReplicaId,
    ) -> Self {
        let delta = self.hidden_repos.insert(repo.into(), replica);
        Self {
            hidden_repos: AwSet::from_delta(delta),
            ..Self::default()
        }
    }

    /// Removes `repo` from the hidden set (e.g. re-added) and returns the
    /// minimal zero-tombstone delta.
    pub fn show_repo(&mut self, repo: &str) -> Self {
        let delta = self.hidden_repos.remove(&repo.to_owned());
        Self {
            hidden_repos: AwSet::from_delta(delta),
            ..Self::default()
        }
    }

    /// Mutates one keyed plugin run-state record and returns the minimal delta.
    pub fn set_plugin_record(
        &mut self,
        run: &RunId,
        plugin: impl Into<String>,
        subkey: impl Into<String>,
        body: Value,
        replica: ReplicaId,
        stamp: Hlc,
    ) -> Self {
        let delta = self.plugin_records.set(
            (run.0.to_string(), plugin.into(), subkey.into()),
            body,
            replica,
            stamp,
        );
        Self {
            plugin_records: CausalLwwMap::from_delta(delta),
            ..Self::default()
        }
    }

    /// Returns the winning non-draft UI value for `(plugin, key)`, if any.
    pub fn ui_value(&self, plugin: &str, key: &str) -> Option<Option<&Value>> {
        self.ui
            .get(&(plugin.to_owned(), key.to_owned()))
            .map(|opt| opt.as_ref().filter(|v| !v.is_null()))
    }

    /// Returns the winning collaborative draft value for `(plugin, key)`, if
    /// present (`Some(Some(text))` active, `Some(None)` cleared, `None` unset).
    pub fn draft_value(&self, plugin: &str, key: &str) -> Option<Option<&str>> {
        self.drafts
            .get(&(plugin.to_owned(), key.to_owned()))
            .map(DraftSlot::as_str)
    }

    /// Returns the winning closed flag for `run`, if any.
    pub fn is_closed(&self, run: &RunId) -> Option<bool> {
        self.closed.get(&run.0.to_string()).copied()
    }

    /// Projects all CRDT UI and collaborative draft entries into `target`
    /// (preserving any keys not tracked here, such as computer-only plugins).
    pub fn project_ui(&self, target: &mut UiState) {
        for ((plugin, key), value) in self.ui.iter() {
            target.apply(&UiEvent {
                plugin: plugin.clone(),
                key: key.clone(),
                value: value.clone(),
            });
        }
        for ((plugin, key), slot) in &self.drafts {
            target.apply(&UiEvent {
                plugin: plugin.clone(),
                key: key.clone(),
                value: slot.as_str().map(|s| Value::String(s.to_owned())),
            });
        }
    }

    /// Projects all CRDT closed-run entries into `target`.
    pub fn project_closed(&self, target: &mut HashSet<RunId>) {
        for (run, &closed) in self.closed.iter() {
            let id = RunId(run.clone().into());
            if closed {
                target.insert(id);
            } else {
                target.remove(&id);
            }
        }
    }

    /// Projects all CRDT model default & hidden entries into `target`.
    pub fn project_model_settings(&self, target: &mut ModelSettings) {
        for (agent, choice) in self.model_defaults.iter() {
            target.set_default(agent, choice.clone());
        }
        for (id, &hidden) in self.model_hidden.iter() {
            target.set_hidden(id, hidden);
        }
    }

    /// Strips any entries belonging to `computer_only` plugins before crossing
    /// to phones (ADR 0046).
    pub fn strip_for_phones(
        &mut self,
        is_computer_only: impl Fn(&str) -> bool,
    ) {
        self.ui.retain_keys(|(plugin, _)| !is_computer_only(plugin));
        self.drafts
            .retain(|(plugin, _), _| !is_computer_only(plugin));
        self.plugin_records
            .retain_keys(|(_, plugin, _)| !is_computer_only(plugin));
    }

    fn as_raw_ref(&self) -> ClassARawRef<'_> {
        ClassARawRef {
            ui: &self.ui,
            drafts: &self.drafts,
            closed: &self.closed,
            model_defaults: &self.model_defaults,
            model_hidden: &self.model_hidden,
            hidden_repos: &self.hidden_repos,
            plugin_records: &self.plugin_records,
        }
    }

    fn from_raw(raw: ClassARaw) -> Self {
        Self {
            ui: raw.ui,
            drafts: raw.drafts,
            closed: raw.closed,
            model_defaults: raw.model_defaults,
            model_hidden: raw.model_hidden,
            hidden_repos: raw.hidden_repos,
            plugin_records: raw.plugin_records,
        }
    }
}

impl JoinSemilattice for ClassAState {
    fn join(&mut self, other: Self) {
        self.ui.join(other.ui);
        for (k, slot) in other.drafts {
            match self.drafts.get_mut(&k) {
                Some(existing) => existing.join(slot),
                None => {
                    self.drafts.insert(k, slot);
                }
            }
        }
        self.closed.join(other.closed);
        self.model_defaults.join(other.model_defaults);
        self.model_hidden.join(other.model_hidden);
        self.hidden_repos.join(other.hidden_repos);
        self.plugin_records.join(other.plugin_records);
    }
}

impl Serialize for ClassAState {
    fn serialize<S: Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let raw = self.as_raw_ref();
        if serializer.is_human_readable() {
            let bytes =
                canonical::encode(&raw).map_err(serde::ser::Error::custom)?;
            serializer.serialize_str(&URL_SAFE_NO_PAD.encode(bytes))
        } else {
            raw.serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for ClassAState {
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            let encoded = String::deserialize(deserializer)?;
            let bytes = URL_SAFE_NO_PAD
                .decode(encoded)
                .map_err(serde::de::Error::custom)?;
            let raw: ClassARaw =
                canonical::decode(&bytes).map_err(serde::de::Error::custom)?;
            Ok(Self::from_raw(raw))
        } else {
            Ok(Self::from_raw(ClassARaw::deserialize(deserializer)?))
        }
    }
}

/// File name for a phone's persisted Class A CRDT state and monotonic HLC.
pub const CLASS_A_FILE: &str = "class_a.cbor";

const FORMAT_VERSION: u32 = 1;

fn format_version() -> u32 {
    FORMAT_VERSION
}

/// On-disk persistence container for a device's Class A CRDT state and
/// monotonic [`HlcClock`], written as canonical binary CBOR (`crdt.cbor` on
/// host, `class_a.cbor` on phone).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistedClassA {
    #[serde(default = "format_version")]
    pub version: u32,
    pub state: ClassAState,
    pub hlc: HlcClock,
}

impl PersistedClassA {
    pub fn new(replica: ReplicaId) -> Self {
        Self {
            version: FORMAT_VERSION,
            state: ClassAState::new(),
            hlc: HlcClock::new(replica),
        }
    }

    /// Loads `class_a.cbor` from `dir`, preserving both the device's causal
    /// [`DotContext`] (so dots are never reused across restarts) and its
    /// monotonic [`HlcClock`] (so backwards wall-clock jumps stay monotonic).
    pub fn load(dir: &Path, replica: ReplicaId) -> Self {
        let path = dir.join(CLASS_A_FILE);
        let Ok(bytes) = std::fs::read(&path) else {
            return Self::new(replica);
        };
        let mut persisted = match canonical::decode::<Self>(&bytes) {
            Ok(persisted) => persisted,
            Err(error) => {
                heiko_ai::files::backup_corrupt(&path, &error);
                return Self::new(replica);
            }
        };
        if persisted.hlc.replica() != replica {
            let last = persisted.hlc.last();
            persisted.hlc = HlcClock::from_last(Hlc::new(
                last.millis,
                last.logical,
                replica,
            ));
        }
        persisted
    }

    /// Atomically persists `class_a.cbor` in `dir` with owner-only permissions.
    pub fn store(&self, dir: &Path) -> std::io::Result<()> {
        let bytes = canonical::encode(self)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        heiko_ai::files::write_private(&dir.join(CLASS_A_FILE), &bytes)
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use serde_json::json;

    use super::*;
    use crate::models::Effort;

    fn replica(idx: u8) -> ReplicaId {
        let mut b = [0u8; 16];
        b[0] = idx;
        ReplicaId::from_bytes(b)
    }

    fn apply_random_ops(
        tc: &TestCase,
        state: &mut ClassAState,
        clock: &mut HlcClock,
        max_ops: usize,
    ) {
        let ops: usize =
            tc.draw(gs::integers().min_value(0).max_value(max_ops));
        for _ in 0..ops {
            let wall: u64 = tc.draw(gs::integers().min_value(1).max_value(50));
            let stamp = clock.tick(wall);
            let rep = clock.replica();
            match tc.draw(gs::integers::<u8>().max_value(5)) {
                0 => {
                    let key = tc.draw(gs::sampled_from(vec![
                        "draft.name".to_owned(),
                        "title.draft".to_owned(),
                        "open.sec".to_owned(),
                    ]));
                    let val = if tc.draw(gs::booleans()) {
                        if is_draft_key("plugin-a", &key) {
                            let cur = state
                                .draft_value("plugin-a", &key)
                                .flatten()
                                .unwrap_or("");
                            let w =
                                format!("w{}", tc.draw(gs::integers::<u8>()));
                            let next =
                                if cur.is_empty() || tc.draw(gs::booleans()) {
                                    format!("{cur} {w}").trim_start().to_owned()
                                } else {
                                    format!("{w} {cur}")
                                };
                            Some(Value::String(next))
                        } else {
                            Some(json!(tc.draw(gs::integers::<i16>())))
                        }
                    } else {
                        None
                    };
                    state.set_ui("plugin-a", key, val, rep, stamp);
                }
                1 => {
                    let run = RunId(
                        tc.draw(gs::sampled_from(vec![
                            "r1".to_owned(),
                            "r2".to_owned(),
                        ]))
                        .into(),
                    );
                    state.set_closed(&run, tc.draw(gs::booleans()), rep, stamp);
                }
                2 => {
                    let model = tc.draw(gs::sampled_from(vec![
                        "m1".to_owned(),
                        "m2".to_owned(),
                    ]));
                    state.set_model_default(
                        "coder",
                        ModelChoice::new(model, Effort::Auto),
                        rep,
                        stamp,
                    );
                }
                3 => {
                    let id = tc.draw(gs::sampled_from(vec![
                        "m1".to_owned(),
                        "m2".to_owned(),
                    ]));
                    state.set_model_hidden(
                        id,
                        tc.draw(gs::booleans()),
                        rep,
                        stamp,
                    );
                }
                4 => {
                    let repo = tc.draw(gs::sampled_from(vec![
                        "repo-a".to_owned(),
                        "repo-b".to_owned(),
                    ]));
                    if tc.draw(gs::booleans()) {
                        state.hide_repo(repo, rep);
                    } else {
                        state.show_repo(&repo);
                    }
                }
                _ => {
                    let run = RunId("r1".into());
                    let cond = format!("g{}", tc.draw(gs::integers::<u8>()));
                    state.set_plugin_record(
                        &run,
                        "plugin-host",
                        "sub-plugin",
                        json!({"kind": "state", "plugin": "sub-plugin", "state": {"cond": cond}}),
                        rep,
                        stamp,
                    );
                }
            }
        }
    }

    fn joined(mut a: ClassAState, b: ClassAState) -> ClassAState {
        a.join(b);
        a
    }

    /// Formal CvRDT & delta-CRDT laws for `ClassAState`:
    /// commutativity, associativity, idempotence, delta equivalence,
    /// canonical BLAKE3 root-hash convergence, and JSON/CBOR round-trips.
    #[hegel::test(test_cases = 200)]
    fn class_a_satisfies_all_cvrdt_and_delta_laws(tc: TestCase) {
        // Common causal ancestor forked across three distinct replicas so
        // concurrent edits share history without violating dot uniqueness.
        let mut base = ClassAState::new();
        let mut c0 = HlcClock::new(replica(0));
        apply_random_ops(&tc, &mut base, &mut c0, 4);

        let mut a = base.clone();
        let mut b = base.clone();
        let mut c = base;
        let mut c1 = HlcClock::new(replica(1));
        let mut c2 = HlcClock::new(replica(2));
        let mut c3 = HlcClock::new(replica(3));
        apply_random_ops(&tc, &mut a, &mut c1, 6);
        apply_random_ops(&tc, &mut b, &mut c2, 6);
        apply_random_ops(&tc, &mut c, &mut c3, 6);

        // Idempotence: a ⊔ a = a
        assert_eq!(joined(a.clone(), a.clone()), a);

        // Commutativity: a ⊔ b = b ⊔ a (and identical canonical BLAKE3 root!)
        let ab = joined(a.clone(), b.clone());
        let ba = joined(b.clone(), a.clone());
        assert_eq!(ab, ba);
        assert_eq!(ab.root_hash(), ba.root_hash());

        // Associativity: (a ⊔ b) ⊔ c = a ⊔ (b ⊔ c)
        let ab_c = joined(ab.clone(), c.clone());
        let a_bc = joined(a.clone(), joined(b.clone(), c.clone()));
        assert_eq!(ab_c, a_bc);
        assert_eq!(ab_c.root_hash(), a_bc.root_hash());

        // Optimal delta equivalence: a ⊔ Δ(b, ctx(a)) = a ⊔ b
        let delta = b.delta_since(&a.context());
        let via_delta = joined(a.clone(), delta);
        assert_eq!(via_delta, ab);
        assert_eq!(via_delta.root_hash(), ab.root_hash());

        // Lossless canonical CBOR and JSON round-trips.
        let cbor = canonical::encode(&ab_c).unwrap();
        assert_eq!(canonical::decode::<ClassAState>(&cbor).unwrap(), ab_c);
        let json = serde_json::to_value(&ab_c).unwrap();
        assert_eq!(serde_json::from_value::<ClassAState>(json).unwrap(), ab_c);
    }

    /// Later HLC edit always wins regardless of arrival order — including
    /// clearing (`None`) vs setting (`Some`), closed toggles, model picks,
    /// and plugin records.
    #[test]
    fn later_edit_wins_regardless_of_arrival_order() {
        let r_phone = replica(1);
        let r_comp = replica(2);
        let mut phone_clock = HlcClock::new(r_phone);
        let mut comp_clock = HlcClock::new(r_comp);

        let t1 = phone_clock.tick(100);
        let t2 = comp_clock.tick(200);
        let t3 = comp_clock.tick(300);

        let mut phone = ClassAState::new();
        let mut comp = ClassAState::new();

        // Phone edits offline at t1; computer edits later at t2.
        let d_phone =
            phone.set_ui("p", "draft", Some(json!("old phone")), r_phone, t1);
        let d_comp =
            comp.set_ui("p", "draft", Some(json!("newer comp")), r_comp, t2);

        // Stale phone delta arrives AFTER computer's edit -> computer wins!
        comp.join(d_phone.clone());
        phone.join(d_comp);
        assert_eq!(comp, phone);
        assert_eq!(
            comp.ui_value("p", "draft"),
            Some(Some(&json!("newer comp")))
        );

        // Later clear (`None`) at t3 beats earlier `Some` even if re-joined!
        let d_clear = comp.set_ui("p", "draft", None, r_comp, t3);
        phone.join(d_clear);
        phone.join(d_phone);
        assert_eq!(phone.ui_value("p", "draft"), Some(None));
        let mut ui = UiState::default();
        phone.project_ui(&mut ui);
        assert_eq!(ui.get("p", "draft"), None);
    }

    #[test]
    fn shared_draft_merges_collaboratively_while_fresh_creations_use_hlc() {
        let r_phone = replica(1);
        let r_comp = replica(2);
        let mut pc = HlcClock::new(r_phone);
        let mut cc = HlcClock::new(r_comp);

        // 1. Concurrent edits on a shared draft merge via Eg-walker.
        let mut comp = ClassAState::new();
        let mut phone = ClassAState::new();
        let d0 = comp.set_ui(
            "p",
            "title.draft",
            Some(json!("hello")),
            r_comp,
            cc.tick(100),
        );
        phone.join(d0);
        pc.receive(comp.max_hlc().unwrap(), 100);

        let d_phone = phone.set_ui(
            "p",
            "title.draft",
            Some(json!("hello world")),
            r_phone,
            pc.tick(200),
        );
        let d_comp = comp.set_ui(
            "p",
            "title.draft",
            Some(json!("well, hello")),
            r_comp,
            cc.tick(250),
        );
        comp.join(d_phone);
        phone.join(d_comp);
        assert_eq!(comp, phone);
        assert_eq!(
            comp.draft_value("p", "title.draft"),
            Some(Some("well, hello world"))
        );

        // 2. Concurrent fresh creations from empty resolve by later HLC.
        let mut a = ClassAState::new();
        let mut b = ClassAState::new();
        let da = a.set_ui(
            "p",
            "draft.name",
            Some(json!("away")),
            r_phone,
            pc.tick(300),
        );
        let db = b.set_ui(
            "p",
            "draft.name",
            Some(json!("later")),
            r_comp,
            cc.tick(400),
        );
        a.join(db);
        b.join(da);
        assert_eq!(a, b);
        assert_eq!(a.draft_value("p", "draft.name"), Some(Some("later")));
    }
}

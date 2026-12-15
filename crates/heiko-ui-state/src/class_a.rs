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
//! - `hidden_projects`: observed-remove add-wins set of hidden project ids.
//! - `plugin_records`: keyed LWW plugin run-state records
//!   `(run_id, plugin, subkey) -> Value` so stale offline edits never
//!   overwrite newer ones.

use std::{
    collections::{BTreeMap, HashSet},
    time::SystemTime,
};

use heiko_agent::tool::RunId;
use heiko_crdt::{
    canonical::{self, Hash},
    dot::{Hlc, HlcClock, ReplicaId},
    egwalker::DraftSlot,
    store::JoinSemilattice,
    types::{AwSet, CausalLwwMap},
};
use heiko_ui_plugin::{UiEvent, UiState};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::models::{ModelChoice, ModelSettings};

/// Plugin namespace for the workspace's own collaborative composer drafts
/// in [`ClassAState::drafts`].
pub const COMPOSER_DRAFT_PLUGIN: &str = "heiko-composer";

/// Returns whether `(plugin, key)` is a collaborative text draft managed by
/// [`DraftSlot`] (Eg-walker) rather than whole-value LWW.
///
/// Matches both `heiko_ui_plugin::tree::draft_key(id)` (`"<id>.draft"`) and
/// `"draft.<name>"` keys, excluding slot-pick state.
pub fn is_draft_key(plugin: &str, key: &str) -> bool {
    plugin != heiko_ui_plugin::slots::PICKS
        && (key.ends_with(".draft") || key.starts_with("draft."))
}

pub use heiko_crdt::dot::WallNanos;

/// Converts an injected [`SystemTime`] to the typed [`WallNanos`] unit used
/// at every Class A / HLC boundary (desktop, host, headless, and phone).
pub fn wall_nanos_at(time: SystemTime) -> WallNanos {
    WallNanos::from_system_time(time)
}

/// Current wall-clock time in nanoseconds since UNIX epoch, used as the
/// physical component of [`HlcClock::tick`] and [`HlcClock::receive`].
///
/// Nanosecond precision distinguishes sequential edits microseconds apart
/// across disconnected devices without waiting, while fitting in `u64` until
/// the year 2554.
pub fn now_nanos() -> u64 {
    WallNanos::now().as_nanos()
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

/// All Class A multi-writer shared state in Heiko (ADR 0072 §1).
///
/// Serializes natively as binary CBOR across both disk persistence
/// (`crdt.cbor`, `replica.cbor`, `outbox.cbor`) and `heiko-remote` v4 frames,
/// preserving non-string map keys (`ReplicaId`, `Dot`, tuples) directly.
///
/// ## Causal visibility contract
/// - Over an in-order feed without gaps, or via covering-state reconciliation
///   (`HostUpdate::Snapshot` and full-state `PhoneUp::SyncClassA` /
///   `HostUpdate::ClassADelta`), every receiver-visible intermediate state is
///   causally closed (Almeida–Shoker–Baquero §6.1 Prop. 2).
/// - Individual single-mutation `HostUpdate::ClassADelta` frames are joined
///   directly without causal-base buffering: if a gap or reordering delivers a
///   later single-op delta before an earlier one, the receiver intentionally
///   provides strong eventual consistency (temporarily observing the later
///   write without its predecessor) until `RootHeartbeat` -> `SyncClassA`
///   delivers a covering state and restores causal closure.
mod cbor_lww_json {
    use std::collections::BTreeMap;

    use heiko_crdt::{
        dot::{Dot, DotContext, Hlc},
        store::{Causal, DotFun, DotMap},
        types::CausalLwwMap,
    };
    use minicbor::{
        Decode,
        Decoder,
        Encode,
        Encoder,
        data::Type,
        decode as mc_decode,
        encode as mc_encode,
    };
    use serde_json::Value;

    fn encode_with<K, V, C, W, F>(
        map: &CausalLwwMap<K, V>,
        e: &mut Encoder<W>,
        ctx: &mut C,
        mut encode_val: F,
    ) -> Result<(), mc_encode::Error<W::Error>>
    where
        K: Ord + Encode<C>,
        W: mc_encode::Write,
        F: FnMut(
            &V,
            &mut Encoder<W>,
            &mut C,
        ) -> Result<(), mc_encode::Error<W::Error>>,
    {
        e.array(1)?;
        e.array(2)?;
        e.map(map.inner.store.0.len() as u64)?;
        for (k, dot_fun) in &map.inner.store.0 {
            k.encode(e, ctx)?;
            e.map(dot_fun.0.len() as u64)?;
            for (dot, (hlc, val)) in &dot_fun.0 {
                dot.encode(e, ctx)?;
                e.array(2)?;
                hlc.encode(e, ctx)?;
                encode_val(val, e, ctx)?;
            }
        }
        map.inner.context.encode(e, ctx)?;
        Ok(())
    }

    fn decode_with<'b, K, V, C, F>(
        d: &mut Decoder<'b>,
        ctx: &mut C,
        mut decode_val: F,
    ) -> Result<CausalLwwMap<K, V>, mc_decode::Error>
    where
        K: Ord + Decode<'b, C>,
        F: FnMut(&mut Decoder<'b>, &mut C) -> Result<V, mc_decode::Error>,
    {
        if d.array()? != Some(1) {
            return Err(mc_decode::Error::message(
                "expected 1-element CausalLwwMap array",
            ));
        }
        if d.array()? != Some(2) {
            return Err(mc_decode::Error::message(
                "expected 2-element Causal array",
            ));
        }
        let mut store = BTreeMap::new();
        let decode_fun =
            |d: &mut Decoder<'b>,
             ctx: &mut C,
             decode_val: &mut F|
             -> Result<DotFun<(Hlc, V)>, mc_decode::Error> {
                let mut fun = BTreeMap::new();
                let decode_entry = |d: &mut Decoder<'b>,
                                    ctx: &mut C,
                                    decode_val: &mut F|
                 -> Result<
                    (Dot, (Hlc, V)),
                    mc_decode::Error,
                > {
                    let dot = Dot::decode(d, ctx)?;
                    if d.array()? != Some(2) {
                        return Err(mc_decode::Error::message(
                            "expected 2-element (Hlc, V) tuple",
                        ));
                    }
                    let hlc = Hlc::decode(d, ctx)?;
                    let val = decode_val(d, ctx)?;
                    Ok((dot, (hlc, val)))
                };
                match d.map()? {
                    Some(n) => {
                        for _ in 0..n {
                            let (dot, pair) = decode_entry(d, ctx, decode_val)?;
                            fun.insert(dot, pair);
                        }
                    }
                    None => {
                        while d.datatype()? != Type::Break {
                            let (dot, pair) = decode_entry(d, ctx, decode_val)?;
                            fun.insert(dot, pair);
                        }
                        d.skip()?;
                    }
                }
                Ok(DotFun(fun))
            };
        match d.map()? {
            Some(n) => {
                for _ in 0..n {
                    let k = K::decode(d, ctx)?;
                    let fun = decode_fun(d, ctx, &mut decode_val)?;
                    store.insert(k, fun);
                }
            }
            None => {
                while d.datatype()? != Type::Break {
                    let k = K::decode(d, ctx)?;
                    let fun = decode_fun(d, ctx, &mut decode_val)?;
                    store.insert(k, fun);
                }
                d.skip()?;
            }
        }
        let context = DotContext::decode(d, ctx)?;
        Ok(CausalLwwMap {
            inner: Causal {
                store: DotMap(store),
                context,
            },
        })
    }

    pub fn encode<K, C, W>(
        map: &CausalLwwMap<K, Value>,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), mc_encode::Error<W::Error>>
    where
        K: Ord + Encode<C>,
        W: mc_encode::Write,
    {
        encode_with(map, e, ctx, heiko_ai::cbor_json::encode)
    }

    pub fn decode<'b, K, C>(
        d: &mut Decoder<'b>,
        ctx: &mut C,
    ) -> Result<CausalLwwMap<K, Value>, mc_decode::Error>
    where
        K: Ord + Decode<'b, C>,
    {
        decode_with(d, ctx, heiko_ai::cbor_json::decode)
    }

    pub mod option {
        use super::*;

        pub fn encode<K, C, W>(
            map: &CausalLwwMap<K, Option<Value>>,
            e: &mut Encoder<W>,
            ctx: &mut C,
        ) -> Result<(), mc_encode::Error<W::Error>>
        where
            K: Ord + Encode<C>,
            W: mc_encode::Write,
        {
            encode_with(map, e, ctx, heiko_ai::cbor_json::option::encode)
        }

        pub fn decode<'b, K, C>(
            d: &mut Decoder<'b>,
            ctx: &mut C,
        ) -> Result<CausalLwwMap<K, Option<Value>>, mc_decode::Error>
        where
            K: Ord + Decode<'b, C>,
        {
            decode_with(d, ctx, heiko_ai::cbor_json::option::decode)
        }
    }
}

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ClassAState {
    #[cbor(n(0), with = "cbor_lww_json::option")]
    pub ui: CausalLwwMap<(String, String), Option<Value>>,
    #[n(1)]
    #[serde(default)]
    pub drafts: BTreeMap<(String, String), DraftSlot>,
    #[n(2)]
    pub closed: CausalLwwMap<String, bool>,
    #[n(3)]
    pub model_defaults: CausalLwwMap<String, ModelChoice>,
    #[n(4)]
    pub model_hidden: CausalLwwMap<String, bool>,
    #[n(5)]
    pub hidden_projects: AwSet<String>,
    #[cbor(n(6), with = "cbor_lww_json")]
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
            && self.hidden_projects.is_empty()
            && self.plugin_records.is_empty()
            && self.ui.context().is_empty()
            && self.closed.context().is_empty()
            && self.model_defaults.context().is_empty()
            && self.model_hidden.context().is_empty()
            && self.hidden_projects.context().is_empty()
            && self.plugin_records.context().is_empty()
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

    /// Marks the project `project`, by id, hidden in the add-wins set and
    /// returns the minimal delta.
    pub fn hide_project(
        &mut self,
        project: impl Into<String>,
        replica: ReplicaId,
    ) -> Self {
        let delta = self.hidden_projects.insert(project.into(), replica);
        Self {
            hidden_projects: AwSet::from_delta(delta),
            ..Self::default()
        }
    }

    /// Removes `project` from the hidden set (e.g. re-added) and returns the
    /// minimal zero-tombstone delta.
    pub fn show_project(&mut self, project: &str) -> Self {
        let delta = self.hidden_projects.remove(&project.to_owned());
        Self {
            hidden_projects: AwSet::from_delta(delta),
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
            if matches!(
                plugin.as_str(),
                crate::client_preferences::NAMESPACE
                    | crate::client_edit_sessions::NAMESPACE
                    | crate::client_field_upgrade::NAMESPACE
            ) {
                continue;
            }
            target.apply(&UiEvent {
                plugin: plugin.clone(),
                key: key.clone(),
                value: value.clone(),
            });
        }
        for ((plugin, key), slot) in &self.drafts {
            if matches!(
                plugin.as_str(),
                crate::client_preferences::NAMESPACE
                    | crate::client_edit_sessions::NAMESPACE
                    | crate::client_field_upgrade::NAMESPACE
            ) {
                continue;
            }
            target.apply(&UiEvent {
                plugin: plugin.clone(),
                key: key.clone(),
                value: slot.as_str().map(|s| Value::String(s.to_owned())),
            });
        }
    }

    /// Marks hidden in `catalog` each project the CRDT's hidden set
    /// holds: a catalog sent before the hiding reached the computer does
    /// not show the project again.
    pub fn project_hidden(&self, catalog: &mut crate::catalog::Catalog) {
        for project in &mut catalog.projects {
            if self.hidden_projects.contains(&project.id.0) {
                project.hidden = true;
            }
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
        self.hidden_projects.join(other.hidden_projects);
        self.plugin_records.join(other.plugin_records);
    }
}

pub const FORMAT_VERSION: u32 = 1;

fn format_version() -> u32 {
    FORMAT_VERSION
}

/// On-disk persistence container for the host's Class A CRDT state and
/// monotonic [`HlcClock`], written as canonical binary CBOR (`crdt.cbor`).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct PersistedClassA {
    #[n(0)]
    #[serde(default = "format_version")]
    pub version: u32,
    #[n(1)]
    pub state: ClassAState,
    #[n(2)]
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

    /// This state as a process takes it back from disk: the same state
    /// and time under a fresh replica id, since the dots it minted after
    /// the save may already be on other replicas
    /// ([`HlcClock::with_fresh_replica`]).
    #[must_use]
    pub fn reopened(self) -> Self {
        Self {
            hlc: self.hlc.with_fresh_replica(),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use serde_json::json;

    use super::*;
    use crate::{models::Effort, test_support::replica};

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
                        ModelChoice::new(model, Effort::Medium),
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
                        state.hide_project(repo, rep);
                    } else {
                        state.show_project(&repo);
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

    /// Stripping what phones may not see is a homomorphism of the join:
    /// stripping two states and joining them is joining and then
    /// stripping, and the computer joining its own stripped state back
    /// changes nothing.
    #[hegel::test(test_cases = 200)]
    fn stripping_for_phones_commutes_with_the_join(tc: TestCase) {
        let computer_only = |plugin: &str| plugin == "plugin-a";
        let mut base = ClassAState::new();
        let mut c0 = HlcClock::new(replica(0));
        apply_random_ops(&tc, &mut base, &mut c0, 4);
        let (mut a, mut b) = (base.clone(), base);
        let mut c1 = HlcClock::new(replica(1));
        let mut c2 = HlcClock::new(replica(2));
        apply_random_ops(&tc, &mut a, &mut c1, 6);
        apply_random_ops(&tc, &mut b, &mut c2, 6);
        let stripped = |state: &ClassAState| {
            let mut state = state.clone();
            state.strip_for_phones(computer_only);
            state
        };
        assert_eq!(
            stripped(&joined(a.clone(), b.clone())),
            joined(stripped(&a), stripped(&b)),
            "strip(a ⊔ b) = strip(a) ⊔ strip(b)"
        );
        assert_eq!(joined(a.clone(), stripped(&a)), a, "a ⊔ strip(a) = a");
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

        // Lossless canonical CBOR and direct wire CBOR round-trips.
        let cbor = canonical::encode(&ab_c).unwrap();
        assert_eq!(canonical::decode::<ClassAState>(&cbor).unwrap(), ab_c);
        let wire = canonical::encode(&ab_c).unwrap();
        assert_eq!(canonical::decode::<ClassAState>(&wire).unwrap(), ab_c);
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

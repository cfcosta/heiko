//! Generic client-surface contract for plugin-owned Luau state projections,
//! native slot descriptors, and client action dispatch (ADR 0089).
//!
//! Plugins register [`ClientSurface`] implementations on their [`crate::Manifest`].
//! The Rune shell (`heiko-ui-rune`) queries registered surfaces once per frame
//! through [`crate::Registry`] to populate `window.state.<key>` and mount any
//! generic [`NativeSlot`] primitives without naming any plugin crate or ID.

use std::{
    collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::Arc,
};

use heiko_agent::tool::RunId;
pub use heiko_ui_client::operation::OperationId;
use heiko_ui_data::theme::ToolKind;
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;

/// Leniently deserializes an optional field, discarding values of the wrong
/// JSON type as `None` instead of failing the whole payload.
pub fn lossy_opt<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

/// Deserializes any JSON value (including `null`) as `Some(Value)` so callers
/// can distinguish an absent field from an explicit `null`.
pub fn some_value<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

/// Builds a run-scoped local UI key separated by ASCII Unit Separator (`\x1f`).
pub fn run_scoped_key(run_id: &str, key: &str) -> String {
    format!("{run_id}\u{1f}{key}")
}

mod repositories;
pub mod submission;
pub use repositories::{AgentRepositories, AgentRepository};
pub use submission::ActionResult;

pub use crate::view_types::{ToolCard, ToolState};
use crate::{OwnerId, PluginValue, step::Step, vcs::RunChange};

/// Single shared label byte limit for client surface projections.
pub const MAX_LABEL_BYTES: usize = 256;
/// Single shared error/reason display byte limit for client surface projections.
pub const MAX_ERROR_BYTES: usize = 240;
/// Single shared line byte limit for client surface projections.
pub const MAX_LINE_BYTES: usize = 512;
/// Shared unified diff byte limit for native diff slots.
pub const MAX_DIFF_BYTES: usize = 512 * 1024;
/// Shared unified diff line limit for native diff slots.
pub const MAX_DIFF_LINES: usize = 10_000;

/// Toolkit-free review prompt payload rendered by [`NativeSlot::ReviewPrompt`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewPromptSlot {
    pub container_key: String,
    pub body_key: String,
    pub approve_key: String,
    pub decline_key: String,
    pub title: String,
    pub badge: String,
    pub file_label: String,
    pub body: String,
    pub approve_label: String,
    pub decline_label: String,
    pub approve_action: Value,
    pub decline_action: Value,
}

/// Native text entry. The edit buffer stays in the shell. Luau receives
/// only a mount, even when a client surface displays a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputKind {
    Line(String),
    Paragraph(String),
    Secret,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputSlot {
    pub field_key: String,
    pub dom_key: String,
    pub label: String,
    pub placeholder: String,
    pub kind: InputKind,
    pub on_change: Option<&'static str>,
    pub on_submit: Option<Value>,
}

impl InputSlot {
    pub fn mount(self) -> MountedNativeSlot {
        MountedNativeSlot::keyed(
            format!("native/{}", self.dom_key),
            NativeSlot::Input(self),
        )
    }
}

/// Toolkit-free native slot primitive rendered by the host shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeSlot {
    Input(InputSlot),
    /// A field whose edit permission can expire while a native callback is mounted.
    BoundInput {
        surface: &'static str,
        input: InputSlot,
    },
    Mark {
        call_id: String,
        tool: String,
        mark_text: String,
        kind: Option<ToolKind>,
    },
    Receipt {
        call_id: String,
        text: String,
        has_body: bool,
        expanded: bool,
    },
    Diff {
        dom_key: String,
        label: String,
        path: String,
        unified: String,
        horizontal_scroll: bool,
    },
    ImageBase64 {
        artifact_id: String,
        title: String,
        base64: Option<String>,
        error: Option<String>,
    },
    ReviewPrompt(Box<ReviewPromptSlot>),
}

/// One native slot produced alongside a surface's JSON view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountedNativeSlot {
    /// Key exposed to Luau in `children[slot_id]`.
    pub slot_id: String,
    /// Stable identity key used by the shell's slot mount table.
    pub mount_key: String,
    pub slot: NativeSlot,
}

impl MountedNativeSlot {
    pub fn new(
        slot_id: impl Into<String>,
        mount_key: impl Into<String>,
        slot: NativeSlot,
    ) -> Self {
        Self {
            slot_id: slot_id.into(),
            mount_key: mount_key.into(),
            slot,
        }
    }

    pub fn keyed(slot_id: impl Into<String>, slot: NativeSlot) -> Self {
        let id = slot_id.into();
        Self {
            mount_key: id.clone(),
            slot_id: id,
            slot,
        }
    }
}

/// Output of a single-pass [`ClientSurface::capture`] call.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientSurfaceOutput {
    pub view: Value,
    pub slots: Vec<MountedNativeSlot>,
}

impl ClientSurfaceOutput {
    pub fn view_only(view: Value) -> Self {
        Self {
            view,
            slots: Vec::new(),
        }
    }

    pub fn with_slots(view: Value, slots: Vec<MountedNativeSlot>) -> Self {
        Self { view, slots }
    }
}

/// Toolkit-free projection of the current shell route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfaceRoute {
    Home,
    Issues,
    Run(RunId),
    PullRequest(RunId),
    Plugin {
        plugin: String,
        page: String,
        params: BTreeMap<String, String>,
    },
    Other,
}

/// Only the two speakers' recent messages. Tool calls, reasoning and
/// background instructions belong in the full session.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "from", content = "text", rename_all = "snake_case")]
pub enum ChatLine {
    Person(String),
    Assistant(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct RecentChat {
    pub running: bool,
    pub messages: Vec<ChatLine>,
}

/// Toolkit-free snapshot of a run's tool cards and plugin state for surface projection.
#[derive(Clone, Debug)]
pub struct SurfaceRun {
    pub id: RunId,
    pub is_live: bool,
    /// Resolved by the host, or absent for a private directory.
    pub checkout: Option<String>,
    /// What it changed there, once the host said.
    pub change: Option<Arc<Result<Option<RunChange>, String>>>,
    pub tool_cards: Vec<ToolCard>,
    pub plugin_states: BTreeMap<String, PluginValue>,
}

/// One plugin state from a session belonging to the active owner.
#[derive(Clone, Debug)]
pub struct SurfaceRunSummary {
    pub id: RunId,
    pub is_live: bool,
    pub state: Option<PluginValue>,
}

impl SurfaceRun {
    /// Reads this run's typed plugin state for `plugin`, defaulting when absent.
    pub fn plugin_state<T>(&self, plugin: &str) -> T
    where
        T: Serialize
            + DeserializeOwned
            + Default
            + Clone
            + Send
            + Sync
            + 'static,
    {
        self.plugin_states
            .get(plugin)
            .map(|pv| pv.get::<T>().clone())
            .unwrap_or_default()
    }
}

/// Host connection and identity metadata for remote/phone-aware surfaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceConnection {
    pub client_scope_host: Option<String>,
    pub client_scope_pairing: Option<String>,
    pub paired_computer_name: Option<String>,
    pub replica_id: String,
    pub offline: bool,
}

/// Completion notification for an asynchronous host plugin action.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct PluginActionFinished {
    #[n(0)]
    pub plugin: String,
    #[n(1)]
    pub request: OperationId,
    #[n(2)]
    pub error: Option<String>,
}

/// Read-only host context provided to [`ClientSurface::capture`].
pub trait ClientSurfaceHost {
    fn route(&self) -> SurfaceRoute;
    /// The selected session, including its pull request view.
    fn selected_run(&self) -> Option<SurfaceRun>;
    /// Only the owner is needed to follow a live conversation across workspaces.
    fn open_run_owner(&self, _run: &RunId) -> Option<OwnerId> {
        None
    }
    fn can_go_back(&self) -> bool {
        false
    }
    fn is_card_expanded(&self, run_id: &RunId, call_id: &str) -> bool;
    fn local_ui_raw(&self, namespace: &str, key: &str) -> Option<Value>;
    fn merged_plugin_ui(&self, plugin: &str) -> BTreeMap<String, Value>;
    fn step_contribution(&self, call_id: &str) -> Option<Step>;
    fn active_owner(&self) -> OwnerId;
    /// Plugin data for the current owner, if this host carries any.
    fn active_owner_data(&self, _plugin: &str) -> Option<Value> {
        None
    }
    fn active_runs(&self, plugin: &str) -> Vec<SurfaceRunSummary>;
    /// A session must still belong to the selected owner.
    fn recent_chat(&self, _run: &RunId) -> Option<RecentChat> {
        None
    }
    fn connection(&self) -> SurfaceConnection;
    fn plugin_scope_denied(&self, plugin: &str) -> bool {
        let _ = plugin;
        false
    }
    fn active_run(&self) -> Option<SurfaceRun> {
        let SurfaceRoute::Run(_) = self.route() else {
            return None;
        };
        self.selected_run()
    }

    fn local_ui_bool(&self, namespace: &str, key: &str) -> bool {
        self.local_ui_raw(namespace, key)
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
    }

    fn local_ui_str(&self, namespace: &str, key: &str) -> Option<String> {
        self.local_ui_raw(namespace, key)
            .and_then(|value| value.as_str().map(str::to_owned))
    }

    fn local_ui_u64(&self, namespace: &str, key: &str) -> Option<u64> {
        self.local_ui_raw(namespace, key)
            .and_then(|value| value.as_u64())
    }

    fn catalog_plugin_data(&self, plugin: &str) -> Option<PluginValue> {
        let _ = plugin;
        None
    }
    fn catalog_plugin_settings(&self, _plugin: &str) -> Option<PluginValue> {
        None
    }
    /// An absent edit uses the supplied initial value. An empty edit is intentional.
    fn plugin_input_draft(&self, _key: &str) -> Option<&str> {
        None
    }

    fn plugin_input_text(&self, key: &str) -> String {
        self.plugin_input_draft(key).unwrap_or_default().to_owned()
    }
    fn manage_available(&self) -> bool {
        false
    }
    fn agent_repositories(
        &self,
        _agent: crate::agents::AgentId,
        _input: &str,
    ) -> AgentRepositories {
        AgentRepositories::default()
    }
    fn agent_folder_available(&self) -> bool {
        false
    }
}

/// A local save request. Only the platform picker supplies a destination.
/// The initiating surface owns the completion id and handles write errors.
#[derive(Debug, Clone)]
pub struct SaveDocument {
    pub plugin: &'static str,
    pub request: OperationId,
    pub file_name: String,
    pub contents: String,
}

/// Mutable action sink provided to [`ClientSurface::dispatch`] and
/// [`ClientSurface::on_plugin_action_finished`].
pub trait ClientActionHost: ClientSurfaceHost {
    fn toggle_card(&mut self, run_id: &RunId, call_id: &str);
    fn local_ui_set_raw(
        &mut self,
        namespace: &'static str,
        key: &str,
        value: Value,
    );
    fn toggle_local_ui_bool(
        &mut self,
        namespace: &'static str,
        key: &str,
    ) -> bool {
        let next = !self.local_ui_bool(namespace, key);
        self.local_ui_set_raw(namespace, key, Value::Bool(next));
        next
    }
    fn local_ui_remove(&mut self, namespace: &'static str, key: &str);
    fn set_plugin_ui(&mut self, plugin: &str, key: &str, value: Option<Value>);
    fn emit_plugin_act(&mut self, plugin: &str, payload: Value) {
        self.emit_plugin_act_with_request(plugin, payload, None)
    }
    fn emit_plugin_act_with_request(
        &mut self,
        plugin: &str,
        payload: Value,
        request_id: Option<OperationId>,
    );
    fn navigate_run(&mut self, run_id: RunId);
    /// Shows the call `call` of `run`, beside the thing on show when the
    /// run is its session.
    fn show_step(&mut self, _run: &RunId, _call: &str) {}
    /// Shows the thing of the tab when its session hides it.
    fn show_thing(&mut self) {}
    /// Shows the session of the tab when its thing hides it.
    fn show_session(&mut self) {}
    fn go_back(&mut self) {}
    /// Open a newly created workspace once its owner reaches the catalog.
    fn navigate_owner(&mut self, _owner: OwnerId) {}
    fn set_agent_repository(
        &mut self,
        _change: crate::agents::work::RepositoryChange,
    ) {
    }
    /// Only the local desktop can resolve a registered agent to a folder.
    fn open_agent_folder(&mut self, _agent: crate::agents::AgentId) -> bool {
        false
    }
    fn navigate_plugin(
        &mut self,
        plugin: &str,
        page: &str,
        params: BTreeMap<String, String>,
    ) {
        let _ = (plugin, page, params);
    }
    fn set_plugin_input(&mut self, key: String, text: String, secure: bool) {
        let _ = (key, text, secure);
    }
    fn remove_plugin_input(&mut self, key: &str) {
        let _ = key;
    }
    fn save_document(
        &mut self,
        document: SaveDocument,
    ) -> Result<(), &'static str> {
        let _ = document;
        Err("Saving a file is unavailable on this device.")
    }
}

/// Typed reads available to both renderers and action handlers.
pub trait ClientSurfaceExt: ClientSurfaceHost {
    /// Reads typed catalog-level plugin data for `plugin`, if present.
    fn plugin_data<T>(&self, plugin: &str) -> Option<T>
    where
        T: Serialize
            + DeserializeOwned
            + Default
            + Clone
            + Send
            + Sync
            + 'static,
    {
        self.catalog_plugin_data(plugin)
            .map(|pv| pv.get::<T>().clone())
    }

    /// Reads typed plugin settings for `plugin` (global or owner-scoped),
    /// defaulting when absent or null.
    fn plugin_defaults<T: DeserializeOwned + Default + Clone + 'static>(
        &self,
        plugin: &str,
    ) -> Option<T> {
        match self.catalog_plugin_settings(plugin) {
            Some(value) if !value.is_null() => value.try_decode().ok(),
            _ => Some(T::default()),
        }
    }

    /// Reads typed local UI state stored under `(namespace, key)`, defaulting
    /// when absent or malformed.
    fn local_ui<T: DeserializeOwned + Default>(
        &self,
        namespace: &str,
        key: &str,
    ) -> T {
        self.local_ui_raw(namespace, key)
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }
}

impl<T: ClientSurfaceHost + ?Sized> ClientSurfaceExt for T {}

impl dyn ClientActionHost + '_ {
    pub fn save_local_ui<T: Serialize>(
        &mut self,
        namespace: &'static str,
        key: &str,
        value: &T,
    ) {
        if let Ok(encoded) = serde_json::to_value(value) {
            self.local_ui_set_raw(namespace, key, encoded);
        }
    }
}

/// A plugin-owned client surface: projects `window.state.<key>` + generic
/// native slots and handles its own client dispatch actions (ADR 0089).
pub trait ClientSurface: Send + Sync {
    /// Top-level key under `window.state`.
    fn key(&self) -> &'static str;

    /// Whether this surface owns a dedicated plugin route (suppressing the
    /// generic plugin settings fallback).
    fn dedicated_plugin_route(&self) -> bool {
        false
    }

    /// Captures the surface's JSON view and native slots in a single pass.
    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput>;

    /// Recheck the live binding before handing an editor the mutable draft.
    fn permits_edit(&self, _host: &dyn ClientSurfaceHost, _key: &str) -> bool {
        false
    }

    /// Handles a client action `kind` with JSON `payload`. Returns `true` when
    /// handled.
    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        let _ = (kind, payload, host);
        false
    }

    /// A transient reply arrives before completion. Only the surface
    /// holding the matching local request should consume it.
    fn on_plugin_reply(
        &self,
        _plugin: &str,
        _request: OperationId,
        _reply: &Value,
        _host: &mut dyn ClientActionHost,
    ) -> bool {
        false
    }

    /// Invoked when an asynchronous host plugin action finishes.
    fn on_plugin_action_finished(
        &self,
        event: &ActionResult<'_>,
        host: &mut dyn ClientActionHost,
    ) {
        let _ = (event, host);
    }
}

// ---------------------------------------------------------------------------
// Shared flat helpers for plugin client surfaces
// ---------------------------------------------------------------------------

pub fn trim_non_empty(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

pub fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

pub fn non_empty_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    str_field(value, key).and_then(trim_non_empty)
}

pub fn u64_field(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

pub fn i64_field(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_i64)
}

pub fn bool_field(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool) == Some(true)
}

pub fn array_field<'a>(value: &'a Value, key: &str) -> Option<&'a [Value]> {
    value.get(key).and_then(Value::as_array).map(Vec::as_slice)
}

pub fn array_slice<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    array_field(value, key).unwrap_or(&[])
}

pub fn short_change_id(id: &str) -> String {
    id.chars().take(8).collect()
}

pub fn hash_digest(value: impl Hash) -> String {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub fn bounded_unified_within(
    text: &str,
    max_bytes: usize,
    max_lines: usize,
) -> bool {
    text.len() <= max_bytes
        && text.lines().take(max_lines.saturating_add(1)).count() <= max_lines
}

pub fn bounded_unified(text: &str) -> bool {
    bounded_unified_within(text, MAX_DIFF_BYTES, MAX_DIFF_LINES)
}

pub fn canonical_digest(value: impl serde::Serialize) -> String {
    heiko_crdt::canonical::hex_encode(
        &heiko_crdt::canonical::hash_serde(&value)
            .expect("client snapshot digest"),
    )
}

pub fn strip_null_fields(value: Value) -> Value {
    match value {
        Value::Object(obj) => Value::Object(
            obj.into_iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k, strip_null_fields(v)))
                .collect(),
        ),
        Value::Array(items) => {
            Value::Array(items.into_iter().map(strip_null_fields).collect())
        }
        other => other,
    }
}

pub fn plugin_input_key(plugin: &str, key: &str, secret: bool) -> String {
    if secret {
        format!("{plugin}:secret:{key}")
    } else {
        format!("{plugin}:{key}")
    }
}

pub fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
        })
}
pub fn display_capped(raw: &str, max_bytes: usize) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    let mut truncated = false;
    for ch in raw.chars() {
        let mapped = if ch.is_control() {
            if matches!(ch, '\n' | '\r' | '\t') {
                ' '
            } else {
                continue;
            }
        } else {
            ch
        };
        if mapped.is_whitespace() {
            if out.is_empty() || prev_space {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        if out.len() + mapped.len_utf8() > max_bytes {
            truncated = true;
            break;
        }
        out.push(mapped);
    }
    while out.ends_with(' ') {
        out.pop();
    }
    if truncated {
        while out.len() + '…'.len_utf8() > max_bytes {
            out.pop();
        }
        out.push('…');
    }
    out
}

pub fn display_multiline_capped(raw: &str, max_bytes: usize) -> String {
    let mut out = String::new();
    let mut truncated = false;
    for ch in raw.chars() {
        if ch.is_control() && !matches!(ch, '\n' | '\t') {
            continue;
        }
        if out.len() + ch.len_utf8() > max_bytes {
            truncated = true;
            break;
        }
        out.push(ch);
    }
    if truncated {
        while out.len() + '…'.len_utf8() > max_bytes {
            out.pop();
        }
        out.push('…');
    }
    out
}

pub fn first_line(raw: &str, max_bytes: usize) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let capped = display_capped(line, max_bytes);
    (!capped.is_empty()).then_some(capped)
}

pub fn first_line_or(raw: &str, max_bytes: usize) -> String {
    first_line(raw, max_bytes).unwrap_or_default()
}

pub fn first_line_or_fallback(
    raw: &str,
    max_bytes: usize,
    fallback: &str,
) -> String {
    first_line(raw, max_bytes).unwrap_or_else(|| fallback.to_owned())
}

pub fn paginate<T: Clone>(
    items: &[T],
    page_size: usize,
    requested_page: usize,
) -> (Vec<T>, usize, bool) {
    let total = items.len();
    let max_page = total.saturating_sub(1) / page_size;
    let page = requested_page.min(max_page);
    let start = page.saturating_mul(page_size);
    let end = start.saturating_add(page_size).min(total);
    let slice = if start < total {
        items[start..end].to_vec()
    } else {
        Vec::new()
    };
    (slice, page, end < total)
}

/// Collects the newest `limit` unique matching tool cards from `run` in
/// chronological order so long runs never drop recent cards.
pub fn unique_tool_cards(
    run: &SurfaceRun,
    limit: usize,
    predicate: impl Fn(&ToolCard) -> bool,
) -> Vec<&ToolCard> {
    let mut cards = Vec::new();
    let mut seen = BTreeSet::new();
    for card in run.tool_cards.iter().rev() {
        if cards.len() >= limit {
            break;
        }
        if !predicate(card) || !seen.insert(card.call_id.as_str()) {
            continue;
        }
        cards.push(card);
    }
    cards.reverse();
    cards
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::CallData;

    fn card(call_id: String, tool: &str) -> ToolCard {
        ToolCard {
            call_id,
            tool: tool.to_owned(),
            summary: String::new(),
            state: ToolState::Done { summary: None },
            dropped: None,
            cut: None,
            data: Arc::new(CallData::default()),
            size: 0,
            anchors: Vec::new(),
        }
    }

    #[hegel::test(test_cases = 64)]
    fn unique_tool_cards_never_drops_newest_matching_calls(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let limit =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(128));
        let entries = tc.draw(
            gs::vecs(gs::tuples!(
                gs::integers::<u16>().max_value(220),
                gs::booleans()
            ))
            .max_size(200),
        );

        let run = SurfaceRun {
            id: RunId("run-prop".into()),
            is_live: true,
            checkout: None,
            change: None,
            tool_cards: entries
                .iter()
                .map(|(id_num, matches)| {
                    let tool = if *matches { "exec_command" } else { "other" };
                    card(format!("call-{id_num}"), tool)
                })
                .collect(),
            plugin_states: BTreeMap::new(),
        };

        let projected =
            unique_tool_cards(&run, limit, |c| c.tool == "exec_command");

        let mut expected_rev = Vec::new();
        let mut seen = BTreeSet::new();
        for (id_num, matches) in entries.iter().rev() {
            if expected_rev.len() >= limit {
                break;
            }
            if *matches {
                let id = format!("call-{id_num}");
                if seen.insert(id.clone()) {
                    expected_rev.push(id);
                }
            }
        }
        expected_rev.reverse();

        let actual: Vec<&str> =
            projected.iter().map(|c| c.call_id.as_str()).collect();
        let expected: Vec<&str> =
            expected_rev.iter().map(String::as_str).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn shared_helpers_preserve_bounds_and_formatting() {
        assert_eq!(short_change_id("abcdefghijkl"), "abcdefgh");
        assert_eq!(short_change_id("abc"), "abc");
        assert_eq!(
            first_line_or_fallback("  \nhello\nworld", 16, "(none)"),
            "hello"
        );
        assert_eq!(first_line_or_fallback("  \n  ", 16, "(none)"), "(none)");
        assert_eq!(hash_digest("same"), hash_digest("same"));
        assert_eq!(hash_digest("same").len(), 16);
        assert!(bounded_unified_within("a\nb", 3, 2));
        assert!(!bounded_unified_within("a\nb\nc", 10, 2));
        assert!(!bounded_unified_within("abcd", 3, 10));
        assert!(bounded_unified("diff --git a/x b/x\n+ok"));

        let obj = serde_json::json!({
            "neg": -5,
            "items": [1, 2],
        });
        assert_eq!(i64_field(&obj, "neg"), Some(-5));
        assert_eq!(i64_field(&obj, "missing"), None);
        assert_eq!(array_field(&obj, "items").map(<[Value]>::len), Some(2));
        assert_eq!(array_field(&obj, "neg"), None);
    }
}

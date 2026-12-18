//! Shared state, UI, input, catalog, scoped-plugin, and workspace helpers for
//! `luau_root/*.rs` host adapters.

use std::collections::BTreeMap;

use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};
use heiko_ui_plugin::{
    tree::Node,
    wire_dto::agents::{StatusData, TriggerKindData},
};
use heiko_ui_state::{
    models::{ModelChoice, Speed},
    plugins::Origin,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{El, TextEdit, col, edit_access, row, text_input};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{display_capped as display, scoped_plugin};
use crate::{RuneShellState, plugins::plugin_tree_scoped};

// ---------------------------------------------------------------------------
// `local_plugin_ui` typed helpers
// ---------------------------------------------------------------------------

pub(super) fn local_ui_get_raw<'a>(
    state: &'a RuneShellState,
    namespace: &'static str,
    key: &str,
) -> Option<&'a Value> {
    state.local_plugin_ui.get(namespace)?.get(key)
}

pub(super) fn local_ui_get<T: DeserializeOwned>(
    state: &RuneShellState,
    namespace: &'static str,
    key: &str,
) -> Option<T> {
    let value = local_ui_get_raw(state, namespace, key)?;
    serde_json::from_value(value.clone()).ok()
}

pub(super) fn local_ui_get_or_default<T: DeserializeOwned + Default>(
    state: &RuneShellState,
    namespace: &'static str,
    key: &str,
) -> T {
    local_ui_get(state, namespace, key).unwrap_or_default()
}

pub(super) fn local_ui_set_raw(
    state: &mut RuneShellState,
    namespace: &'static str,
    key: impl Into<String>,
    value: Value,
) {
    state
        .local_plugin_ui
        .entry(namespace)
        .or_default()
        .insert(key.into(), value);
}

pub(super) fn local_ui_set<T: Serialize>(
    state: &mut RuneShellState,
    namespace: &'static str,
    key: impl Into<String>,
    value: &T,
) {
    if let Ok(encoded) = serde_json::to_value(value) {
        local_ui_set_raw(state, namespace, key, encoded);
    }
}

pub(super) fn local_ui_remove(
    state: &mut RuneShellState,
    namespace: &'static str,
    key: &str,
) {
    if let Some(map) = state.local_plugin_ui.get_mut(namespace) {
        map.remove(key);
    }
}

// ---------------------------------------------------------------------------
// `plugin_inputs` helpers + input box renderer
// ---------------------------------------------------------------------------

pub(super) fn plugin_input_text(state: &RuneShellState, key: &str) -> String {
    state
        .plugin_inputs
        .get(key)
        .map(|edit| edit.text.clone())
        .unwrap_or_default()
}

pub(super) fn plugin_input_set(
    state: &mut RuneShellState,
    key: impl Into<String>,
    value: impl Into<String>,
    secure: bool,
) {
    let edit = if secure {
        TextEdit::new(value).secure()
    } else {
        TextEdit::new(value)
    };
    state.plugin_inputs.insert(key.into(), edit);
}

/// Wraps a `text_input` inside a compact bordered column (`theme.card` +
/// `theme.border`, `radius::CONTROL`, `px(sp(3.0))`, `py(sp(1.5))`).
pub(super) fn draw_bordered_input_col(theme: &Theme, child: El) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .py(sp(1.5))
        .fill(theme.card)
        .border(size::LINE, theme.border)
        .radius(radius::CONTROL)
        .child(child)
}

/// Builds a card-bordered `text_input` (`Type::BODY`, `padding(sp(2.0))`,
/// `radius::CARD`, `theme.border`) shared by native draft/answer editors.
pub(super) fn draw_card_text_input(
    edit: &TextEdit,
    dom_key: String,
    label: String,
    placeholder: &str,
    single_line: bool,
    theme: &Theme,
) -> El {
    let mut input = text_input(edit, text_style(Type::BODY))
        .key(dom_key)
        .label(label)
        .color(theme.text)
        .placeholder(placeholder, theme.dim)
        .w_full()
        .min_w(0.0)
        .padding(sp(2.0))
        .radius(radius::CARD)
        .border(size::LINE, theme.border);
    if single_line {
        input = input.single_line();
    }
    input
}

/// Wraps a `text_input` inside the standard flat bordered control box.
/// When `min_height` is `None`, uses single-line `size::BUTTON_MEDIUM` height
/// with centered vertical alignment; otherwise uses `min_h(h)` and vertical
/// padding `sp(3.0)`.
pub(super) fn draw_input_box(
    theme: &Theme,
    min_height: Option<f32>,
    child: El,
) -> El {
    let base = row()
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .fill(theme.card)
        .border(size::LINE, theme.border_strong)
        .radius(radius::CONTROL);
    match min_height {
        Some(h) => base.min_h(h).py(sp(3.0)).child(child),
        None => base.h(size::BUTTON_MEDIUM).center_y().child(child),
    }
}

/// Specification for [`draw_plugin_input_box`].
pub(super) struct PluginInputBoxSpec<'a> {
    pub(super) field_key: String,
    pub(super) dom_key: String,
    pub(super) label: &'a str,
    pub(super) placeholder: &'a str,
    pub(super) secure: bool,
    pub(super) single_line: bool,
    pub(super) min_height: Option<f32>,
}

/// Renders a bordered native `text_input` backed by `state.plugin_inputs` with
/// an optional `on_input_change` hook.
pub(super) fn draw_plugin_input_box(
    state: &RuneShellState,
    theme: &Theme,
    spec: PluginInputBoxSpec<'_>,
    on_change: Option<impl Fn(&mut RuneShellState) + 'static>,
) -> El {
    let fallback = if spec.secure {
        TextEdit::new("").secure()
    } else {
        TextEdit::new("")
    };
    let edit_ref = state
        .plugin_inputs
        .get(&spec.field_key)
        .unwrap_or(&fallback);
    let edit_key = spec.field_key;
    let secure = spec.secure;
    let font = if spec.single_line {
        text_style(Type::CONTROL)
    } else {
        text_style(Type::BODY)
    };

    let mut input = text_input(edit_ref, font)
        .key(spec.dom_key)
        .label(spec.label)
        .grow(1.0)
        .min_w(0.0)
        .color(theme.text)
        .placeholder(spec.placeholder, theme.dim)
        .on_edit(edit_access(move |s: &mut RuneShellState| {
            s.plugin_inputs.entry(edit_key.clone()).or_insert_with(|| {
                if secure {
                    TextEdit::new("").secure()
                } else {
                    TextEdit::new("")
                }
            })
        }));

    if spec.single_line {
        input = input.single_line();
    }
    if let Some(on_change) = on_change {
        input = input.on_input_change(move |s: &mut RuneShellState, _tx| {
            on_change(s);
        });
    }

    draw_input_box(theme, spec.min_height, input)
}

// ---------------------------------------------------------------------------
// Catalog plugin data, settings, and action dispatch helpers
// ---------------------------------------------------------------------------

pub(super) fn catalog_plugin_data_raw<'a>(
    workspace: &'a HeadlessWorkspace,
    plugin: &str,
) -> Option<&'a Value> {
    workspace
        .synced
        .catalog
        .plugin_data
        .get(plugin)
        .map(|value| value.json())
}

pub(super) fn catalog_plugin_data<T: DeserializeOwned>(
    workspace: &HeadlessWorkspace,
    plugin: &str,
) -> Option<T> {
    let raw = catalog_plugin_data_raw(workspace, plugin)?;
    serde_json::from_value(raw.clone()).ok()
}

/// Decodes `catalog.settings_in(plugin, scope)` into `T`, returning
/// `(parsed, raw_json, fallback_error)`. Missing or `Value::Null` settings
/// yield `(T::default(), raw, None)`; malformed JSON yields
/// `(T::default(), raw, Some(fallback_error.to_owned()))`.
pub(super) fn catalog_settings_in<T: DeserializeOwned + Default>(
    workspace: &HeadlessWorkspace,
    plugin: &str,
    scope: Option<&str>,
    fallback_error: &str,
) -> (T, Option<Value>, Option<String>) {
    let raw = workspace
        .synced
        .catalog
        .settings_in(plugin, scope)
        .map(|value| value.json().clone());
    match &raw {
        None | Some(Value::Null) => (T::default(), raw, None),
        Some(value) => match serde_json::from_value::<T>(value.clone()) {
            Ok(parsed) => (parsed, raw, None),
            Err(_) => (T::default(), raw, Some(fallback_error.to_owned())),
        },
    }
}

/// Decodes `catalog.settings_in(plugin, scope)` into `T`, falling back to
/// `T::default()` silently on missing, null, or malformed JSON.
pub(super) fn catalog_settings_or_default<T: DeserializeOwned + Default>(
    workspace: &HeadlessWorkspace,
    plugin: &str,
    scope: Option<&str>,
) -> T {
    match workspace
        .synced
        .catalog
        .settings_in(plugin, scope)
        .map(|value| value.json())
    {
        None | Some(Value::Null) => T::default(),
        Some(value) => {
            serde_json::from_value(value.clone()).unwrap_or_default()
        }
    }
}

pub(super) fn emit_plugin_act_with_request(
    state: &mut RuneShellState,
    plugin: impl Into<String>,
    action: Value,
    request: Option<String>,
) {
    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: plugin.into(),
            action,
            asker: None,
            setup_scope: None,
            request,
        });
}

pub(super) fn emit_plugin_act(
    state: &mut RuneShellState,
    plugin: impl Into<String>,
    action: Value,
) {
    emit_plugin_act_with_request(state, plugin, action, None);
}

/// Returns `true` when `plugin` is disabled locally or the remote page
/// connection's client scope no longer matches the workspace peer.
pub(super) fn plugin_scope_denied(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    plugin: &str,
) -> bool {
    let disabled =
        crate::plugins::is_plugin_disabled(&workspace.synced.catalog, plugin);
    let scope_revoked = state.remote_connection().is_some()
        && (state.client_scope.is_none()
            || state.client_scope.as_ref() != workspace.client_peer());
    disabled || scope_revoked
}

/// Merges synced workspace UI state for `plugin` with window-local overrides.
pub(super) fn merged_plugin_ui(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    plugin: &str,
) -> BTreeMap<String, Value> {
    let mut ui = workspace.synced.ui_state.of(plugin).clone();
    if let Some(local) = state.local_plugin_ui.get(plugin) {
        ui.extend(local.clone());
    }
    ui
}

/// Returns `true` when running on a local desktop host without an active
/// remote connection or client scope.
pub(super) fn is_desktop_local(
    state: &RuneShellState,
    check_phone_preview: bool,
) -> bool {
    (!check_phone_preview || !state.phone_preview)
        && !cfg!(any(target_os = "android", target_os = "ios"))
        && state.remote_connection().is_none()
        && state.client_scope.is_none()
}

// ---------------------------------------------------------------------------
// `scoped_plugin` mount & draw helpers
// ---------------------------------------------------------------------------

pub(super) struct ScopedSlotSpec<'a> {
    pub(super) scope: &'a scoped_plugin::Scope,
    pub(super) provider: &'static str,
    pub(super) fetch_prefix: &'static str,
}

pub(super) fn reconcile_scoped_mount(
    mounted: &mut Option<scoped_plugin::Mounted>,
    slot_active: bool,
    spec: Option<ScopedSlotSpec<'_>>,
    state: &RuneShellState,
    installation: u64,
) {
    match spec.filter(|_| slot_active) {
        Some(spec)
            if mounted
                .as_ref()
                .is_none_or(|m| !m.matches(spec.scope, spec.provider)) =>
        {
            *mounted = scoped_plugin::Mounted::new(
                state,
                spec.scope.clone(),
                spec.provider,
                installation,
                spec.fetch_prefix,
            );
        }
        None => *mounted = None,
        Some(_) => {}
    }
}

pub(super) fn reconcile_keyed_scoped_mount(
    mounted: &mut Option<(String, scoped_plugin::Mounted)>,
    slot_active: bool,
    spec: Option<(&str, ScopedSlotSpec<'_>)>,
    state: &RuneShellState,
    installation: u64,
) {
    match spec.filter(|_| slot_active) {
        Some((id, spec))
            if mounted.as_ref().is_none_or(|(mid, m)| {
                mid != id || !m.matches(spec.scope, spec.provider)
            }) =>
        {
            *mounted = scoped_plugin::Mounted::new(
                state,
                spec.scope.clone(),
                spec.provider,
                installation,
                spec.fetch_prefix,
            )
            .map(|m| (id.to_owned(), m));
        }
        None => *mounted = None,
        Some(_) => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_scoped_plugin_node(
    state: &RuneShellState,
    origin: Origin,
    owner: &'static str,
    id: &str,
    node: &Node,
    width: f32,
    mounted: &scoped_plugin::Mounted,
) -> El {
    plugin_tree_scoped(
        state,
        owner,
        id,
        node,
        origin,
        width,
        mounted.tree_scope(),
    )
}

// ---------------------------------------------------------------------------
// Workspace surface helpers (`workspace_*.rs`)
// ---------------------------------------------------------------------------

pub(super) fn speed_wire_name(speed: Speed) -> &'static str {
    match speed {
        Speed::Standard => "standard",
        Speed::Fast => "fast",
        Speed::Ultrafast => "ultrafast",
    }
}

/// Projects a [`ModelChoice`] into `(model, effort, speed)` strings for
/// `workspace_move::ModelRef` / `workspace_extract::ModelRef`.
pub(super) fn map_model_ref<T>(
    choice: &ModelChoice,
    build: impl FnOnce(String, String, String) -> T,
) -> T {
    build(
        display(&choice.model, 128),
        choice.effort.label().to_owned(),
        speed_wire_name(choice.speed).to_owned(),
    )
}

/// Projects a [`ModelChoice`] into `(provider, model)` strings for
/// `workspace_conflicts::ModelRef`.
pub(super) fn map_provider_model_ref<T>(
    choice: &ModelChoice,
    build: impl FnOnce(String, String) -> T,
) -> T {
    let provider = choice
        .model
        .split_once('/')
        .map(|(p, _)| p.to_owned())
        .unwrap_or_default();
    build(provider, choice.model.clone())
}

pub(super) fn read_overview(
    workspace: &HeadlessWorkspace,
) -> Option<heiko_ui_plugin::wire_dto::agents::OverviewData> {
    let raw = workspace
        .synced
        .catalog
        .plugin_data
        .get(heiko_ui_plugin::wire_dto::agents::PLUGIN)?;
    serde_json::from_value(raw.json().clone()).ok()
}

pub(super) fn project_agent_name(
    workspace: &HeadlessWorkspace,
    project_id: &str,
) -> Option<String> {
    workspace
        .synced
        .catalog
        .projects
        .iter()
        .find(|project| project.id.as_str() == project_id)
        .and_then(|project| {
            project
                .plugins
                .get(heiko_ui_plugin::wire_dto::agents::PLUGIN)
        })
        .and_then(|value| value.json().get("agent"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

pub(super) fn find_agent_project(
    workspace: &HeadlessWorkspace,
    agent_name: &str,
) -> Option<String> {
    workspace
        .synced
        .catalog
        .projects
        .iter()
        .find(|project| {
            !project.hidden
                && project
                    .plugins
                    .get(heiko_ui_plugin::wire_dto::agents::PLUGIN)
                    .and_then(|value| value.json().get("agent"))
                    .and_then(Value::as_str)
                    == Some(agent_name)
        })
        .map(|project| project.id.as_str().to_owned())
}

pub(super) fn agent_status_label(status: &StatusData) -> &'static str {
    match status {
        StatusData::Working => "working",
        StatusData::Waiting => "waiting",
        StatusData::Paused => "paused",
        StatusData::AtCap => "at its cap",
        StatusData::Broken { .. } => "broken",
    }
}

pub(super) fn agent_used_share(used_today: u64, cap_today: u64) -> f32 {
    if cap_today == 0 {
        return 1.0;
    }
    (used_today as f64 / cap_today as f64).min(1.0) as f32
}

pub(super) fn agent_trigger_kind_label(kind: &TriggerKindData) -> &'static str {
    match kind {
        TriggerKindData::Schedule { .. } => "schedule",
        TriggerKindData::Command { .. } => "command",
        TriggerKindData::Poll { .. } => "poll",
        TriggerKindData::Stream { .. } => "stream",
        TriggerKindData::Mcp { .. } => "mcp",
        TriggerKindData::Message => "message",
    }
}

pub(super) fn agent_trigger_label(kind: &TriggerKindData) -> String {
    match kind {
        TriggerKindData::Schedule { every, at, days } => {
            let when = match (every, at) {
                (Some(every), _) => format!("every {every}"),
                (None, Some(at)) => at.clone(),
                (None, None) => "on a schedule".to_owned(),
            };
            if days.is_empty() {
                when
            } else {
                format!("{when} {}", days.join(" "))
            }
        }
        TriggerKindData::Command { command, hint } => match hint {
            Some(hint) if !hint.is_empty() => format!("/{command} {hint}"),
            _ => format!("/{command}"),
        },
        TriggerKindData::Poll { source, every } => {
            format!("{source} every {every}")
        }
        TriggerKindData::Stream { url } => url.clone(),
        TriggerKindData::Mcp { server, uri } => format!("{server} {uri}"),
        TriggerKindData::Message => "messages from agents".to_owned(),
    }
}

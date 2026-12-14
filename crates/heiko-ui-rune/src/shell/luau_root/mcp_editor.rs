//! Host adapter for the scoped MCP server editor and correlated Save
//! interaction (#310).
//!
//! Raw server configuration JSON and credentials live exclusively in trusted
//! native `TextEdit` controls (`native/mcp-editor-name`,
//! `native/mcp-editor-entry`) under secret-prefixed `RuneShellState` keys and
//! are never projected into [`View`] JSON or shared CRDT state.

use std::collections::BTreeSet;

use heiko_ui_client::{
    contract::valid_server_name,
    mcp_editor::{
        Action,
        Binding,
        CorrelationKey,
        ENTRY_SLOT,
        MAX_EDITABLE_SERVERS,
        Mode,
        NAME_SLOT as CLIENT_NAME_SLOT,
        SavePhase,
        Scope,
        ValidationState,
        View,
        redact_validation_error,
    },
};
use heiko_ui_kit_rune::theme::Theme;
use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::El;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    canonical_digest as digest,
    plugin_helpers::{
        PluginInputBoxSpec,
        draw_plugin_input_box,
        local_ui_get_or_default,
        local_ui_set,
        plugin_input_set,
        plugin_input_text,
    },
};
use crate::{RuneShellState, plugins::plugin_input_key};

pub(super) const NAME_SLOT: &str = CLIENT_NAME_SLOT;
pub(super) const ENTRY_SLOT_NAME: &str = ENTRY_SLOT;

const PLUGIN: &str = "heiko-mcp";
const PAGE: &str = "servers";
const STATE_PREFIX: &str = "client-mcp-editor.";
const NAME_INPUT_PREFIX: &str = "client-mcp-name.";
const ENTRY_INPUT_PREFIX: &str = "client-mcp-entry.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PendingSave {
    correlation: CorrelationKey,
    abandoned: bool,
    acked: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ScopedEditorState {
    mode: Option<Mode>,
    draft_version: u64,
    initial_digest: String,
    phase: SavePhase,
    request_token: Option<String>,
    validation: ValidationState,
    validation_error: Option<String>,
    pending_save: Option<PendingSave>,
}

impl ScopedEditorState {
    fn reset_draft(&mut self, mode: Option<Mode>, initial_digest: String) {
        self.mode = mode;
        self.draft_version = self.draft_version.saturating_add(1);
        self.initial_digest = initial_digest;
        self.validation = ValidationState::Unchecked;
        self.validation_error = None;
        self.request_token = None;
        if !matches!(self.phase, SavePhase::Saving { .. }) {
            self.phase = SavePhase::Idle;
        }
    }

    fn set_invalid(&mut self, message: String) {
        self.validation = ValidationState::Invalid {
            message: message.clone(),
        };
        self.validation_error = Some(message);
        self.phase = SavePhase::Idle;
        self.request_token = None;
    }
}

#[derive(PartialEq)]
pub(super) struct McpEditor {
    pub(super) view: View,
    scope: Scope,
}

fn state_key(scope: &Scope) -> String {
    format!("{STATE_PREFIX}{}", scope.key_suffix())
}

fn name_input_field_key(scope: &Scope) -> String {
    plugin_input_key(
        PLUGIN,
        &format!("{NAME_INPUT_PREFIX}{}", scope.key_suffix()),
        true,
    )
}

fn entry_input_field_key(scope: &Scope) -> String {
    plugin_input_key(
        PLUGIN,
        &format!("{ENTRY_INPUT_PREFIX}{}", scope.key_suffix()),
        true,
    )
}

fn load_scoped(state: &RuneShellState, scope: &Scope) -> ScopedEditorState {
    local_ui_get_or_default(state, PLUGIN, &state_key(scope))
}

fn store_scoped(
    state: &mut RuneShellState,
    scope: &Scope,
    scoped: &ScopedEditorState,
) {
    local_ui_set(state, PLUGIN, state_key(scope), scoped);
}

fn draft_digest(name: &str, entry: &str) -> String {
    digest((name, entry))
}

fn set_draft_inputs(
    state: &mut RuneShellState,
    scope: &Scope,
    name: String,
    entry: String,
) {
    plugin_input_set(state, name_input_field_key(scope), name, false);
    plugin_input_set(state, entry_input_field_key(scope), entry, true);
}

fn clear_draft_inputs(state: &mut RuneShellState, scope: &Scope) {
    state.plugin_inputs.remove(&name_input_field_key(scope));
    state.plugin_inputs.remove(&entry_input_field_key(scope));
}

fn bump_draft_version(state: &mut RuneShellState, scope: &Scope) {
    let mut scoped = load_scoped(state, scope);
    if scoped.mode.is_none() {
        return;
    }
    scoped.draft_version = scoped.draft_version.saturating_add(1);
    scoped.validation = ValidationState::Unchecked;
    scoped.validation_error = None;
    if matches!(scoped.phase, SavePhase::Confirming | SavePhase::Saved) {
        scoped.phase = SavePhase::Idle;
        scoped.request_token = None;
    }
    store_scoped(state, scope, &scoped);
}

fn management_available(state: &RuneShellState) -> bool {
    !state.phone_preview
        && !cfg!(any(target_os = "android", target_os = "ios"))
        && state.remote_page_connection().is_none()
}

fn route_scope(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Scope> {
    let Route::Plugin {
        plugin,
        page,
        params,
    } = workspace.route()
    else {
        return None;
    };
    if plugin != PLUGIN
        || page != PAGE
        || (management_available(state)
            && params.get("manage").is_some_and(|value| value == "true"))
    {
        return None;
    }
    let scope = params
        .get("project")
        .filter(|project| !project.is_empty())
        .map_or(Scope::Global, |project| Scope::Project {
            project: project.clone(),
        });
    Some(scope)
}

fn scope_plugin_data<'a>(
    state: &RuneShellState,
    workspace: &'a HeadlessWorkspace,
    scope: &Scope,
) -> Option<&'a Value> {
    let connection = state.remote_page_connection();
    if state
        .plugins
        .iter()
        .any(|plugin| plugin.name == PLUGIN && !plugin.enabled)
        || (connection.is_some()
            && (state.client_scope.is_none()
                || state.client_scope.as_ref() != workspace.client_peer()))
    {
        return None;
    }
    let catalog = &workspace.synced.catalog;
    match scope {
        Scope::Global => catalog.plugin_data.get(PLUGIN).map(|v| v.json()),
        Scope::Project { project } => {
            let active = workspace.active_project_id();
            let row = catalog
                .listed_projects()
                .find(|row| row.id.as_str() == project)?;
            if !active
                .as_ref()
                .is_some_and(|active| active.as_str() == project)
            {
                return None;
            }
            row.plugins.get(PLUGIN).map(|v| v.json())
        }
    }
}

fn editable_servers_from(data: Option<&Value>) -> Vec<String> {
    let Some(servers) = data.and_then(|v| v["servers"].as_array()) else {
        return Vec::new();
    };
    let mut names: Vec<String> = servers
        .iter()
        .filter(|row| row["defined"].as_str() == Some("settings"))
        .filter_map(|row| row["name"].as_str())
        .filter(|name| valid_server_name(name))
        .map(str::to_owned)
        .collect();
    names.sort_unstable();
    names.dedup();
    names.truncate(MAX_EDITABLE_SERVERS);
    names
}

fn user_names_from(data: Option<&Value>) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let Some(data) = data else {
        return names;
    };
    if let Some(list) = data["user_names"].as_array() {
        for item in list {
            if let Some(name) = item.as_str() {
                names.insert(name.to_owned());
            }
        }
    }
    if let Some(servers) = data["servers"].as_array() {
        for row in servers {
            if row["defined"].as_str() == Some("user")
                && let Some(name) = row["name"].as_str()
            {
                names.insert(name.to_owned());
            }
        }
    }
    names
}

fn settings_entry_json(data: Option<&Value>, name: &str) -> Option<String> {
    let servers = data.and_then(|v| v["servers"].as_array())?;
    let row = servers.iter().find(|row| {
        row["defined"].as_str() == Some("settings")
            && row["name"].as_str() == Some(name)
    })?;
    let entry = row.get("entry").filter(|v| !v.is_null())?;
    serde_json::to_string_pretty(entry).ok()
}

fn validate_entry(
    mode: &Mode,
    raw_name: &str,
    raw_entry: &str,
    user_names: &BTreeSet<String>,
) -> Result<(String, Value), String> {
    let name = match mode {
        Mode::Add => raw_name.trim().to_owned(),
        Mode::Edit { name } => name.trim().to_owned(),
    };
    if !valid_server_name(&name) {
        return Err(redact_validation_error(
            "Server name must use letters, digits, '-' or '_'.",
        ));
    }
    if matches!(mode, Mode::Add) && user_names.contains(&name) {
        return Err(redact_validation_error(&format!(
            "Your file mcp.json already has a server named `{name}`: edit it there, or pick another name."
        )));
    }
    let parsed: Value = serde_json::from_str(raw_entry).map_err(|err| {
        redact_validation_error(&format!(
            "The entry is not valid JSON (line {}, column {}).",
            err.line(),
            err.column()
        ))
    })?;
    let Some(obj) = parsed.as_object() else {
        return Err(redact_validation_error(
            "The server entry must be a JSON object.",
        ));
    };
    let has_command = obj
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_url = obj
        .get("url")
        .and_then(Value::as_str)
        .is_some_and(|s| s.starts_with("http://") || s.starts_with("https://"));
    if !has_command && !has_url {
        return Err(redact_validation_error(
            "The server entry must include a non-empty \"command\" or an http(s) \"url\".",
        ));
    }
    for map_key in ["headers", "env"] {
        if let Some(section) = obj.get(map_key) {
            let Some(map) = section.as_object() else {
                return Err(redact_validation_error(
                    "Headers and environment entries must be JSON objects of strings.",
                ));
            };
            if map.values().any(|v| !v.is_string()) {
                return Err(redact_validation_error(
                    "Headers and environment entries must be JSON objects of strings.",
                ));
            }
        }
    }
    Ok((name, parsed))
}

/// Renders the trusted native server-name `text_input` mounted in
/// [`NAME_SLOT`]. Its text stays strictly in window-local `plugin_inputs`.
pub(super) fn draw_name_input(
    state: &RuneShellState,
    scope: &Scope,
    theme: &Theme,
) -> El {
    let scope_for_change = scope.clone();
    draw_plugin_input_box(
        state,
        theme,
        PluginInputBoxSpec {
            field_key: name_input_field_key(scope),
            dom_key: format!("mcp-editor-name-input-{}", scope.key_suffix()),
            label: "Server name",
            placeholder: "Server name",
            secure: false,
            single_line: true,
            min_height: None,
        },
        Some(move |s: &mut RuneShellState| {
            bump_draft_version(s, &scope_for_change);
        }),
    )
}

/// Renders the trusted native server-config `text_input` mounted in
/// [`ENTRY_SLOT_NAME`]. Raw JSON and credentials never leave native state.
pub(super) fn draw_entry_input(
    state: &RuneShellState,
    scope: &Scope,
    theme: &Theme,
) -> El {
    let scope_for_change = scope.clone();
    draw_plugin_input_box(
        state,
        theme,
        PluginInputBoxSpec {
            field_key: entry_input_field_key(scope),
            dom_key: format!("mcp-editor-entry-input-{}", scope.key_suffix()),
            label: "Server configuration",
            placeholder: "{\"url\": \"https://...\"}",
            secure: true,
            single_line: false,
            min_height: Some(96.0),
        },
        Some(move |s: &mut RuneShellState| {
            bump_draft_version(s, &scope_for_change);
        }),
    )
}

fn find_pending_save(
    state: &RuneShellState,
    request: &str,
) -> Option<(String, ScopedEditorState)> {
    state
        .local_plugin_ui
        .get(PLUGIN)?
        .iter()
        .find_map(|(key, value)| {
            if !key.starts_with(STATE_PREFIX) {
                return None;
            }
            let scoped =
                serde_json::from_value::<ScopedEditorState>(value.clone())
                    .ok()?;
            (scoped.pending_save.as_ref()?.correlation.request_id == request)
                .then(|| (key.clone(), scoped))
        })
}

/// Records an intermediate transport ACK for an in-flight MCP save.
/// An ACK alone NEVER settles the save or clears the user's draft; only
/// [`finish_save`] (on `HostUpdate::PluginActionFinished`) can settle.
pub(crate) fn record_ack(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
) -> bool {
    if plugin != PLUGIN || request.is_empty() {
        return false;
    }
    let Some((key, mut scoped)) = find_pending_save(state, request) else {
        return false;
    };
    if let Some(pending) = scoped.pending_save.as_mut() {
        pending.acked = true;
    }
    local_ui_set(state, PLUGIN, key, &scoped);
    true
}

/// Correlates `HostUpdate::PluginActionFinished` against the exact 4-part key
/// `(window_id, scope, request_id, submitted_version)`.
pub(crate) fn finish_save(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) -> bool {
    if plugin != PLUGIN || request.is_empty() {
        return false;
    }
    let window_id = state.with_workspace(|ws| ws.replica().to_string());
    let Some((key, mut scoped)) = find_pending_save(state, request) else {
        return false;
    };
    let Some(pending) = scoped.pending_save.take() else {
        return false;
    };
    let scope = pending.correlation.scope.clone();
    let exact_match = !pending.abandoned
        && pending.correlation.matches(
            &window_id,
            &scope,
            request,
            scoped.draft_version,
        );

    if exact_match {
        match error {
            Some(err) => {
                scoped.phase = SavePhase::Rejected {
                    message: redact_validation_error(err),
                };
            }
            None => {
                clear_draft_inputs(state, &scope);
                scoped.mode = None;
                scoped.phase = SavePhase::Saved;
                scoped.validation = ValidationState::Unchecked;
                scoped.validation_error = None;
                scoped.request_token = None;
                scoped.initial_digest.clear();
            }
        }
    } else if matches!(
        &scoped.phase,
        SavePhase::Saving { request_id, .. } if request_id == request
    ) {
        // User edited during save or cancelled & started a new draft:
        // keep the newer draft intact and allow saving it.
        scoped.phase = SavePhase::Idle;
    }

    local_ui_set(state, PLUGIN, key, &scoped);
    true
}

impl McpEditor {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        let scope = route_scope(state, workspace)?;
        let data = scope_plugin_data(state, workspace, &scope);
        if matches!(scope, Scope::Project { .. }) && data.is_none() {
            let active = workspace.active_project_id();
            let listed = workspace
                .synced
                .catalog
                .listed_projects()
                .any(|row| Some(row.id.as_str()) == scope.project());
            if !listed || active.as_ref().map(|p| p.as_str()) != scope.project()
            {
                return None;
            }
        }
        let window_id = workspace.replica().to_string();
        let offline = state.remote_page_connection() == Some(false);
        let editable_servers = editable_servers_from(data);
        let scoped = load_scoped(state, &scope);

        let dirty = if scoped.mode.is_some() {
            let current_name =
                plugin_input_text(state, &name_input_field_key(&scope));
            let current_entry =
                plugin_input_text(state, &entry_input_field_key(&scope));
            draft_digest(&current_name, &current_entry) != scoped.initial_digest
        } else {
            false
        };

        let native_editor_slot =
            scoped.mode.is_some().then(|| ENTRY_SLOT.to_owned());

        let revision = digest((
            &window_id,
            &scope,
            &scoped.mode,
            scoped.draft_version,
            dirty,
            offline,
            &scoped.validation,
            &scoped.validation_error,
            &scoped.phase,
            &scoped.request_token,
            &native_editor_slot,
            &editable_servers,
        ));

        let view = View {
            window_id,
            scope: scope.clone(),
            revision,
            mode: scoped.mode,
            draft_version: scoped.draft_version,
            dirty,
            offline,
            validation: scoped.validation,
            validation_error: scoped.validation_error,
            phase: scoped.phase,
            request_token: scoped.request_token,
            native_editor_slot,
            editable_servers,
        };

        Some(Self { view, scope })
    }

    pub(super) fn scope(&self) -> &Scope {
        &self.scope
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = state.with_workspace(|ws| Self::capture(state, ws))
        else {
            return;
        };
        if live.scope != self.scope || !live.admits(binding) {
            return;
        }
        let scope = live.scope.clone();
        let window_id = live.view.window_id.clone();

        match &binding.action {
            Action::OpenAdd { .. } => {
                let mut scoped = load_scoped(state, &scope);
                scoped.reset_draft(Some(Mode::Add), draft_digest("", ""));
                set_draft_inputs(state, &scope, String::new(), String::new());
                store_scoped(state, &scope, &scoped);
            }
            Action::OpenEdit { name, .. } => {
                let entry = state.with_workspace(|ws| {
                    settings_entry_json(
                        scope_plugin_data(state, ws, &scope),
                        name,
                    )
                });
                let Some(entry) = entry else {
                    return;
                };
                let mut scoped = load_scoped(state, &scope);
                scoped.reset_draft(
                    Some(Mode::Edit { name: name.clone() }),
                    draft_digest(name, &entry),
                );
                set_draft_inputs(state, &scope, name.clone(), entry);
                store_scoped(state, &scope, &scoped);
            }
            Action::RequestSave { draft_version, .. } => {
                if live.view.offline {
                    return;
                }
                let mut scoped = load_scoped(state, &scope);
                let Some(mode) = scoped.mode.clone() else {
                    return;
                };
                if scoped.draft_version != *draft_version
                    || matches!(scoped.phase, SavePhase::Saving { .. })
                {
                    return;
                }
                let raw_name =
                    plugin_input_text(state, &name_input_field_key(&scope));
                let raw_entry =
                    plugin_input_text(state, &entry_input_field_key(&scope));
                let user_names = state.with_workspace(|ws| {
                    user_names_from(scope_plugin_data(state, ws, &scope))
                });
                match validate_entry(&mode, &raw_name, &raw_entry, &user_names)
                {
                    Ok(_) => {
                        scoped.validation = ValidationState::Valid;
                        scoped.validation_error = None;
                        scoped.phase = SavePhase::Confirming;
                        scoped.request_token =
                            Some(uuid::Uuid::new_v4().to_string());
                    }
                    Err(message) => scoped.set_invalid(message),
                }
                store_scoped(state, &scope, &scoped);
            }
            Action::ConfirmSave {
                request_token,
                draft_version,
                ..
            } => {
                if live.view.offline {
                    return;
                }
                let mut scoped = load_scoped(state, &scope);
                let Some(mode) = scoped.mode.clone() else {
                    return;
                };
                if scoped.draft_version != *draft_version
                    || !matches!(scoped.phase, SavePhase::Confirming)
                    || scoped.request_token.as_deref()
                        != Some(request_token.as_str())
                    || scoped.pending_save.is_some()
                {
                    return;
                }
                submit_save(state, &scope, &window_id, &mode, &mut scoped);
                store_scoped(state, &scope, &scoped);
            }
            Action::RetrySave { draft_version, .. } => {
                if live.view.offline {
                    return;
                }
                let mut scoped = load_scoped(state, &scope);
                let Some(mode) = scoped.mode.clone() else {
                    return;
                };
                if scoped.draft_version != *draft_version
                    || !matches!(scoped.phase, SavePhase::Rejected { .. })
                    || scoped.pending_save.is_some()
                {
                    return;
                }
                submit_save(state, &scope, &window_id, &mode, &mut scoped);
                store_scoped(state, &scope, &scoped);
            }
            Action::Cancel { .. } => {
                let mut scoped = load_scoped(state, &scope);
                if let Some(pending) = scoped.pending_save.as_mut() {
                    pending.abandoned = true;
                }
                clear_draft_inputs(state, &scope);
                scoped.reset_draft(None, String::new());
                store_scoped(state, &scope, &scoped);
            }
        }
    }
}

fn submit_save(
    state: &mut RuneShellState,
    scope: &Scope,
    window_id: &str,
    mode: &Mode,
    scoped: &mut ScopedEditorState,
) {
    let raw_name = plugin_input_text(state, &name_input_field_key(scope));
    let raw_entry = plugin_input_text(state, &entry_input_field_key(scope));
    let user_names = state.with_workspace(|ws| {
        user_names_from(scope_plugin_data(state, ws, scope))
    });
    match validate_entry(mode, &raw_name, &raw_entry, &user_names) {
        Ok((name, entry)) => {
            let request_id = uuid::Uuid::new_v4().to_string();
            let submitted_version = scoped.draft_version;
            let act_kind = match mode {
                Mode::Add => "add",
                Mode::Edit { .. } => "edit",
            };
            scoped.validation = ValidationState::Valid;
            scoped.validation_error = None;
            scoped.request_token = None;
            scoped.phase = SavePhase::Saving {
                request_id: request_id.clone(),
                submitted_version,
            };
            scoped.pending_save = Some(PendingSave {
                correlation: CorrelationKey {
                    window_id: window_id.to_owned(),
                    scope: scope.clone(),
                    request_id: request_id.clone(),
                    submitted_version,
                },
                abandoned: false,
                acked: false,
            });
            state
                .pending_workspace_events
                .push(WorkspaceEvent::PluginAct {
                    plugin: PLUGIN.to_owned(),
                    action: json!({
                        "act": act_kind,
                        "name": name,
                        "entry": entry,
                    }),
                    asker: None,
                    setup_scope: None,
                    request: Some(request_id),
                });
        }
        Err(message) => scoped.set_invalid(message),
    }
}

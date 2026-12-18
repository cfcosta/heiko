//! Plugin-owned `ClientSurface`s for `heiko-mcp` (`mcp_editor`, `mcp_actions`,
//! and `mcp_contributions`, ADR 0089).

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_plugin::client_surface::{
    ClientActionHost,
    ClientSurface,
    ClientSurfaceHost,
    ClientSurfaceOutput,
    PluginActionFinished,
    SurfaceRoute,
    ToolCard,
    array_slice as array_field,
    bool_field,
    canonical_digest as digest,
    display_capped as display,
    plugin_input_key,
    str_field,
    strip_null_fields,
    u64_field,
    valid_server_name,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{NAME as MCP_PLUGIN, config::entry_hash as mcp_entry_hash};

const MCP_SERVERS_PAGE: &str = "servers";
const NEEDS_AUTH: &str = "needs-auth";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum McpScope {
    Global,
    Project { project: String },
}

impl McpScope {
    fn from_project(project: Option<String>) -> Self {
        project.map_or(Self::Global, |project| Self::Project { project })
    }

    fn key_suffix(&self) -> String {
        match self {
            Self::Global => "global".to_owned(),
            Self::Project { project } => format!("project.{project}"),
        }
    }

    fn project(&self) -> Option<&str> {
        match self {
            Self::Global => None,
            Self::Project { project } => Some(project.as_str()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum McpEditorMode {
    Add,
    Edit { name: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum McpSavePhase {
    #[default]
    Idle,
    Confirming,
    Saving {
        request_id: String,
        submitted_version: u64,
    },
    Saved,
    Rejected {
        message: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum McpValidationState {
    #[default]
    Unchecked,
    Valid,
    Invalid {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct McpPendingSave {
    window_id: String,
    scope: McpScope,
    request_id: String,
    submitted_version: u64,
    abandoned: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct McpScopedEditorState {
    mode: Option<McpEditorMode>,
    draft_version: u64,
    initial_digest: String,
    phase: McpSavePhase,
    request_token: Option<String>,
    validation: McpValidationState,
    validation_error: Option<String>,
    pending_save: Option<McpPendingSave>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct McpPendingRemoval {
    server_id: String,
    name: String,
    scope: McpScope,
    entry_hash: String,
    revision: String,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
struct McpAuthInfo {
    signed_in: bool,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
struct McpServerRow {
    name: String,
    defined: Option<String>,
    enabled: bool,
    state: Option<String>,
    off: Option<String>,
    entry: Option<Value>,
    auth: Option<McpAuthInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct McpRowCaps {
    server_id: String,
    name: String,
    scope: McpScope,
    can_remove: bool,
    entry_hash: String,
    enabled: bool,
    signed_in: bool,
    can_toggle: bool,
    can_connect: bool,
    can_authorize: bool,
}

fn is_valid_entry_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn parse_mcp_tool_name(tool: &str) -> Option<(&str, &str)> {
    let rest = tool.strip_prefix("mcp__")?;
    let (server, tool_name) = rest.split_once("__")?;
    if !valid_server_name(server) || tool_name.is_empty() {
        return None;
    }
    Some((server, tool_name))
}

fn mcp_editor_state_key(scope: &McpScope) -> String {
    format!("client-mcp-editor.{}", scope.key_suffix())
}

fn mcp_name_input_key(scope: &McpScope) -> String {
    plugin_input_key(
        MCP_PLUGIN,
        &format!("client-mcp-name.{}", scope.key_suffix()),
        true,
    )
}

fn mcp_entry_input_key(scope: &McpScope) -> String {
    plugin_input_key(
        MCP_PLUGIN,
        &format!("client-mcp-entry.{}", scope.key_suffix()),
        true,
    )
}

fn mcp_removal_transient_key(scope: &McpScope) -> String {
    format!("client-mcp-actions-removing.{}", scope.key_suffix())
}

fn mcp_route_project(host: &dyn ClientSurfaceHost) -> Option<Option<String>> {
    let SurfaceRoute::Plugin {
        plugin,
        page,
        params,
    } = host.route()
    else {
        return None;
    };
    if plugin != MCP_PLUGIN || page != MCP_SERVERS_PAGE {
        return None;
    }
    if host.manage_available()
        && params.get("manage").is_some_and(|v| v == "true")
    {
        return None;
    }
    Some(params.get("project").filter(|v| !v.is_empty()).cloned())
}

fn mcp_scoped_plugin_data(
    host: &dyn ClientSurfaceHost,
    project: Option<&str>,
) -> Option<Value> {
    if host.plugin_scope_denied(MCP_PLUGIN) {
        return None;
    }
    match project {
        None => host
            .catalog_plugin_data(MCP_PLUGIN)
            .map(|pv| pv.json().clone()),
        Some(project) => {
            if host.active_project_id().as_deref() != Some(project) {
                return None;
            }
            host.project_row(project)?
                .plugins
                .get(MCP_PLUGIN)
                .map(|pv| pv.json().clone())
        }
    }
}

fn load_mcp_scoped(
    host: &dyn ClientSurfaceHost,
    scope: &McpScope,
) -> McpScopedEditorState {
    host.local_ui_raw(MCP_PLUGIN, &mcp_editor_state_key(scope))
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

fn store_mcp_scoped(
    host: &mut dyn ClientActionHost,
    scope: &McpScope,
    scoped: &McpScopedEditorState,
) {
    if let Ok(val) = serde_json::to_value(scoped) {
        host.local_ui_set_raw(MCP_PLUGIN, &mcp_editor_state_key(scope), val);
    }
}

fn clear_mcp_inputs(host: &mut dyn ClientActionHost, scope: &McpScope) {
    host.remove_plugin_input(&mcp_name_input_key(scope));
    host.remove_plugin_input(&mcp_entry_input_key(scope));
}

fn clear_mcp_validation(scoped: &mut McpScopedEditorState) {
    scoped.validation = McpValidationState::Unchecked;
    scoped.validation_error = None;
    scoped.request_token = None;
}

fn reset_mcp_draft(
    scoped: &mut McpScopedEditorState,
    mode: Option<McpEditorMode>,
    initial_digest: String,
) {
    scoped.mode = mode;
    scoped.draft_version = scoped.draft_version.saturating_add(1);
    scoped.initial_digest = initial_digest;
    clear_mcp_validation(scoped);
    if !matches!(scoped.phase, McpSavePhase::Saving { .. }) {
        scoped.phase = McpSavePhase::Idle;
    }
}

fn set_mcp_invalid(scoped: &mut McpScopedEditorState, message: String) {
    scoped.validation = McpValidationState::Invalid {
        message: message.clone(),
    };
    scoped.validation_error = Some(message);
    scoped.phase = McpSavePhase::Idle;
    scoped.request_token = None;
}

fn require_mcp_scope(
    host: &dyn ClientSurfaceHost,
    scope: &McpScope,
    require_online: bool,
) -> Option<String> {
    let conn = host.connection();
    if require_online && conn.offline {
        return None;
    }
    let live = McpScope::from_project(mcp_route_project(host)?);
    (&live == scope).then_some(conn.replica_id)
}

fn parse_scope(payload: &Value) -> Option<McpScope> {
    serde_json::from_value(payload.get("scope")?.clone()).ok()
}

fn opt_str<'a>(value: &'a Value, key: &str) -> Option<Option<&'a str>> {
    match value.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(s)) => Some(Some(s.as_str())),
        _ => None,
    }
}

fn redact_validation_error(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return "Invalid server configuration.".to_owned();
    }
    let lower = trimmed.to_ascii_lowercase();
    const MARKERS: [&str; 12] = [
        "authorization",
        "bearer ",
        "x-api-key",
        "api_key",
        "apikey",
        "secret",
        "password",
        "token",
        "sk-",
        "ghp_",
        "xoxb-",
        "private_key",
    ];
    if MARKERS.iter().any(|m| lower.contains(m)) {
        return "Server configuration error (credential details redacted)."
            .to_owned();
    }
    let mut out = trimmed.to_owned();
    if out.len() > 240 {
        out.truncate(out.floor_char_boundary(240));
    }
    out
}

fn validate_live_mcp_draft(
    host: &dyn ClientSurfaceHost,
    scope: &McpScope,
    mode: &McpEditorMode,
) -> Result<(String, Value), String> {
    let raw_name = host.plugin_input_text(&mcp_name_input_key(scope));
    let raw_entry = host.plugin_input_text(&mcp_entry_input_key(scope));
    let mut user_names = BTreeSet::new();
    if let Some(data) = mcp_scoped_plugin_data(host, scope.project()) {
        for item in array_field(&data, "user_names") {
            if let Some(s) = item.as_str() {
                user_names.insert(s.to_owned());
            }
        }
        for row in array_field(&data, "servers") {
            if str_field(row, "defined") == Some("user")
                && let Some(name) = str_field(row, "name")
            {
                user_names.insert(name.to_owned());
            }
        }
    }

    let name = match mode {
        McpEditorMode::Add => raw_name.trim().to_owned(),
        McpEditorMode::Edit { name } => name.trim().to_owned(),
    };
    if !valid_server_name(&name) {
        return Err(redact_validation_error(
            "Server name must use letters, digits, '-' or '_'.",
        ));
    }
    if matches!(mode, McpEditorMode::Add) && user_names.contains(&name) {
        return Err(redact_validation_error(&format!(
            "Your file mcp.json already has a server named `{name}`: edit it there, or pick another name."
        )));
    }
    let parsed: Value = serde_json::from_str(&raw_entry).map_err(|err| {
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
    for key in ["headers", "env"] {
        if let Some(section) = obj.get(key)
            && !section
                .as_object()
                .is_some_and(|m| m.values().all(Value::is_string))
        {
            return Err(redact_validation_error(
                "Headers and environment entries must be JSON objects of strings.",
            ));
        }
    }
    Ok((name, parsed))
}

fn open_mcp_editor(
    host: &mut dyn ClientActionHost,
    scope: &McpScope,
    mode: McpEditorMode,
    name: String,
    entry: String,
) {
    if require_mcp_scope(host, scope, false).is_none() {
        return;
    }
    let mut scoped = load_mcp_scoped(host, scope);
    if scoped.mode.is_some() {
        return;
    }
    let initial = digest((name.as_str(), entry.as_str()));
    reset_mcp_draft(&mut scoped, Some(mode), initial);
    host.set_plugin_input(mcp_name_input_key(scope), name, false);
    host.set_plugin_input(mcp_entry_input_key(scope), entry, true);
    store_mcp_scoped(host, scope, &scoped);
}

enum McpSaveIntent<'a> {
    Request,
    Confirm(&'a str),
    Retry,
}

fn apply_mcp_editor_save(
    host: &mut dyn ClientActionHost,
    scope: &McpScope,
    draft_version: u64,
    intent: McpSaveIntent<'_>,
) {
    let Some(window_id) = require_mcp_scope(host, scope, true) else {
        return;
    };
    let mut scoped = load_mcp_scoped(host, scope);
    let Some(mode) = scoped.mode.clone() else {
        return;
    };
    if scoped.draft_version != draft_version {
        return;
    }
    let phase_ok = match intent {
        McpSaveIntent::Request => {
            !matches!(scoped.phase, McpSavePhase::Saving { .. })
        }
        McpSaveIntent::Confirm(token) => {
            scoped.pending_save.is_none()
                && matches!(scoped.phase, McpSavePhase::Confirming)
                && scoped.request_token.as_deref() == Some(token)
        }
        McpSaveIntent::Retry => {
            scoped.pending_save.is_none()
                && matches!(scoped.phase, McpSavePhase::Rejected { .. })
        }
    };
    if !phase_ok {
        return;
    }
    match validate_live_mcp_draft(host, scope, &mode) {
        Ok((name, entry)) => {
            scoped.validation = McpValidationState::Valid;
            scoped.validation_error = None;
            if matches!(intent, McpSaveIntent::Request) {
                scoped.phase = McpSavePhase::Confirming;
                scoped.request_token = Some(host.next_request_id());
            } else {
                let request_id = host.next_request_id();
                let submitted_version = scoped.draft_version;
                let act = match mode {
                    McpEditorMode::Add => "add",
                    McpEditorMode::Edit { .. } => "edit",
                };
                scoped.request_token = None;
                scoped.phase = McpSavePhase::Saving {
                    request_id: request_id.clone(),
                    submitted_version,
                };
                scoped.pending_save = Some(McpPendingSave {
                    window_id,
                    scope: scope.clone(),
                    request_id: request_id.clone(),
                    submitted_version,
                    abandoned: false,
                });
                host.emit_plugin_act_with_request(
                    MCP_PLUGIN,
                    json!({ "act": act, "name": name, "entry": entry }),
                    Some(request_id),
                );
            }
        }
        Err(message) => set_mcp_invalid(&mut scoped, message),
    }
    store_mcp_scoped(host, scope, &scoped);
}

/// Plugin-owned `mcp_editor` surface.
pub struct McpEditorSurface;

impl ClientSurface for McpEditorSurface {
    fn key(&self) -> &'static str {
        "mcp_editor"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let scope = McpScope::from_project(mcp_route_project(host)?);
        let data = mcp_scoped_plugin_data(host, scope.project());
        if let Some(project) = scope.project()
            && data.is_none()
            && (host.project_row(project).is_none()
                || host.active_project_id().as_deref() != Some(project))
        {
            return None;
        }

        let conn = host.connection();
        let window_id = conn.replica_id;
        let offline = conn.offline;
        let mut editable_servers: Vec<String> = data
            .as_ref()
            .map(|d| array_field(d, "servers"))
            .unwrap_or(&[])
            .iter()
            .filter(|r| str_field(r, "defined") == Some("settings"))
            .filter_map(|r| str_field(r, "name"))
            .filter(|n| valid_server_name(n))
            .map(str::to_owned)
            .collect();
        editable_servers.sort_unstable();
        editable_servers.dedup();
        editable_servers.truncate(64);

        let scoped = load_mcp_scoped(host, &scope);
        let dirty = scoped.mode.is_some() && {
            let name = host.plugin_input_text(&mcp_name_input_key(&scope));
            let entry = host.plugin_input_text(&mcp_entry_input_key(&scope));
            digest((name.as_str(), entry.as_str())) != scoped.initial_digest
        };
        let native_editor_slot = scoped
            .mode
            .is_some()
            .then(|| "native/mcp-editor-entry".to_owned());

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

        Some(ClientSurfaceOutput::view_only(strip_null_fields(json!({
            "window_id": window_id,
            "scope": scope,
            "revision": revision,
            "mode": scoped.mode,
            "draft_version": scoped.draft_version,
            "dirty": dirty,
            "offline": offline,
            "validation": scoped.validation,
            "validation_error": scoped.validation_error,
            "phase": scoped.phase,
            "request_token": scoped.request_token,
            "native_editor_slot": native_editor_slot,
            "editable_servers": editable_servers,
            "name_input_key": mcp_name_input_key(&scope),
            "entry_input_key": mcp_entry_input_key(&scope),
        }))))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        match kind {
            "mcp_editor_open_add" => {
                if let Some(sc) = parse_scope(payload) {
                    open_mcp_editor(
                        host,
                        &sc,
                        McpEditorMode::Add,
                        String::new(),
                        String::new(),
                    );
                }
                true
            }
            "mcp_editor_open_edit" => {
                if let (Some(sc), Some(name)) =
                    (parse_scope(payload), str_field(payload, "name"))
                    && valid_server_name(name)
                    && let Some(data) =
                        mcp_scoped_plugin_data(host, sc.project())
                    && let Some(row) =
                        array_field(&data, "servers").iter().find(|r| {
                            str_field(r, "defined") == Some("settings")
                                && str_field(r, "name") == Some(name)
                        })
                    && let Some(entry_val) =
                        row.get("entry").filter(|v| !v.is_null())
                    && let Ok(entry) = serde_json::to_string_pretty(entry_val)
                {
                    open_mcp_editor(
                        host,
                        &sc,
                        McpEditorMode::Edit {
                            name: name.to_owned(),
                        },
                        name.to_owned(),
                        entry,
                    );
                }
                true
            }
            "mcp_editor_request_save" => {
                if let (Some(sc), Some(ver)) =
                    (parse_scope(payload), u64_field(payload, "draft_version"))
                {
                    apply_mcp_editor_save(
                        host,
                        &sc,
                        ver,
                        McpSaveIntent::Request,
                    );
                }
                true
            }
            "mcp_editor_confirm_save" => {
                if let (Some(sc), Some(ver), Some(tok)) = (
                    parse_scope(payload),
                    u64_field(payload, "draft_version"),
                    str_field(payload, "request_token"),
                ) {
                    apply_mcp_editor_save(
                        host,
                        &sc,
                        ver,
                        McpSaveIntent::Confirm(tok),
                    );
                }
                true
            }
            "mcp_editor_retry_save" => {
                if let (Some(sc), Some(ver)) =
                    (parse_scope(payload), u64_field(payload, "draft_version"))
                {
                    apply_mcp_editor_save(host, &sc, ver, McpSaveIntent::Retry);
                }
                true
            }
            "mcp_editor_cancel" => {
                if let Some(sc) = parse_scope(payload)
                    && require_mcp_scope(host, &sc, false).is_some()
                {
                    let mut scoped = load_mcp_scoped(host, &sc);
                    if let Some(pending) = scoped.pending_save.as_mut() {
                        pending.abandoned = true;
                    }
                    clear_mcp_inputs(host, &sc);
                    reset_mcp_draft(&mut scoped, None, String::new());
                    store_mcp_scoped(host, &sc, &scoped);
                }
                true
            }
            "mcp_editor_bump_draft" => {
                if let Some(sc) = parse_scope(payload) {
                    let mut scoped = load_mcp_scoped(host, &sc);
                    if scoped.mode.is_some() {
                        scoped.draft_version =
                            scoped.draft_version.saturating_add(1);
                        clear_mcp_validation(&mut scoped);
                        if matches!(
                            scoped.phase,
                            McpSavePhase::Rejected { .. } | McpSavePhase::Saved
                        ) {
                            scoped.phase = McpSavePhase::Idle;
                        }
                        store_mcp_scoped(host, &sc, &scoped);
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn on_plugin_action_finished(
        &self,
        event: &PluginActionFinished,
        host: &mut dyn ClientActionHost,
    ) {
        if event.plugin != MCP_PLUGIN || event.request.is_empty() {
            return;
        }
        let window_id = host.connection().replica_id;
        let found = host.local_ui_namespace(MCP_PLUGIN).into_iter().find_map(
            |(key, value)| {
                if !key.starts_with("client-mcp-editor.") {
                    return None;
                }
                let scoped =
                    serde_json::from_value::<McpScopedEditorState>(value)
                        .ok()?;
                (scoped.pending_save.as_ref()?.request_id == event.request)
                    .then_some((key, scoped))
            },
        );
        let Some((key, mut scoped)) = found else {
            return;
        };
        let Some(pending) = scoped.pending_save.take() else {
            return;
        };
        let scope = pending.scope.clone();
        let exact_match = !pending.abandoned
            && pending.window_id == window_id
            && pending.request_id == event.request
            && pending.submitted_version == scoped.draft_version;

        if exact_match {
            match event.error.as_deref() {
                Some(err) => {
                    scoped.phase = McpSavePhase::Rejected {
                        message: redact_validation_error(err),
                    };
                }
                None => {
                    clear_mcp_inputs(host, &scope);
                    scoped.mode = None;
                    scoped.phase = McpSavePhase::Saved;
                    clear_mcp_validation(&mut scoped);
                    scoped.initial_digest.clear();
                }
            }
        } else if matches!(
            &scoped.phase,
            McpSavePhase::Saving { request_id, .. }
                if request_id == &event.request
        ) {
            scoped.phase = McpSavePhase::Idle;
        }

        if let Ok(val) = serde_json::to_value(&scoped) {
            host.local_ui_set_raw(MCP_PLUGIN, &key, val);
        }
    }
}

// ---------------------------------------------------------------------------
// mcp_actions
// ---------------------------------------------------------------------------

fn mcp_action_rows(
    host: &dyn ClientSurfaceHost,
    scope: &McpScope,
    offline: bool,
) -> Vec<McpRowCaps> {
    let Some(raw) = mcp_scoped_plugin_data(host, scope.project()) else {
        return Vec::new();
    };
    let Some(servers) = raw["servers"].as_array() else {
        return Vec::new();
    };
    if servers
        .len()
        .saturating_add(array_field(&raw, "pending").len())
        > 128
    {
        return Vec::new();
    }
    let in_project = matches!(scope, McpScope::Project { .. });
    let mut rows: Vec<McpRowCaps> = servers
        .iter()
        .filter_map(|raw_row| {
            let row: McpServerRow =
                serde_json::from_value(raw_row.clone()).ok()?;
            let defined = row.defined.as_deref();
            if !valid_server_name(&row.name)
                || !matches!(defined, Some("repo" | "settings" | "user") | None)
            {
                return None;
            }
            let inherited = in_project && defined != Some("repo");
            let hash = (defined == Some("settings") && !inherited)
                .then(|| {
                    row.entry
                        .as_ref()
                        .filter(|v| !v.is_null())
                        .map(mcp_entry_hash)
                })
                .flatten()
                .unwrap_or_default();
            let off = row.off.as_deref();
            let toggle_locked = off == Some("entry")
                || (in_project && off == Some("everywhere"));
            Some(McpRowCaps {
                server_id: format!("configured/{}", row.name),
                name: row.name,
                scope: scope.clone(),
                can_remove: !offline
                    && defined == Some("settings")
                    && !inherited
                    && is_valid_entry_hash(&hash),
                entry_hash: hash,
                enabled: row.enabled,
                signed_in: row.auth.as_ref().is_some_and(|a| a.signed_in),
                can_toggle: !offline && !toggle_locked,
                can_connect: !offline && row.enabled,
                can_authorize: !offline
                    && row.enabled
                    && row.state.as_deref() == Some(NEEDS_AUTH)
                    && row.auth.is_some(),
            })
        })
        .collect();
    rows.sort_unstable_by(|a, b| {
        a.name.cmp(&b.name).then(a.server_id.cmp(&b.server_id))
    });
    rows.dedup_by(|a, b| a.server_id == b.server_id);
    rows
}

fn dispatch_mcp_row_action(
    host: &mut dyn ClientActionHost,
    scope: &McpScope,
    server_id: &str,
    predicate: impl Fn(&McpRowCaps) -> bool,
    build_action: impl FnOnce(String) -> Value,
) {
    if require_mcp_scope(host, scope, true).is_none() {
        return;
    }
    let name = mcp_action_rows(host, scope, false)
        .into_iter()
        .find(|r| r.server_id == server_id && r.scope == *scope && predicate(r))
        .map(|r| r.name);
    if let Some(name) = name {
        host.emit_plugin_act(MCP_PLUGIN, build_action(name));
    }
}

/// Plugin-owned `mcp_actions` surface.
pub struct McpActionsSurface;

impl ClientSurface for McpActionsSurface {
    fn key(&self) -> &'static str {
        "mcp_actions"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let scope = McpScope::from_project(mcp_route_project(host)?);
        let offline = host.connection().offline;
        let rows = mcp_action_rows(host, &scope, offline);
        let rows_revision = digest((&scope, offline, &rows));
        let pending_removal = host
            .local_ui_raw(MCP_PLUGIN, &mcp_removal_transient_key(&scope))
            .and_then(|v| serde_json::from_value::<McpPendingRemoval>(v).ok())
            .filter(|p| {
                p.scope == scope
                    && is_valid_entry_hash(&p.entry_hash)
                    && rows.iter().any(|r| {
                        r.server_id == p.server_id
                            && r.name == p.name
                            && r.scope == scope
                            && r.entry_hash == p.entry_hash
                    })
            });
        Some(ClientSurfaceOutput::view_only(strip_null_fields(json!({
            "scope": scope,
            "revision": digest((&rows_revision, &pending_removal)),
            "offline": offline,
            "rows": rows,
            "pending_removal": pending_removal,
        }))))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        match kind {
            "mcp_actions_arm_remove" => {
                if let (Some(server_id), Some(sc)) =
                    (str_field(payload, "server_id"), parse_scope(payload))
                    && require_mcp_scope(host, &sc, true).is_some()
                {
                    let rows = mcp_action_rows(host, &sc, false);
                    if let Some(row) = rows.iter().find(|r| {
                        r.server_id == server_id
                            && r.scope == sc
                            && r.can_remove
                            && is_valid_entry_hash(&r.entry_hash)
                    }) && let Ok(val) =
                        serde_json::to_value(McpPendingRemoval {
                            server_id: row.server_id.clone(),
                            name: row.name.clone(),
                            scope: sc.clone(),
                            entry_hash: row.entry_hash.clone(),
                            revision: digest((&sc, false, &rows)),
                        })
                    {
                        host.local_ui_set_raw(
                            MCP_PLUGIN,
                            &mcp_removal_transient_key(&sc),
                            val,
                        );
                    }
                }
                true
            }
            "mcp_actions_cancel_remove" => {
                if let Some(sc) = parse_scope(payload)
                    && require_mcp_scope(host, &sc, false).is_some()
                {
                    host.local_ui_remove(
                        MCP_PLUGIN,
                        &mcp_removal_transient_key(&sc),
                    );
                }
                true
            }
            "mcp_actions_confirm_remove" => {
                if let (Some(server_id), Some(name), Some(sc), Some(entry_hash)) = (
                    str_field(payload, "server_id"),
                    str_field(payload, "name"),
                    parse_scope(payload),
                    str_field(payload, "entry_hash"),
                ) && require_mcp_scope(host, &sc, false).is_some()
                {
                    host.local_ui_remove(
                        MCP_PLUGIN,
                        &mcp_removal_transient_key(&sc),
                    );
                    if !host.connection().offline
                        && is_valid_entry_hash(entry_hash)
                        && mcp_action_rows(host, &sc, false).iter().any(|r| {
                            r.server_id == server_id
                                && r.name == name
                                && r.scope == sc
                                && r.can_remove
                                && r.entry_hash == entry_hash
                        })
                    {
                        host.emit_plugin_act(
                            MCP_PLUGIN,
                            json!({
                                "act": "remove",
                                "name": name,
                                "expected": entry_hash,
                            }),
                        );
                    }
                }
                true
            }
            "mcp_actions_connect" => {
                if let (Some(sc), Some(server_id)) =
                    (parse_scope(payload), str_field(payload, "server_id"))
                {
                    dispatch_mcp_row_action(
                        host,
                        &sc,
                        server_id,
                        |r| r.can_connect,
                        |n| {
                            json!({
                                "act": "reconnect",
                                "project": sc.project(),
                                "server": n,
                            })
                        },
                    );
                }
                true
            }
            "mcp_actions_authorize" => {
                if let (Some(sc), Some(server_id)) =
                    (parse_scope(payload), str_field(payload, "server_id"))
                {
                    dispatch_mcp_row_action(
                        host,
                        &sc,
                        server_id,
                        |r| r.can_authorize,
                        |n| {
                            json!({
                                "act": "sign_in",
                                "project": sc.project(),
                                "server": n,
                            })
                        },
                    );
                }
                true
            }
            "mcp_actions_toggle_enable" => {
                if let (Some(sc), Some(enabled), Some(server_id)) = (
                    parse_scope(payload),
                    payload.get("enabled").and_then(Value::as_bool),
                    str_field(payload, "server_id"),
                ) {
                    dispatch_mcp_row_action(
                        host,
                        &sc,
                        server_id,
                        |r| r.can_toggle && r.enabled != enabled,
                        |n| {
                            json!({
                                "act": "enable",
                                "project": sc.project(),
                                "name": n,
                                "enabled": enabled,
                            })
                        },
                    );
                }
                true
            }
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// mcp_contributions
// ---------------------------------------------------------------------------

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "env" | "headers" | "auth" | "bearer" | "x-api-key"
    ) || [
        "secret",
        "token",
        "password",
        "passwd",
        "api_key",
        "apikey",
        "authorization",
        "credential",
        "private_key",
        "cookie",
    ]
    .iter()
    .any(|n| lower.contains(n))
        || lower.ends_with("_key")
        || lower.ends_with("-key")
}

fn sanitize_mcp_transport(transport: &str) -> String {
    let trimmed = transport.trim();
    if let Some((scheme, rest)) = trimmed
        .strip_prefix("https://")
        .map(|r| ("https://", r))
        .or_else(|| trimmed.strip_prefix("http://").map(|r| ("http://", r)))
    {
        let without_query = rest.split(['?', '#']).next().unwrap_or_default();
        let (authority, path) = match without_query.find('/') {
            Some(idx) => (&without_query[..idx], &without_query[idx..]),
            None => (without_query, ""),
        };
        let host = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        return format!("{scheme}{host}{path}");
    }
    redact_inline_secrets(trimmed)
}

fn redact_inline_secrets(input: &str) -> String {
    let mut out_lines = Vec::new();
    for line in input.lines() {
        let mut tokens = Vec::new();
        let mut skip_next = false;
        for raw_token in line.split_whitespace() {
            if skip_next {
                let lower = raw_token.to_ascii_lowercase();
                tokens.push("[redacted]".to_owned());
                skip_next =
                    matches!(lower.as_str(), "bearer" | "basic" | "token");
                continue;
            }
            let lower = raw_token.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "bearer" | "basic" | "authorization:" | "x-api-key:"
            ) {
                tokens.push(raw_token.to_owned());
                skip_next = true;
                continue;
            }
            if raw_token.starts_with("http://")
                || raw_token.starts_with("https://")
            {
                tokens.push(sanitize_mcp_transport(raw_token));
                continue;
            }
            if let Some((lhs, _rhs)) = raw_token.split_once('=') {
                let key = lhs.trim_start_matches('-');
                if is_sensitive_key(key) {
                    tokens.push(format!("{lhs}=[redacted]"));
                    continue;
                }
            }
            if let Some(flag) = raw_token.strip_prefix("--")
                && is_sensitive_key(flag)
            {
                tokens.push(raw_token.to_owned());
                skip_next = true;
                continue;
            }
            tokens.push(raw_token.to_owned());
        }
        out_lines.push(tokens.join(" "));
    }
    out_lines.join("\n")
}

fn sanitize_mcp_text(raw: &str, max_bytes: usize) -> (String, bool) {
    let cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .collect();
    let redacted = redact_inline_secrets(&cleaned);
    if redacted.len() <= max_bytes {
        return (redacted, false);
    }
    let cut = redacted.floor_char_boundary(max_bytes);
    (redacted[..cut].to_owned(), true)
}

fn sanitize_mcp_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| !is_sensitive_key(k))
                .map(|(k, v)| (k.clone(), sanitize_mcp_value(v)))
                .collect(),
        ),
        Value::Array(items) => {
            Value::Array(items.iter().map(sanitize_mcp_value).collect())
        }
        Value::String(s) => Value::String(redact_inline_secrets(s)),
        other => other.clone(),
    }
}

fn project_mcp_status(raw: &Value) -> Option<Value> {
    let servers = array_field(raw, "servers");
    let pending = array_field(raw, "pending");
    if servers.is_empty() && pending.is_empty() {
        return None;
    }
    let count = |s: &str| {
        servers
            .iter()
            .filter(|r| str_field(r, "state") == Some(s))
            .count()
    };
    let (connected, sign_in, failed) =
        (count("connected"), count(NEEDS_AUTH), count("failed"));
    let tone = if !pending.is_empty() || sign_in > 0 {
        "warn"
    } else if failed > 0 {
        "danger"
    } else {
        "quiet"
    };
    let mut parts = vec![match servers.len() {
        0 => "no servers".to_owned(),
        1 => "1 server".to_owned(),
        n => format!("{n} servers"),
    }];
    if bool_field(raw, "started") && !servers.is_empty() {
        parts.push(format!("{connected} connected"));
    }
    for (n, verb) in [(sign_in, "sign-in"), (pending.len(), "approval")] {
        if n == 1 {
            parts.push(format!("1 needs {verb}"));
        } else if n > 1 {
            parts.push(format!("{n} need {verb}"));
        }
    }
    Some(
        json!({ "owner": MCP_PLUGIN, "state": parts.join(" · "), "tone": tone }),
    )
}

fn project_mcp_inbox(project: &str, raw: &Value) -> Vec<Value> {
    let (mut items, mut seen) = (Vec::new(), BTreeSet::new());
    for row in array_field(raw, "pending") {
        if items.len() >= 32 {
            break;
        }
        if bool_field(row, "later") {
            continue;
        }
        let Some(server) =
            str_field(row, "name").filter(|n| valid_server_name(n))
        else {
            continue;
        };
        let Some(hash) = str_field(row, "hash").filter(|h| !h.is_empty())
        else {
            continue;
        };
        let item_id = format!("server:{server}:{hash}");
        if !seen.insert(item_id.clone()) {
            continue;
        }
        let transport = display(
            &sanitize_mcp_transport(
                str_field(row, "transport").unwrap_or_default(),
            ),
            200,
        );
        let entry = row.get("entry").unwrap_or(&Value::Null);
        let entry_preview = if entry.is_null() {
            String::new()
        } else {
            let s = serde_json::to_string(&sanitize_mcp_value(entry))
                .unwrap_or_default();
            sanitize_mcp_text(&s, 240).0
        };
        items.push(json!({
            "item_id": item_id,
            "project": project,
            "server": server,
            "repo": display(str_field(row, "repo").unwrap_or_default(), 120),
            "transport": transport,
            "entry_preview": entry_preview,
            "hash": hash,
            "prompt": format!("The project's .heiko/mcp.json wants to start {server}"),
        }));
    }
    items
}

struct ListedToolMeta {
    server: String,
    tool: String,
    annotations: Value,
}

fn project_mcp_tool_card(
    card: &ToolCard,
    live_server_ids: &BTreeMap<String, String>,
    listed_tools: &BTreeMap<String, ListedToolMeta>,
) -> Value {
    let parsed = parse_mcp_tool_name(&card.tool);
    let listed = listed_tools.get(&card.tool);
    let result = card.data.result.as_ref();
    let details = result.and_then(|r| r.details.as_ref());
    let detail_str =
        |k: &str| details.and_then(|d| str_field(d, k)).map(str::to_owned);

    let server = parsed
        .map(|(s, _)| s.to_owned())
        .or_else(|| listed.map(|m| m.server.clone()))
        .or_else(|| detail_str("server"))
        .unwrap_or_default();
    let tool = listed
        .filter(|m| m.server == server && !m.tool.is_empty())
        .map(|m| m.tool.clone())
        .or_else(|| {
            detail_str("tool").filter(|_| {
                detail_str("server")
                    .as_deref()
                    .is_none_or(|ds| ds == server)
            })
        })
        .or_else(|| parsed.map(|(_, t)| t.to_owned()))
        .unwrap_or_else(|| card.tool.clone());
    let server_id =
        live_server_ids.get(&server).cloned().unwrap_or_else(|| {
            format!(
                "withdrawn/{}",
                if server.is_empty() {
                    "unknown"
                } else {
                    &server
                }
            )
        });
    let subject = match (server.is_empty(), tool.is_empty()) {
        (false, false) => format!("{server} · {tool}"),
        (false, true) => server.clone(),
        (true, false) => tool.clone(),
        (true, true) => card.tool.clone(),
    };
    let annotations = details
        .and_then(|d| d.get("annotations"))
        .filter(|v| v.is_object())
        .or_else(|| {
            listed
                .filter(|m| m.server == server)
                .map(|m| &m.annotations)
        })
        .unwrap_or(&Value::Null);
    let hints: Vec<Value> = [
        ("readOnlyHint", "read-only", "good"),
        ("destructiveHint", "destructive", "bad"),
        ("idempotentHint", "idempotent", "neutral"),
        ("openWorldHint", "open world", "neutral"),
    ]
    .into_iter()
    .filter(|(k, _, _)| bool_field(annotations, k))
    .map(|(_, label, tone)| json!({ "label": label, "tone": tone }))
    .collect();

    let failed = result.filter(|r| r.error).map(|r| {
        sanitize_mcp_text(r.text.lines().next().unwrap_or_default(), 240).0
    });
    let structured = details
        .and_then(|d| d.get("structuredContent"))
        .map(sanitize_mcp_value)
        .map(|s| serde_json::to_string_pretty(&s).unwrap_or_default());

    let err_or = |ok: &'static str| if failed.is_some() { "error" } else { ok };
    let (body_kind, preview, pairs, truncated) = if let Some(text) = structured
    {
        let (safe, trunc) = sanitize_mcp_text(&text, 1024);
        (err_or("structured"), safe, Vec::new(), trunc)
    } else if let Some(res) = result.filter(|r| !r.text.is_empty()) {
        let (safe, trunc) = sanitize_mcp_text(&res.text, 1024);
        (
            if res.error { "error" } else { "text" },
            safe,
            Vec::new(),
            trunc,
        )
    } else if result.is_none()
        && let Some(p) = card.data.partial.as_deref().filter(|s| !s.is_empty())
    {
        let (safe, trunc) = sanitize_mcp_text(p, 1024);
        ("partial", safe, Vec::new(), trunc)
    } else if let Some(obj) = card.data.args.as_object() {
        let (mut pairs, mut trunc) = (Vec::new(), false);
        for (k, v) in obj.iter().filter(|(k, _)| !is_sensitive_key(k)) {
            if pairs.len() >= 16 {
                trunc = true;
                break;
            }
            let safe_v = sanitize_mcp_value(v);
            let raw = match &safe_v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let (val, vt) = sanitize_mcp_text(&raw, 160);
            trunc |= vt;
            pairs.push(json!({ "key": display(k, 80), "value": val }));
        }
        (err_or("args"), String::new(), pairs, trunc)
    } else {
        (err_or("args"), String::new(), Vec::new(), false)
    };

    json!({
        "call_id": card.call_id,
        "server_id": server_id,
        "server": server,
        "tool": tool,
        "subject": subject,
        "hints": hints,
        "body_kind": body_kind,
        "preview": preview,
        "pairs": pairs,
        "failed": failed,
        "truncated": truncated,
    })
}

/// Plugin-owned `mcp_contributions` surface.
pub struct McpContributionsSurface;

impl ClientSurface for McpContributionsSurface {
    fn key(&self) -> &'static str {
        "mcp_contributions"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        if host.plugin_scope_denied(MCP_PLUGIN) {
            return None;
        }
        let run = host.selected_run_id().and_then(|id| host.run(&id));
        let active_pid = host.active_project_id();
        let project = run
            .as_ref()
            .map(|r| r.project.as_str())
            .or(active_pid.as_deref())
            .filter(|pid| host.project_row(pid).is_some())
            .map(str::to_owned);
        let project_raw = project.as_deref().and_then(|pid| {
            host.project_row(pid)?
                .plugins
                .get(MCP_PLUGIN)
                .map(|pv| pv.json().clone())
        });
        let effective_raw = project_raw.as_ref().cloned().or_else(|| {
            host.catalog_plugin_data(MCP_PLUGIN)
                .map(|pv| pv.json().clone())
        });

        let sidebar = project.as_ref().map(|pid| {
            json!({
                "project": pid,
                "label": "MCP servers",
                "target_page": MCP_SERVERS_PAGE,
            })
        });
        let status = effective_raw.as_ref().and_then(project_mcp_status);
        let inbox = match (project.as_deref(), project_raw.as_ref()) {
            (Some(pid), Some(raw)) => project_mcp_inbox(pid, raw),
            _ => Vec::new(),
        };

        let (mut live_server_ids, mut listed_tools) =
            (BTreeMap::new(), BTreeMap::new());
        if let Some(raw) = effective_raw.as_ref() {
            for row in array_field(raw, "servers") {
                let Some(name) =
                    str_field(row, "name").filter(|n| valid_server_name(n))
                else {
                    continue;
                };
                live_server_ids
                    .insert(name.to_owned(), format!("configured/{name}"));
                for t in array_field(row, "tools") {
                    if let Some(full) = str_field(t, "name") {
                        listed_tools.insert(
                            full.to_owned(),
                            ListedToolMeta {
                                server: name.to_owned(),
                                tool: str_field(t, "tool")
                                    .unwrap_or_default()
                                    .to_owned(),
                                annotations: t
                                    .get("annotations")
                                    .cloned()
                                    .unwrap_or(Value::Null),
                            },
                        );
                    }
                }
            }
        }

        let mut cards = Vec::new();
        if let Some(run) = run.as_ref() {
            let mut seen = BTreeSet::new();
            for card in &run.tool_cards {
                if cards.len() >= 64 {
                    break;
                }
                if card.tool.starts_with("mcp__")
                    && seen.insert(card.call_id.clone())
                {
                    cards.push(project_mcp_tool_card(
                        card,
                        &live_server_ids,
                        &listed_tools,
                    ));
                }
            }
        }

        Some(ClientSurfaceOutput::view_only(strip_null_fields(json!({
            "revision": digest((&project, &sidebar, &status, &inbox, &cards)),
            "project": project,
            "sidebar": sidebar,
            "status": status,
            "inbox": inbox,
            "cards": cards,
        }))))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        match kind {
            "mcp_contributions_open_servers" => {
                if !host.is_plugin_disabled(MCP_PLUGIN)
                    && let Some(project) = str_field(payload, "project")
                    && !project.is_empty()
                    && host.project_row(project).is_some()
                {
                    host.navigate_plugin(
                        MCP_PLUGIN,
                        MCP_SERVERS_PAGE,
                        BTreeMap::from([(
                            "project".to_owned(),
                            project.to_owned(),
                        )]),
                    );
                }
                true
            }
            "mcp_contributions_approve_pending"
            | "mcp_contributions_defer_pending" => {
                let act = if kind.ends_with("approve_pending") {
                    "approve"
                } else {
                    "later"
                };
                if !host.is_plugin_disabled(MCP_PLUGIN)
                    && !host.connection().offline
                    && let (Some(project), Some(server), Some(hash)) = (
                        str_field(payload, "project"),
                        str_field(payload, "server"),
                        str_field(payload, "hash"),
                    )
                    && !project.is_empty()
                    && valid_server_name(server)
                    && !hash.is_empty()
                    && let Some(row) = host.project_row(project)
                    && let Some(raw) = row.plugins.get(MCP_PLUGIN)
                    && array_field(raw.json(), "pending").iter().any(|item| {
                        !bool_field(item, "later")
                            && str_field(item, "name") == Some(server)
                            && str_field(item, "hash") == Some(hash)
                    })
                {
                    host.emit_plugin_act(
                        MCP_PLUGIN,
                        json!({
                            "act": act,
                            "project": project,
                            "server": server,
                            "hash": hash,
                        }),
                    );
                }
                true
            }
            "mcp_contributions_reconnect_server"
            | "mcp_contributions_sign_in_server" => {
                let sign_in = kind.ends_with("sign_in_server");
                if !host.is_plugin_disabled(MCP_PLUGIN)
                    && !host.connection().offline
                    && let (Some(project), Some(server)) = (
                        opt_str(payload, "project"),
                        str_field(payload, "server"),
                    )
                    && valid_server_name(server)
                {
                    let raw = match project {
                        Some(pid) => host.project_row(pid).and_then(|r| {
                            r.plugins
                                .get(MCP_PLUGIN)
                                .map(|pv| pv.json().clone())
                        }),
                        None => host
                            .catalog_plugin_data(MCP_PLUGIN)
                            .map(|pv| pv.json().clone()),
                    };
                    if let Some(raw) = raw
                        && array_field(&raw, "servers").iter().any(|row| {
                            str_field(row, "name") == Some(server)
                                && bool_field(row, "enabled")
                                && (!sign_in
                                    || (str_field(row, "state")
                                        == Some(NEEDS_AUTH)
                                        && row
                                            .get("auth")
                                            .is_some_and(|v| !v.is_null())))
                        })
                    {
                        host.emit_plugin_act(
                            MCP_PLUGIN,
                            json!({
                                "act": if sign_in { "sign_in" } else { "reconnect" },
                                "project": project,
                                "server": server,
                            }),
                        );
                    }
                }
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_sanitization_strips_env_headers_tokens_and_url_credentials() {
        let secret = "mcp-ui-env-secret-canary-77301";
        let header = "tok-ui-header-canary-66209";

        let http = sanitize_mcp_transport(&format!(
            "https://alice:{secret}@mcp.example.invalid/sse?api_key={secret}#frag"
        ));
        assert_eq!(http, "https://mcp.example.invalid/sse");
        assert!(!http.contains(secret));

        let stdio = sanitize_mcp_transport(&format!(
            "npx -y @example/docs --token={secret}"
        ));
        assert_eq!(stdio, "npx -y @example/docs --token=[redacted]");
        assert!(!stdio.contains(secret));

        let (late_text, _) =
            sanitize_mcp_text(&format!("late response token={secret}"), 1024);
        assert_eq!(late_text, "late response token=[redacted]");
        assert!(!late_text.contains(secret));

        let (auth_err, _) = sanitize_mcp_text(
            &format!("permission denied Authorization: Bearer {header}"),
            1024,
        );
        assert!(!auth_err.contains(header));

        let sanitized = sanitize_mcp_value(&json!({
            "command": "npx",
            "args": ["-y", "@example/docs", format!("--token={secret}")],
            "env": { "API_KEY": secret },
            "headers": { "Authorization": format!("Bearer {header}") },
        }));
        let serialized = serde_json::to_string(&sanitized).unwrap();
        assert!(!serialized.contains(secret));
        assert!(!serialized.contains(header));
    }
}

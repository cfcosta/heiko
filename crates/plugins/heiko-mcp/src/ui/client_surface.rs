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

use super::{Defined, Servers};
use crate::{
    NAME as MCP_PLUGIN,
    config::{McpConfig, Off, entry_hash as mcp_entry_hash},
    info::Annotations,
};

const MCP_SERVERS_PAGE: &str = "servers";
const NEEDS_AUTH: &str = "needs-auth";
const SENSITIVE: &[&str] = &[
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
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum McpScope {
    Global,
    Project { project: String },
}

impl McpScope {
    fn from_project(p: Option<String>) -> Self {
        p.map_or(Self::Global, |project| Self::Project { project })
    }

    fn from_editor_key(key: &str) -> Option<Self> {
        let s = key.strip_prefix("client-mcp-editor.")?;
        if s == "global" {
            Some(Self::Global)
        } else {
            s.strip_prefix("project.").map(|p| Self::Project {
                project: p.to_owned(),
            })
        }
    }

    fn project(&self) -> Option<&str> {
        match self {
            Self::Global => None,
            Self::Project { project } => Some(project),
        }
    }

    fn suffix(&self) -> String {
        match self {
            Self::Global => "global".to_owned(),
            Self::Project { project } => format!("project.{project}"),
        }
    }

    fn editor_key(&self) -> String {
        format!("client-mcp-editor.{}", self.suffix())
    }

    fn input_key(&self, field: &str) -> String {
        let key = format!("client-mcp-{field}.{}", self.suffix());
        plugin_input_key(MCP_PLUGIN, &key, true)
    }

    fn removal_key(&self) -> String {
        format!("client-mcp-actions-removing.{}", self.suffix())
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
struct McpScopedEditorState {
    mode: Option<McpEditorMode>,
    draft_version: u64,
    initial_digest: String,
    phase: McpSavePhase,
    request_token: Option<String>,
    validation_error: Option<String>,
    saving_window: Option<String>,
}

impl McpScopedEditorState {
    fn load(host: &dyn ClientSurfaceHost, scope: &McpScope) -> Self {
        host.local_ui(MCP_PLUGIN, &scope.editor_key())
    }

    fn store(&self, host: &mut dyn ClientActionHost, scope: &McpScope) {
        host.save_local_ui(MCP_PLUGIN, &scope.editor_key(), self);
    }

    fn clear_validation(&mut self) {
        self.validation_error = None;
        self.request_token = None;
    }

    fn reset(&mut self, mode: Option<McpEditorMode>, initial_digest: String) {
        self.mode = mode;
        self.draft_version = self.draft_version.saturating_add(1);
        self.initial_digest = initial_digest;
        self.clear_validation();
        if !matches!(self.phase, McpSavePhase::Saving { .. }) {
            self.phase = McpSavePhase::Idle;
        }
    }

    fn validation_json(&self) -> Value {
        if let Some(message) = &self.validation_error {
            json!({ "kind": "invalid", "message": message })
        } else if matches!(
            self.phase,
            McpSavePhase::Confirming | McpSavePhase::Saving { .. }
        ) {
            json!({ "kind": "valid" })
        } else {
            json!({ "kind": "unchecked" })
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct McpPendingRemoval {
    server_id: String,
    name: String,
    scope: McpScope,
    entry_hash: String,
    revision: String,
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

fn is_valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn route_project(host: &dyn ClientSurfaceHost) -> Option<Option<String>> {
    let SurfaceRoute::Plugin {
        plugin,
        page,
        params,
    } = host.route()
    else {
        return None;
    };
    let managing = host.manage_available()
        && params.get("manage").is_some_and(|v| v == "true");
    if plugin != MCP_PLUGIN || page != MCP_SERVERS_PAGE || managing {
        return None;
    }
    Some(params.get("project").filter(|v| !v.is_empty()).cloned())
}

fn scoped_data(
    host: &dyn ClientSurfaceHost,
    project: Option<&str>,
) -> Option<Servers> {
    if host.plugin_scope_denied(MCP_PLUGIN) {
        return None;
    }
    match project {
        None => host.plugin_data(MCP_PLUGIN),
        Some(p) if host.active_project_id().as_deref() == Some(p) => {
            host.project_plugin_data(p, MCP_PLUGIN)
        }
        Some(_) => None,
    }
}

fn clear_inputs(host: &mut dyn ClientActionHost, scope: &McpScope) {
    host.remove_plugin_input(&scope.input_key("name"));
    host.remove_plugin_input(&scope.input_key("entry"));
}

fn require_scope(
    host: &dyn ClientSurfaceHost,
    scope: &McpScope,
    online: bool,
) -> Option<String> {
    let conn = host.connection();
    if online && conn.offline {
        return None;
    }
    let live = McpScope::from_project(route_project(host)?);
    (&live == scope).then_some(conn.replica_id)
}

fn parse_scope(payload: &Value) -> Option<McpScope> {
    serde_json::from_value(payload.get("scope")?.clone()).ok()
}

fn redact_error(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return "Invalid server configuration.".to_owned();
    }
    let lower = trimmed.to_ascii_lowercase();
    let extra = ["bearer ", "x-api-key", "sk-", "ghp_", "xoxb-"];
    if SENSITIVE.iter().chain(&extra).any(|m| lower.contains(m)) {
        return "Server configuration error (credential details redacted)."
            .to_owned();
    }
    let mut out = trimmed.to_owned();
    if out.len() > 240 {
        out.truncate(out.floor_char_boundary(240));
    }
    out
}

fn validate_draft(
    host: &dyn ClientSurfaceHost,
    scope: &McpScope,
    mode: &McpEditorMode,
) -> Result<(String, Value), String> {
    let raw_name = match mode {
        McpEditorMode::Add => host.plugin_input_text(&scope.input_key("name")),
        McpEditorMode::Edit { name } => name.clone(),
    };
    let name = raw_name.trim().to_owned();
    if !valid_server_name(&name) {
        return Err(
            "Server name must use letters, digits, '-' or '_'.".to_owned()
        );
    }
    if matches!(mode, McpEditorMode::Add)
        && let Some(data) = scoped_data(host, scope.project())
        && (data.user_names.contains(&name)
            || data
                .servers
                .iter()
                .any(|r| r.defined == Defined::User && r.name == name))
    {
        return Err(redact_error(&format!(
            "Your file mcp.json already has a server named `{name}`: \
             edit it there, or pick another name."
        )));
    }
    let raw_entry = host.plugin_input_text(&scope.input_key("entry"));
    let parsed: Value = serde_json::from_str(&raw_entry).map_err(|e| {
        redact_error(&format!(
            "The entry is not valid JSON (line {}, column {}).",
            e.line(),
            e.column()
        ))
    })?;
    let (_, errs) =
        McpConfig::from_value(&json!({ "mcpServers": { &name: &parsed } }));
    if let Some(err) = errs.first() {
        return Err(redact_error(&err.message));
    }
    Ok((name, parsed))
}

fn open_editor(
    host: &mut dyn ClientActionHost,
    scope: &McpScope,
    mode: McpEditorMode,
    name: String,
    entry: String,
) {
    if require_scope(host, scope, false).is_none() {
        return;
    }
    let mut scoped = McpScopedEditorState::load(host, scope);
    if scoped.mode.is_some() {
        return;
    }
    let initial = digest((name.as_str(), entry.as_str()));
    scoped.reset(Some(mode), initial);
    host.set_plugin_input(scope.input_key("name"), name, false);
    host.set_plugin_input(scope.input_key("entry"), entry, true);
    scoped.store(host, scope);
}

fn save_editor(
    host: &mut dyn ClientActionHost,
    scope: &McpScope,
    ver: u64,
    kind: &str,
    token: Option<&str>,
) {
    let Some(win) = require_scope(host, scope, true) else {
        return;
    };
    let mut scoped = McpScopedEditorState::load(host, scope);
    let Some(mode) = scoped.mode.clone() else {
        return;
    };
    let ok = scoped.draft_version == ver
        && match kind {
            "mcp_editor_request_save" => {
                !matches!(scoped.phase, McpSavePhase::Saving { .. })
            }
            "mcp_editor_confirm_save" => {
                scoped.saving_window.is_none()
                    && matches!(scoped.phase, McpSavePhase::Confirming)
                    && scoped.request_token.as_deref() == token
            }
            _ => {
                scoped.saving_window.is_none()
                    && matches!(scoped.phase, McpSavePhase::Rejected { .. })
            }
        };
    if !ok {
        return;
    }
    match validate_draft(host, scope, &mode) {
        Ok((name, entry)) => {
            scoped.validation_error = None;
            if kind == "mcp_editor_request_save" {
                scoped.phase = McpSavePhase::Confirming;
                scoped.request_token = Some(host.next_request_id());
            } else {
                let req = host.next_request_id();
                let act = match mode {
                    McpEditorMode::Add => "add",
                    McpEditorMode::Edit { .. } => "edit",
                };
                scoped.request_token = None;
                scoped.saving_window = Some(win);
                scoped.phase = McpSavePhase::Saving {
                    request_id: req.clone(),
                    submitted_version: scoped.draft_version,
                };
                host.emit_plugin_act_with_request(
                    MCP_PLUGIN,
                    json!({ "act": act, "name": name, "entry": entry }),
                    Some(req),
                );
            }
        }
        Err(msg) => {
            scoped.validation_error = Some(msg);
            scoped.phase = McpSavePhase::Idle;
            scoped.request_token = None;
        }
    }
    scoped.store(host, scope);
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
        let scope = McpScope::from_project(route_project(host)?);
        let data = scoped_data(host, scope.project());
        if let Some(p) = scope.project()
            && data.is_none()
            && (host.project_row(p).is_none()
                || host.active_project_id().as_deref() != Some(p))
        {
            return None;
        }
        let conn = host.connection();
        let mut editable: Vec<String> = data
            .as_ref()
            .map_or(&[][..], |d| &d.servers)
            .iter()
            .filter(|r| {
                r.defined == Defined::Settings && valid_server_name(&r.name)
            })
            .map(|r| r.name.clone())
            .collect();
        editable.sort_unstable();
        editable.dedup();
        editable.truncate(64);

        let scoped = McpScopedEditorState::load(host, &scope);
        let name_key = scope.input_key("name");
        let entry_key = scope.input_key("entry");
        let dirty = scoped.mode.is_some()
            && digest((
                host.plugin_input_text(&name_key).as_str(),
                host.plugin_input_text(&entry_key).as_str(),
            )) != scoped.initial_digest;
        let slot = scoped
            .mode
            .is_some()
            .then(|| "native/mcp-editor-entry".to_owned());
        let mut view = strip_null_fields(json!({
            "window_id": conn.replica_id,
            "scope": scope,
            "mode": scoped.mode,
            "draft_version": scoped.draft_version,
            "dirty": dirty,
            "offline": conn.offline,
            "validation": scoped.validation_json(),
            "validation_error": scoped.validation_error,
            "phase": scoped.phase,
            "request_token": scoped.request_token,
            "native_editor_slot": slot,
            "editable_servers": editable,
            "name_input_key": name_key,
            "entry_input_key": entry_key,
        }));
        let rev = digest(&view);
        view["revision"] = Value::String(rev);
        Some(ClientSurfaceOutput::view_only(view))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        let Some(sc) = parse_scope(payload) else {
            return kind.starts_with("mcp_editor_");
        };
        match kind {
            "mcp_editor_open_add" => open_editor(
                host,
                &sc,
                McpEditorMode::Add,
                String::new(),
                String::new(),
            ),
            "mcp_editor_open_edit" => {
                if let Some(name) =
                    str_field(payload, "name").filter(|n| valid_server_name(n))
                    && let Some(data) = scoped_data(host, sc.project())
                    && let Some(val) = data
                        .servers
                        .iter()
                        .find(|r| {
                            r.defined == Defined::Settings && r.name == name
                        })
                        .and_then(|r| r.entry.as_ref())
                        .filter(|v| !v.is_null())
                    && let Ok(entry) = serde_json::to_string_pretty(val)
                {
                    let mode = McpEditorMode::Edit {
                        name: name.to_owned(),
                    };
                    open_editor(host, &sc, mode, name.to_owned(), entry);
                }
            }
            "mcp_editor_request_save"
            | "mcp_editor_confirm_save"
            | "mcp_editor_retry_save" => {
                let tok = str_field(payload, "request_token");
                if let Some(ver) = u64_field(payload, "draft_version")
                    && (kind != "mcp_editor_confirm_save" || tok.is_some())
                {
                    save_editor(host, &sc, ver, kind, tok);
                }
            }
            "mcp_editor_cancel" => {
                if require_scope(host, &sc, false).is_some() {
                    let mut scoped = McpScopedEditorState::load(host, &sc);
                    scoped.saving_window = None;
                    clear_inputs(host, &sc);
                    scoped.reset(None, String::new());
                    scoped.store(host, &sc);
                }
            }
            "mcp_editor_bump_draft" => {
                let mut scoped = McpScopedEditorState::load(host, &sc);
                if scoped.mode.is_some() {
                    scoped.draft_version =
                        scoped.draft_version.saturating_add(1);
                    scoped.clear_validation();
                    if matches!(
                        scoped.phase,
                        McpSavePhase::Rejected { .. } | McpSavePhase::Saved
                    ) {
                        scoped.phase = McpSavePhase::Idle;
                    }
                    scoped.store(host, &sc);
                }
            }
            _ => return false,
        }
        true
    }

    fn on_plugin_action_finished(
        &self,
        event: &PluginActionFinished,
        host: &mut dyn ClientActionHost,
    ) {
        if event.plugin != MCP_PLUGIN || event.request.is_empty() {
            return;
        }
        let win = host.connection().replica_id;
        let found = host.local_ui_namespace(MCP_PLUGIN).into_iter().find_map(
            |(key, val)| {
                let scope = McpScope::from_editor_key(&key)?;
                let st: McpScopedEditorState =
                    serde_json::from_value(val).ok()?;
                match &st.phase {
                    McpSavePhase::Saving { request_id, .. }
                        if request_id == &event.request =>
                    {
                        Some((key, scope, st))
                    }
                    _ => None,
                }
            },
        );
        let Some((key, scope, mut scoped)) = found else {
            return;
        };
        let submitted = match scoped.phase {
            McpSavePhase::Saving {
                submitted_version, ..
            } => submitted_version,
            _ => return,
        };
        let exact = scoped.saving_window.take().as_deref()
            == Some(win.as_str())
            && submitted == scoped.draft_version;
        if exact {
            match event.error.as_deref() {
                Some(err) => {
                    scoped.phase = McpSavePhase::Rejected {
                        message: redact_error(err),
                    };
                }
                None => {
                    clear_inputs(host, &scope);
                    scoped.mode = None;
                    scoped.phase = McpSavePhase::Saved;
                    scoped.clear_validation();
                    scoped.initial_digest.clear();
                }
            }
        } else {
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

fn action_rows(
    host: &dyn ClientSurfaceHost,
    scope: &McpScope,
    offline: bool,
) -> Vec<McpRowCaps> {
    let Some(data) = scoped_data(host, scope.project()) else {
        return Vec::new();
    };
    if data.servers.len().saturating_add(data.pending.len()) > 128 {
        return Vec::new();
    }
    let in_proj = matches!(scope, McpScope::Project { .. });
    let mut rows: Vec<McpRowCaps> = data
        .servers
        .into_iter()
        .filter(|r| valid_server_name(&r.name))
        .map(|r| {
            let inherited = in_proj && r.defined != Defined::Repo;
            let hash = (r.defined == Defined::Settings && !inherited)
                .then(|| {
                    r.entry
                        .as_ref()
                        .filter(|v| !v.is_null())
                        .map(mcp_entry_hash)
                })
                .flatten()
                .unwrap_or_default();
            let locked = r.off == Some(Off::Entry)
                || (in_proj && r.off == Some(Off::Everywhere));
            McpRowCaps {
                server_id: format!("configured/{}", r.name),
                name: r.name,
                scope: scope.clone(),
                can_remove: !offline && !hash.is_empty(),
                entry_hash: hash,
                enabled: r.enabled,
                signed_in: r.auth.as_ref().is_some_and(|a| a.signed_in),
                can_toggle: !offline && !locked,
                can_connect: !offline && r.enabled,
                can_authorize: !offline
                    && r.enabled
                    && r.state.as_deref() == Some(NEEDS_AUTH)
                    && r.auth.is_some(),
            }
        })
        .collect();
    rows.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    rows.dedup_by(|a, b| a.server_id == b.server_id);
    rows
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
        let scope = McpScope::from_project(route_project(host)?);
        let offline = host.connection().offline;
        let rows = action_rows(host, &scope, offline);
        let rows_rev = digest((&scope, offline, &rows));
        let pending = host
            .local_ui_raw(MCP_PLUGIN, &scope.removal_key())
            .and_then(|v| serde_json::from_value::<McpPendingRemoval>(v).ok())
            .filter(|p| {
                p.scope == scope
                    && is_valid_hash(&p.entry_hash)
                    && rows.iter().any(|r| {
                        r.server_id == p.server_id
                            && r.name == p.name
                            && r.entry_hash == p.entry_hash
                    })
            });
        Some(ClientSurfaceOutput::view_only(strip_null_fields(json!({
            "scope": scope,
            "revision": digest((&rows_rev, &pending)),
            "offline": offline,
            "rows": rows,
            "pending_removal": pending,
        }))))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        let Some(sc) = parse_scope(payload) else {
            return kind.starts_with("mcp_actions_");
        };
        let sid = str_field(payload, "server_id");
        let name_from_sid = sid
            .and_then(|s| s.strip_prefix("configured/"))
            .filter(|n| valid_server_name(n));
        match kind {
            "mcp_actions_arm_remove" => {
                if let Some(sid) = sid
                    && require_scope(host, &sc, true).is_some()
                {
                    let rows = action_rows(host, &sc, false);
                    if let Some(r) =
                        rows.iter().find(|r| r.server_id == sid && r.can_remove)
                        && let Ok(val) =
                            serde_json::to_value(McpPendingRemoval {
                                server_id: r.server_id.clone(),
                                name: r.name.clone(),
                                scope: sc.clone(),
                                entry_hash: r.entry_hash.clone(),
                                revision: digest((&sc, false, &rows)),
                            })
                    {
                        host.local_ui_set_raw(
                            MCP_PLUGIN,
                            &sc.removal_key(),
                            val,
                        );
                    }
                }
            }
            "mcp_actions_cancel_remove" => {
                if require_scope(host, &sc, false).is_some() {
                    host.local_ui_remove(MCP_PLUGIN, &sc.removal_key());
                }
            }
            "mcp_actions_confirm_remove" => {
                if let (Some(name), Some(hash)) = (
                    str_field(payload, "name").filter(|n| valid_server_name(n)),
                    str_field(payload, "entry_hash")
                        .filter(|h| is_valid_hash(h)),
                ) && require_scope(host, &sc, false).is_some()
                {
                    host.local_ui_remove(MCP_PLUGIN, &sc.removal_key());
                    if !host.connection().offline {
                        host.emit_plugin_act(
                            MCP_PLUGIN,
                            json!({
                                "act": "remove",
                                "name": name,
                                "expected": hash,
                            }),
                        );
                    }
                }
            }
            "mcp_actions_connect" | "mcp_actions_authorize" => {
                if let Some(name) = name_from_sid
                    && require_scope(host, &sc, true).is_some()
                {
                    let act = if kind.ends_with("authorize") {
                        "sign_in"
                    } else {
                        "reconnect"
                    };
                    host.emit_plugin_act(
                        MCP_PLUGIN,
                        json!({
                            "act": act,
                            "project": sc.project(),
                            "server": name,
                        }),
                    );
                }
            }
            "mcp_actions_toggle_enable" => {
                if let (Some(name), Some(enabled)) = (
                    name_from_sid,
                    payload.get("enabled").and_then(Value::as_bool),
                ) && require_scope(host, &sc, true).is_some()
                {
                    host.emit_plugin_act(
                        MCP_PLUGIN,
                        json!({
                            "act": "enable",
                            "project": sc.project(),
                            "name": name,
                            "enabled": enabled,
                        }),
                    );
                }
            }
            _ => return false,
        }
        true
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
    ) || SENSITIVE.iter().any(|n| lower.contains(n))
        || lower.ends_with("_key")
        || lower.ends_with("-key")
}

fn sanitize_transport(transport: &str) -> String {
    let s = transport.trim();
    let http = s
        .strip_prefix("https://")
        .map(|r| ("https://", r))
        .or_else(|| s.strip_prefix("http://").map(|r| ("http://", r)));
    if let Some((scheme, rest)) = http {
        let base = rest.split(['?', '#']).next().unwrap_or_default();
        let (auth, path) =
            base.find('/').map_or((base, ""), |i| base.split_at(i));
        let host = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
        return format!("{scheme}{host}{path}");
    }
    redact_secrets(s)
}

fn redact_secrets(input: &str) -> String {
    input
        .lines()
        .map(|line| {
            let mut skip = false;
            line.split_whitespace()
                .map(|tok| {
                    let lo = tok.to_ascii_lowercase();
                    if skip {
                        skip =
                            matches!(lo.as_str(), "bearer" | "basic" | "token");
                        return "[redacted]".to_owned();
                    }
                    if tok.starts_with("http://") || tok.starts_with("https://")
                    {
                        return sanitize_transport(tok);
                    }
                    if let Some((lhs, _)) = tok.split_once('=')
                        && is_sensitive_key(lhs.trim_start_matches('-'))
                    {
                        return format!("{lhs}=[redacted]");
                    }
                    if matches!(
                        lo.as_str(),
                        "bearer" | "basic" | "authorization:" | "x-api-key:"
                    ) || tok.strip_prefix("--").is_some_and(is_sensitive_key)
                    {
                        skip = true;
                        return tok.to_owned();
                    }
                    tok.to_owned()
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn sanitize_text(raw: &str, max: usize) -> (String, bool) {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    let redacted = redact_secrets(&cleaned);
    if redacted.len() <= max {
        (redacted, false)
    } else {
        (
            redacted[..redacted.floor_char_boundary(max)].to_owned(),
            true,
        )
    }
}

fn sanitize_value(value: &Value) -> Value {
    match value {
        Value::Object(m) => Value::Object(
            m.iter()
                .filter(|(k, _)| !is_sensitive_key(k))
                .map(|(k, v)| (k.clone(), sanitize_value(v)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(sanitize_value).collect()),
        Value::String(s) => Value::String(redact_secrets(s)),
        other => other.clone(),
    }
}

fn project_status(data: &Servers) -> Option<Value> {
    if data.servers.is_empty() && data.pending.is_empty() {
        return None;
    }
    let count = |s: &str| {
        data.servers
            .iter()
            .filter(|r| r.state.as_deref() == Some(s))
            .count()
    };
    let (conn, auth, fail) =
        (count("connected"), count(NEEDS_AUTH), count("failed"));
    let tone = if !data.pending.is_empty() || auth > 0 {
        "warn"
    } else if fail > 0 {
        "danger"
    } else {
        "quiet"
    };
    let mut parts = vec![match data.servers.len() {
        0 => "no servers".to_owned(),
        1 => "1 server".to_owned(),
        n => format!("{n} servers"),
    }];
    if data.started && !data.servers.is_empty() {
        parts.push(format!("{conn} connected"));
    }
    for (n, what) in [(auth, "sign-in"), (data.pending.len(), "approval")] {
        if n > 0 {
            let v = if n == 1 { "needs" } else { "need" };
            parts.push(format!("{n} {v} {what}"));
        }
    }
    Some(
        json!({ "owner": MCP_PLUGIN, "state": parts.join(" · "), "tone": tone }),
    )
}

fn project_inbox(project: &str, data: &Servers) -> Vec<Value> {
    let mut seen = BTreeSet::new();
    data.pending
        .iter()
        .filter(|r| !r.later && valid_server_name(&r.name) && !r.hash.is_empty())
        .filter_map(|r| {
            let id = r.item_id();
            seen.insert(id.clone()).then(|| {
                let preview = if r.entry.is_null() {
                    String::new()
                } else {
                    let s = serde_json::to_string(&sanitize_value(&r.entry))
                        .unwrap_or_default();
                    sanitize_text(&s, 240).0
                };
                json!({
                    "item_id": id,
                    "project": project,
                    "server": r.name,
                    "repo": display(&r.repo, 120),
                    "transport": display(&sanitize_transport(&r.transport), 200),
                    "entry_preview": preview,
                    "hash": r.hash,
                    "prompt": format!(
                        "The project's .heiko/mcp.json wants to start {}",
                        r.name
                    ),
                })
            })
        })
        .take(32)
        .collect()
}

fn project_card(
    card: &ToolCard,
    live_ids: &BTreeMap<String, String>,
    listed: &BTreeMap<String, (String, String, Annotations)>,
) -> Value {
    let parsed = card
        .tool
        .strip_prefix("mcp__")
        .and_then(|r| r.split_once("__"))
        .filter(|(s, t)| valid_server_name(s) && !t.is_empty());
    let meta = listed.get(&card.tool);
    let res = card.data.result.as_ref();
    let details = res.and_then(|r| r.details.as_ref());
    let dstr = |k: &str| details.and_then(|d| str_field(d, k));

    let server = parsed
        .map(|(s, _)| s)
        .or_else(|| meta.map(|m| m.0.as_str()))
        .or_else(|| dstr("server"))
        .unwrap_or_default()
        .to_owned();
    let tool = meta
        .filter(|m| m.0 == server && !m.1.is_empty())
        .map(|m| m.1.as_str())
        .or_else(|| {
            dstr("tool").filter(|_| dstr("server").is_none_or(|s| s == server))
        })
        .or_else(|| parsed.map(|(_, t)| t))
        .unwrap_or(&card.tool)
        .to_owned();
    let server_id = live_ids.get(&server).cloned().unwrap_or_else(|| {
        let s = if server.is_empty() {
            "unknown"
        } else {
            &server
        };
        format!("withdrawn/{s}")
    });
    let subject = match (server.is_empty(), tool.is_empty()) {
        (false, false) => format!("{server} · {tool}"),
        (false, true) => server.clone(),
        (true, false) => tool.clone(),
        (true, true) => card.tool.clone(),
    };
    let ann: Annotations = details
        .and_then(|d| d.get("annotations"))
        .filter(|v| v.is_object())
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .or_else(|| meta.filter(|m| m.0 == server).map(|m| m.2))
        .unwrap_or_default();
    let hints: Vec<Value> = [
        (ann.read_only, "read-only", "good"),
        (ann.destructive, "destructive", "bad"),
        (ann.idempotent, "idempotent", "neutral"),
        (ann.open_world, "open world", "neutral"),
    ]
    .into_iter()
    .filter(|(f, _, _)| *f == Some(true))
    .map(|(_, label, tone)| json!({ "label": label, "tone": tone }))
    .collect();

    let failed = res.filter(|r| r.error).map(|r| {
        sanitize_text(r.text.lines().next().unwrap_or_default(), 240).0
    });
    let kind_or =
        |ok: &'static str| if failed.is_some() { "error" } else { ok };
    let structured =
        details.and_then(|d| d.get("structuredContent")).map(|v| {
            serde_json::to_string_pretty(&sanitize_value(v)).unwrap_or_default()
        });

    let (body_kind, preview, pairs, truncated) = if let Some(t) = structured {
        let (safe, trunc) = sanitize_text(&t, 1024);
        (kind_or("structured"), safe, Vec::new(), trunc)
    } else if let Some(r) = res.filter(|r| !r.text.is_empty()) {
        let (safe, trunc) = sanitize_text(&r.text, 1024);
        (
            if r.error { "error" } else { "text" },
            safe,
            Vec::new(),
            trunc,
        )
    } else if res.is_none()
        && let Some(p) = card.data.partial.as_deref().filter(|s| !s.is_empty())
    {
        let (safe, trunc) = sanitize_text(p, 1024);
        ("partial", safe, Vec::new(), trunc)
    } else if let Some(obj) = card.data.args.as_object() {
        let (mut pairs, mut trunc) = (Vec::new(), false);
        for (k, v) in obj.iter().filter(|(k, _)| !is_sensitive_key(k)) {
            if pairs.len() >= 16 {
                trunc = true;
                break;
            }
            let raw = match sanitize_value(v) {
                Value::String(s) => s,
                other => other.to_string(),
            };
            let (val, vt) = sanitize_text(&raw, 160);
            trunc |= vt;
            pairs.push(json!({ "key": display(k, 80), "value": val }));
        }
        (kind_or("args"), String::new(), pairs, trunc)
    } else {
        (kind_or("args"), String::new(), Vec::new(), false)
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
        let active = host.active_project_id();
        let project = run
            .as_ref()
            .map(|r| r.project.as_str())
            .or(active.as_deref())
            .filter(|pid| host.project_row(pid).is_some())
            .map(str::to_owned);
        let pdata = project.as_deref().and_then(|pid| {
            host.project_plugin_data::<Servers>(pid, MCP_PLUGIN)
        });
        let eff = pdata.clone().or_else(|| host.plugin_data(MCP_PLUGIN));

        let sidebar = project.as_ref().map(|pid| {
            json!({
                "project": pid,
                "label": "MCP servers",
                "target_page": MCP_SERVERS_PAGE,
            })
        });
        let status = eff.as_ref().and_then(project_status);
        let inbox = project
            .as_deref()
            .zip(pdata.as_ref())
            .map_or_else(Vec::new, |(pid, d)| project_inbox(pid, d));

        let (mut live_ids, mut listed) = (BTreeMap::new(), BTreeMap::new());
        if let Some(data) = &eff {
            for r in data.servers.iter().filter(|r| valid_server_name(&r.name))
            {
                live_ids
                    .insert(r.name.clone(), format!("configured/{}", r.name));
                for t in &r.tools {
                    if let Some(full) = &t.name {
                        listed.insert(
                            full.clone(),
                            (r.name.clone(), t.tool.clone(), t.annotations),
                        );
                    }
                }
            }
        }

        let mut seen = BTreeSet::new();
        let cards: Vec<Value> = run
            .as_ref()
            .map_or(&[][..], |r| &r.tool_cards)
            .iter()
            .filter(|c| {
                c.tool.starts_with("mcp__") && seen.insert(c.call_id.clone())
            })
            .take(64)
            .map(|c| project_card(c, &live_ids, &listed))
            .collect();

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
        if host.is_plugin_disabled(MCP_PLUGIN) {
            return kind.starts_with("mcp_contributions_");
        }
        match kind {
            "mcp_contributions_open_servers" => {
                if let Some(p) = str_field(payload, "project")
                    .filter(|p| !p.is_empty() && host.project_row(p).is_some())
                {
                    host.navigate_plugin(
                        MCP_PLUGIN,
                        MCP_SERVERS_PAGE,
                        BTreeMap::from([("project".to_owned(), p.to_owned())]),
                    );
                }
            }
            "mcp_contributions_approve_pending"
            | "mcp_contributions_defer_pending" => {
                let act = if kind.ends_with("approve_pending") {
                    "approve"
                } else {
                    "later"
                };
                if !host.connection().offline
                    && let (Some(project), Some(server), Some(hash)) = (
                        str_field(payload, "project").filter(|s| !s.is_empty()),
                        str_field(payload, "server")
                            .filter(|s| valid_server_name(s)),
                        str_field(payload, "hash").filter(|s| !s.is_empty()),
                    )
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
            }
            "mcp_contributions_reconnect_server"
            | "mcp_contributions_sign_in_server" => {
                let act = if kind.ends_with("sign_in_server") {
                    "sign_in"
                } else {
                    "reconnect"
                };
                let proj = match payload.get("project") {
                    None | Some(Value::Null) => Some(None),
                    Some(Value::String(s)) => Some(Some(s.as_str())),
                    _ => None,
                };
                if !host.connection().offline
                    && let (Some(project), Some(server)) = (
                        proj,
                        str_field(payload, "server")
                            .filter(|s| valid_server_name(s)),
                    )
                {
                    host.emit_plugin_act(
                        MCP_PLUGIN,
                        json!({
                            "act": act,
                            "project": project,
                            "server": server,
                        }),
                    );
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_sanitization_strips_env_headers_tokens_and_url_credentials() {
        let secret = "mcp-ui-env-secret-canary-77301";
        let header = "tok-ui-header-canary-66209";

        let http = sanitize_transport(&format!(
            "https://alice:{secret}@mcp.example.invalid/sse?api_key={secret}#frag"
        ));
        assert_eq!(http, "https://mcp.example.invalid/sse");
        assert!(!http.contains(secret));

        let stdio = sanitize_transport(&format!(
            "npx -y @example/docs --token={secret}"
        ));
        assert_eq!(stdio, "npx -y @example/docs --token=[redacted]");
        assert!(!stdio.contains(secret));

        let (late_text, _) =
            sanitize_text(&format!("late response token={secret}"), 1024);
        assert_eq!(late_text, "late response token=[redacted]");
        assert!(!late_text.contains(secret));

        let (auth_err, _) = sanitize_text(
            &format!("permission denied Authorization: Bearer {header}"),
            1024,
        );
        assert!(!auth_err.contains(header));

        let sanitized = sanitize_value(&json!({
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

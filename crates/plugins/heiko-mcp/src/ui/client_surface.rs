//! Plugin-owned `ClientSurface`s for `heiko-mcp` (`mcp_editor`, `mcp_actions`,
//! and `mcp_contributions`, ADR 0089).

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_plugin::client_surface::{
    ActionResult,
    ClientActionHost,
    ClientSurface,
    ClientSurfaceExt,
    ClientSurfaceHost,
    ClientSurfaceOutput,
    InputKind,
    InputSlot,
    OperationId,
    SurfaceRoute,
    ToolCard,
    canonical_digest as digest,
    display_capped as display,
    plugin_input_key,
    valid_server_name,
};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{Act, Servers};
use crate::{
    NAME as MCP_PLUGIN,
    config::{Off, Origin, entry_hash},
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

const EDITOR: &str = "editor";

fn lossy_opt<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

fn some_value<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

#[derive(Default, Deserialize)]
struct EditorDispatchPayload {
    #[serde(default, deserialize_with = "lossy_opt")]
    request_token: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    name: Option<String>,
}

#[derive(Serialize)]
struct RemovingView {
    name: String,
    token: String,
}

#[derive(Serialize)]
struct ServerRowView {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    enabled: bool,
    can_toggle: bool,
    editable: bool,
    shared: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<String>,
    signed_in: bool,
    needs_auth: bool,
    origin: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    tools: usize,
    resources: usize,
    prompts: usize,
}

#[derive(Serialize)]
#[serde(untagged)]
enum EditorViewState {
    Open {
        mode: Mode,
        phase: Phase,
    },
    Removing {
        removing: RemovingView,
    },
    List {
        saved: bool,
        rows: Vec<ServerRowView>,
        errors: Vec<String>,
    },
}

#[derive(Serialize)]
struct EditorViewBody {
    offline: bool,
    #[serde(flatten)]
    state: EditorViewState,
}

#[derive(Serialize)]
struct EditorView {
    #[serde(flatten)]
    body: EditorViewBody,
    revision: String,
}

#[derive(Serialize)]
struct ServerStatusView {
    owner: &'static str,
    state: String,
    tone: &'static str,
}

#[derive(Default, Deserialize)]
struct McpCardDetails {
    #[serde(default, deserialize_with = "lossy_opt")]
    server: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    tool: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    annotations: Option<Annotations>,
    #[serde(
        default,
        rename = "structuredContent",
        deserialize_with = "some_value"
    )]
    structured_content: Option<Value>,
}

#[derive(Serialize)]
struct CardHintView {
    label: &'static str,
    tone: &'static str,
}

#[derive(Serialize)]
struct ArgPairView {
    key: String,
    value: String,
}

#[derive(Serialize)]
struct McpToolCardView {
    call_id: String,
    server_id: String,
    server: String,
    tool: String,
    subject: String,
    hints: Vec<CardHintView>,
    body_kind: &'static str,
    preview: String,
    pairs: Vec<ArgPairView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
    truncated: bool,
}

#[derive(Serialize)]
struct SidebarEntryView {
    label: &'static str,
    target_page: &'static str,
}

#[derive(Serialize)]
struct ContributionsView {
    revision: String,
    sidebar: SidebarEntryView,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<ServerStatusView>,
    cards: Vec<McpToolCardView>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Mode {
    Add,
    Edit { name: String, expected: String },
}

#[derive(Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Phase {
    #[default]
    Draft,
    Invalid {
        message: String,
    },
    Confirming {
        token: String,
        digest: String,
    },
    Saving {
        request: OperationId,
        window: String,
    },
    Rejected {
        message: String,
        digest: String,
    },
}

#[derive(Default, Serialize, Deserialize)]
enum Editor {
    #[default]
    Closed,
    Saved,
    Open {
        mode: Mode,
        phase: Phase,
    },
    Removing {
        name: String,
        expected: String,
        token: String,
    },
}

fn settings_page(host: &dyn ClientSurfaceHost) -> Option<Servers> {
    let SurfaceRoute::Plugin {
        plugin,
        page,
        params,
    } = host.route()
    else {
        return None;
    };
    if plugin != MCP_PLUGIN
        || page != MCP_SERVERS_PAGE
        || host.plugin_scope_denied(MCP_PLUGIN)
        || (host.manage_available()
            && params.get("manage").is_some_and(|v| v == "true"))
    {
        return None;
    }
    host.plugin_data(MCP_PLUGIN)
}

fn input(field: &str) -> String {
    plugin_input_key(MCP_PLUGIN, &format!("mcp-{field}"), true)
}

fn clear(host: &mut dyn ClientActionHost) {
    for key in ["name", "entry"] {
        host.remove_plugin_input(&input(key));
    }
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

impl Mode {
    /// Read drafts only at the boundary. Confirmation binds to exactly
    /// this parsed action, including the previous entry for an edit.
    fn parse(
        &self,
        host: &dyn ClientSurfaceHost,
        data: &Servers,
    ) -> Result<Act, String> {
        let raw = host.plugin_input_text(&input("entry"));
        let entry: Value = serde_json::from_str(&raw).map_err(|e| {
            format!(
                "The entry is not valid JSON (line {}, column {}).",
                e.line(),
                e.column()
            )
        })?;
        match self {
            Self::Add => {
                let name =
                    host.plugin_input_text(&input("name")).trim().to_owned();
                if data.user_names.contains(&name)
                    || data.servers.iter().any(|row| row.name == name)
                {
                    return Err("This server name is already in use.".into());
                }
                super::server_entry(&name, &entry)?;
                Ok(Act::Add { name, entry })
            }
            Self::Edit { name, expected } => {
                super::server_entry(name, &entry)?;
                Ok(Act::Edit {
                    name: name.clone(),
                    expected: expected.clone(),
                    entry,
                })
            }
        }
    }
}

impl Phase {
    fn submit(
        &mut self,
        host: &mut dyn ClientActionHost,
        kind: &str,
        payload: &EditorDispatchPayload,
        act: Act,
    ) {
        let hash = digest(&act);
        match (&*self, kind) {
            (Self::Draft | Self::Invalid { .. }, "mcp_editor_request_save") => {
                *self = Self::Confirming {
                    token: OperationId::new().to_string(),
                    digest: hash,
                };
                return;
            }
            (Self::Confirming { token, digest }, "mcp_editor_confirm_save")
                if payload.request_token.as_deref() == Some(token.as_str())
                    && hash == *digest => {}
            (Self::Rejected { digest, .. }, "mcp_editor_retry_save")
                if hash == *digest => {}
            _ => return,
        }
        let Ok(value) = serde_json::to_value(&act) else {
            return;
        };
        let request = OperationId::new();
        *self = Self::Saving {
            request,
            window: host.connection().replica_id,
        };
        host.emit_plugin_act_with_request(MCP_PLUGIN, value, Some(request));
    }
}

impl Editor {
    fn dispatch(
        &mut self,
        host: &mut dyn ClientActionHost,
        kind: &str,
        payload: &EditorDispatchPayload,
        data: &Servers,
    ) {
        if kind == "mcp_editor_cancel" {
            clear(host);
            *self = Self::Closed;
            return;
        }
        let online = !host.connection().offline;
        if let Self::Open { mode, phase } = self {
            match kind {
                "mcp_editor_bump_draft" => *phase = Phase::Draft,
                "mcp_editor_request_save"
                | "mcp_editor_confirm_save"
                | "mcp_editor_retry_save"
                    if online && !matches!(phase, Phase::Saving { .. }) =>
                {
                    match mode.parse(host, data) {
                        Ok(act) => phase.submit(host, kind, payload, act),
                        Err(message) => {
                            *phase = Phase::Invalid {
                                message: redact_error(&message),
                            }
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if let Self::Removing {
            name,
            expected,
            token,
        } = self
        {
            if online
                && kind == "mcp_editor_remove"
                && payload.request_token.as_deref() == Some(token.as_str())
            {
                let act = Act::Remove {
                    name: name.clone(),
                    expected: expected.clone(),
                };
                if let Ok(value) = serde_json::to_value(&act) {
                    host.emit_plugin_act(MCP_PLUGIN, value);
                }
                *self = Self::Closed;
            }
            return;
        }
        if kind == "mcp_editor_open_add" {
            clear(host);
            *self = Self::Open {
                mode: Mode::Add,
                phase: Phase::Draft,
            };
            return;
        }
        let Some(row) = data
            .servers
            .iter()
            .find(|r| Some(r.name.as_str()) == payload.name.as_deref())
        else {
            return;
        };
        let name = row.name.clone();
        if let Some(entry) = &row.entry
            && row.defined == Origin::Settings
        {
            let expected = entry_hash(entry);
            if kind == "mcp_editor_open_edit" {
                let Ok(text) = serde_json::to_string_pretty(entry) else {
                    return;
                };
                host.set_plugin_input(input("entry"), text, true);
                *self = Self::Open {
                    mode: Mode::Edit { name, expected },
                    phase: Phase::Draft,
                };
                return;
            }
            if online && kind == "mcp_editor_arm_remove" {
                *self = Self::Removing {
                    name,
                    expected,
                    token: OperationId::new().to_string(),
                };
                return;
            }
        }
        if !online {
            return;
        }
        let act = match kind {
            "mcp_editor_toggle" if row.off != Some(Off::Entry) => Act::Enable {
                name,
                enabled: !row.enabled,
            },
            "mcp_editor_connect" if row.enabled && row.shared => {
                Act::Reconnect { server: Some(name) }
            }
            "mcp_editor_sign_in" if row.enabled && row.auth.is_some() => {
                Act::SignIn { server: name }
            }
            "mcp_editor_sign_out"
                if row.auth.as_ref().is_some_and(|a| a.signed_in) =>
            {
                Act::SignOut { server: name }
            }
            _ => return,
        };
        if let Ok(value) = serde_json::to_value(&act) {
            host.emit_plugin_act(MCP_PLUGIN, value);
        }
    }
}

pub struct McpEditorSurface;

impl ClientSurface for McpEditorSurface {
    fn key(&self) -> &'static str {
        "mcp_editor"
    }
    fn dedicated_plugin_route(&self) -> bool {
        true
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let data = settings_page(host)?;
        let mut inputs = Vec::new();
        let state = match host.local_ui::<Editor>(MCP_PLUGIN, EDITOR) {
            Editor::Open { mode, phase } => {
                let on_change = Some("mcp_editor_bump_draft");
                if matches!(mode, Mode::Add) {
                    inputs.push(
                        InputSlot {
                            field_key: input("name"),
                            dom_key: "mcp-editor-name".into(),
                            label: "Server name".into(),
                            placeholder: "Server name".into(),
                            kind: InputKind::Line(String::new()),
                            on_change,
                            on_submit: None,
                        }
                        .mount(),
                    );
                }
                inputs.push(
                    InputSlot {
                        field_key: input("entry"),
                        dom_key: "mcp-editor-entry".into(),
                        label: "Server configuration".into(),
                        placeholder: "{\"url\": \"https://...\"}".into(),
                        kind: InputKind::Secret,
                        on_change,
                        on_submit: None,
                    }
                    .mount(),
                );
                EditorViewState::Open { mode, phase }
            }
            Editor::Removing { name, token, .. } => EditorViewState::Removing {
                removing: RemovingView { name, token },
            },
            state => {
                let rows = data
                    .servers
                    .iter()
                    .map(|r| ServerRowView {
                        name: r.name.clone(),
                        description: r.description.clone(),
                        enabled: r.enabled,
                        can_toggle: r.off != Some(Off::Entry),
                        editable: r.defined == Origin::Settings
                            && r.entry.is_some(),
                        shared: r.shared,
                        status: r.state.clone(),
                        signed_in: r.auth.as_ref().is_some_and(|a| a.signed_in),
                        needs_auth: r.state.as_deref() == Some(NEEDS_AUTH)
                            && r.auth.is_some(),
                        origin: r.defined.to_string(),
                        error: r.error.as_deref().map(redact_error),
                        tools: r.tools.len(),
                        resources: r.resources.len(),
                        prompts: r.prompts.len(),
                    })
                    .collect();
                let errors =
                    data.errors.iter().map(|e| redact_error(e)).collect();
                EditorViewState::List {
                    saved: matches!(state, Editor::Saved),
                    rows,
                    errors,
                }
            }
        };
        let body = EditorViewBody {
            offline: host.connection().offline,
            state,
        };
        let revision = digest(&body);
        let value = serde_json::to_value(EditorView { body, revision }).ok()?;
        Some(ClientSurfaceOutput::with_slots(value, inputs))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if !kind.starts_with("mcp_editor_") {
            return false;
        }
        if let Some(data) = settings_page(host) {
            let parsed: EditorDispatchPayload =
                serde_json::from_value(payload.clone()).unwrap_or_default();
            let mut editor: Editor = host.local_ui(MCP_PLUGIN, EDITOR);
            editor.dispatch(host, kind, &parsed, &data);
            host.save_local_ui(MCP_PLUGIN, EDITOR, &editor);
        }
        true
    }

    fn on_plugin_action_finished(
        &self,
        event: &ActionResult<'_>,
        host: &mut dyn ClientActionHost,
    ) {
        if event.plugin != MCP_PLUGIN {
            return;
        }
        let Editor::Open {
            mode,
            phase: Phase::Saving { request, window },
        } = host.local_ui(MCP_PLUGIN, EDITOR)
        else {
            return;
        };
        if request != event.request || window != host.connection().replica_id {
            return;
        }
        let next = match event.error() {
            Some(message) => {
                let data =
                    host.plugin_data::<Servers>(MCP_PLUGIN).unwrap_or_default();
                let phase = match mode.parse(host, &data) {
                    Ok(act) => Phase::Rejected {
                        message: redact_error(message),
                        digest: digest(act),
                    },
                    Err(message) => Phase::Invalid {
                        message: redact_error(&message),
                    },
                };
                Editor::Open { mode, phase }
            }
            None => {
                clear(host);
                Editor::Saved
            }
        };
        host.save_local_ui(MCP_PLUGIN, EDITOR, &next);
    }
}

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

fn server_status(data: &Servers) -> Option<ServerStatusView> {
    if data.servers.is_empty() {
        return None;
    }
    let tone = if data.needs_sign_in() > 0 {
        "warn"
    } else if data.failed() > 0 {
        "danger"
    } else {
        "quiet"
    };
    Some(ServerStatusView {
        owner: MCP_PLUGIN,
        state: data.summary(),
        tone,
    })
}

fn project_card(
    card: &ToolCard,
    live_ids: &BTreeMap<String, String>,
    listed: &BTreeMap<String, (String, String, Annotations)>,
) -> McpToolCardView {
    let parsed = card
        .tool
        .strip_prefix("mcp__")
        .and_then(|r| r.split_once("__"))
        .filter(|(s, t)| valid_server_name(s) && !t.is_empty());
    let meta = listed.get(&card.tool);
    let res = card.data.result.as_ref();
    let details: McpCardDetails = res
        .and_then(|r| r.details.as_ref())
        .and_then(|d| serde_json::from_value(d.clone()).ok())
        .unwrap_or_default();

    let server = parsed
        .map(|(s, _)| s)
        .or_else(|| meta.map(|m| m.0.as_str()))
        .or(details.server.as_deref())
        .unwrap_or_default()
        .to_owned();
    let tool = meta
        .filter(|m| m.0 == server && !m.1.is_empty())
        .map(|m| m.1.as_str())
        .or_else(|| {
            details.tool.as_deref().filter(|_| {
                details.server.as_deref().is_none_or(|s| s == server)
            })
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
        .annotations
        .or_else(|| meta.filter(|m| m.0 == server).map(|m| m.2))
        .unwrap_or_default();
    let hints: Vec<CardHintView> = [
        (ann.read_only, "read-only", "good"),
        (ann.destructive, "destructive", "bad"),
        (ann.idempotent, "idempotent", "neutral"),
        (ann.open_world, "open world", "neutral"),
    ]
    .into_iter()
    .filter(|(f, _, _)| *f == Some(true))
    .map(|(_, label, tone)| CardHintView { label, tone })
    .collect();

    let failed = res.filter(|r| r.error).map(|r| {
        sanitize_text(r.text.lines().next().unwrap_or_default(), 240).0
    });
    let kind_or =
        |ok: &'static str| if failed.is_some() { "error" } else { ok };
    let structured = details.structured_content.as_ref().map(|v| {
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
            pairs.push(ArgPairView {
                key: display(k, 80),
                value: val,
            });
        }
        (kind_or("args"), String::new(), pairs, trunc)
    } else {
        (kind_or("args"), String::new(), Vec::new(), false)
    };

    McpToolCardView {
        call_id: card.call_id.clone(),
        server_id,
        server,
        tool,
        subject,
        hints,
        body_kind,
        preview,
        pairs,
        failed,
        truncated,
    }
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
        let run = host.selected_run();
        let eff = host.plugin_data::<Servers>(MCP_PLUGIN);
        let sidebar = SidebarEntryView {
            label: "MCP servers",
            target_page: MCP_SERVERS_PAGE,
        };
        let status = eff.as_ref().and_then(server_status);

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
        let cards: Vec<McpToolCardView> = run
            .as_ref()
            .map_or(&[][..], |r| &r.tool_cards)
            .iter()
            .filter(|c| {
                c.tool.starts_with("mcp__") && seen.insert(c.call_id.clone())
            })
            .take(64)
            .map(|c| project_card(c, &live_ids, &listed))
            .collect();

        let revision = digest((&sidebar, &status, &cards));
        let value = serde_json::to_value(ContributionsView {
            revision,
            sidebar,
            status,
            cards,
        })
        .ok()?;
        Some(ClientSurfaceOutput::view_only(value))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        let _ = payload;
        if kind != "mcp_contributions_open_servers" {
            return false;
        }
        if !host.plugin_scope_denied(MCP_PLUGIN) {
            host.navigate_plugin(MCP_PLUGIN, MCP_SERVERS_PAGE, BTreeMap::new());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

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

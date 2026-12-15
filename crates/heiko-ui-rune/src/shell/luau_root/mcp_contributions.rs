//! Bounded host projection and identity-verified dispatch for `heiko-mcp`
//! contributions (issue #373): sidebar entry, run status line, contributed
//! Inbox approval rows, and MCP tool cards.
//!
//! Projects from `heiko-mcp` catalog/project payloads and run tool calls
//! without coupling `heiko-ui-rune` directly to the `heiko-mcp` crate. Strips
//! secrets, env values, auth headers, and raw private config from all
//! projected fields, and re-validates live server/pending identity on `apply`.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{
    contract::valid_server_name,
    mcp_contributions::{
        Action,
        Binding,
        BodyKind,
        HintStamp,
        HintTone,
        KeyValue,
        MAX_CARDS,
        MAX_ENTRY_PREVIEW_BYTES,
        MAX_PAIR_VALUE_BYTES,
        MAX_PAIRS,
        MAX_PENDING,
        MAX_PREVIEW_BYTES,
        PLUGIN_OWNER,
        PendingApproval,
        SidebarEntry,
        StatusLine,
        StatusTone,
        TARGET_SERVERS_PAGE,
        ToolCard,
        View,
        is_sensitive_key,
        sanitize_entry_preview,
        sanitize_text,
        sanitize_transport,
        sanitize_value,
    },
};
use heiko_ui_plugin::wire_dto::mcp::parse_mcp_tool_name;
use heiko_ui_state::{
    client_workspace::SelectedRun,
    route::Route,
    view::{Item, RunView, ToolCard as StateToolCard},
    workspace::headless::HeadlessWorkspace,
};
use serde_json::{Value, json};

use super::{
    canonical_digest as digest,
    display_capped as display,
    plugin_helpers::emit_plugin_act,
};
use crate::RuneShellState;

const NEEDS_AUTH: &str = "needs-auth";

/// Host-side live server capability record used to re-validate server actions
/// on `apply`. Never serialized into [`View`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct LiveServerMeta {
    server_id: String,
    project: Option<String>,
    enabled: bool,
    needs_sign_in: bool,
}

#[derive(Clone, Debug, Default)]
struct ListedToolMeta {
    server: String,
    tool: String,
    annotations: Value,
}

#[derive(PartialEq)]
pub(super) struct McpContributions {
    pub(super) view: View,
    servers: BTreeMap<String, LiveServerMeta>,
}

fn summary_with_sign_in(
    servers: usize,
    connected: Option<usize>,
    sign_in: usize,
    pending: usize,
) -> String {
    let mut parts = vec![match servers {
        0 => "no servers".to_owned(),
        1 => "1 server".to_owned(),
        n => format!("{n} servers"),
    }];
    if let Some(connected) = connected.filter(|_| servers > 0) {
        parts.push(format!("{connected} connected"));
    }
    match sign_in {
        0 => {}
        1 => parts.push("1 needs sign-in".to_owned()),
        n => parts.push(format!("{n} need sign-in")),
    }
    match pending {
        0 => {}
        1 => parts.push("1 needs approval".to_owned()),
        n => parts.push(format!("{n} need approval")),
    }
    parts.join(" · ")
}

fn project_status(raw: &Value) -> Option<StatusLine> {
    let servers = raw["servers"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let pending = raw["pending"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if servers.is_empty() && pending.is_empty() {
        return None;
    }
    let started = raw["started"].as_bool().unwrap_or(false);
    let count_state = |state: &str| {
        servers
            .iter()
            .filter(|row| row["state"].as_str() == Some(state))
            .count()
    };
    let connected = count_state("connected");
    let needs_sign_in = count_state(NEEDS_AUTH);
    let failed = count_state("failed");

    let tone = if !pending.is_empty() || needs_sign_in > 0 {
        StatusTone::Warn
    } else if failed > 0 {
        StatusTone::Danger
    } else {
        StatusTone::Quiet
    };

    Some(StatusLine {
        owner: PLUGIN_OWNER.to_owned(),
        state: summary_with_sign_in(
            servers.len(),
            started.then_some(connected),
            needs_sign_in,
            pending.len(),
        ),
        tone,
    })
}

fn project_inbox(project: &str, raw: &Value) -> Vec<PendingApproval> {
    let Some(pending) = raw["pending"].as_array() else {
        return Vec::new();
    };
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for row in pending {
        if items.len() >= MAX_PENDING {
            break;
        }
        if row["later"].as_bool() == Some(true) {
            continue;
        }
        let Some(server) =
            row["name"].as_str().filter(|n| valid_server_name(n))
        else {
            continue;
        };
        let Some(hash) = row["hash"].as_str().filter(|h| !h.is_empty()) else {
            continue;
        };
        let item_id = format!("server:{server}:{hash}");
        if !seen.insert(item_id.clone()) {
            continue;
        }
        let repo = display(row["repo"].as_str().unwrap_or_default(), 120);
        let transport = display(
            &sanitize_transport(row["transport"].as_str().unwrap_or_default()),
            200,
        );
        let (entry_preview, _) = sanitize_entry_preview(
            row.get("entry").unwrap_or(&Value::Null),
            MAX_ENTRY_PREVIEW_BYTES,
        );
        items.push(PendingApproval {
            item_id,
            project: project.to_owned(),
            server: server.to_owned(),
            repo,
            transport,
            entry_preview,
            hash: hash.to_owned(),
            prompt: format!(
                "The project's .heiko/mcp.json wants to start {server}"
            ),
        });
    }
    items
}

fn collect_live_servers(
    raw: &Value,
    project: Option<&str>,
) -> (
    BTreeMap<String, LiveServerMeta>,
    BTreeMap<String, ListedToolMeta>,
) {
    let mut live = BTreeMap::new();
    let mut tools = BTreeMap::new();
    let Some(servers) = raw["servers"].as_array() else {
        return (live, tools);
    };
    for row in servers {
        let Some(name) = row["name"].as_str().filter(|n| valid_server_name(n))
        else {
            continue;
        };
        let enabled = row["enabled"].as_bool() == Some(true);
        let needs_sign_in = row["state"].as_str() == Some(NEEDS_AUTH)
            && row.get("auth").is_some_and(|v| !v.is_null());
        live.insert(
            name.to_owned(),
            LiveServerMeta {
                server_id: format!("configured/{name}"),
                project: project.map(str::to_owned),
                enabled,
                needs_sign_in,
            },
        );
        if let Some(tool_rows) = row["tools"].as_array() {
            for tool_row in tool_rows {
                let Some(full_name) = tool_row["name"].as_str() else {
                    continue;
                };
                let short_tool =
                    tool_row["tool"].as_str().unwrap_or_default().to_owned();
                let annotations =
                    tool_row.get("annotations").cloned().unwrap_or(Value::Null);
                tools.insert(
                    full_name.to_owned(),
                    ListedToolMeta {
                        server: name.to_owned(),
                        tool: short_tool,
                        annotations,
                    },
                );
            }
        }
    }
    (live, tools)
}

fn extract_hints(annotations: &Value) -> Vec<HintStamp> {
    [
        ("readOnlyHint", "read-only", HintTone::Good),
        ("destructiveHint", "destructive", HintTone::Bad),
        ("idempotentHint", "idempotent", HintTone::Neutral),
        ("openWorldHint", "open world", HintTone::Neutral),
    ]
    .into_iter()
    .filter(|(key, _, _)| annotations[*key].as_bool() == Some(true))
    .map(|(_, label, tone)| HintStamp {
        label: label.to_owned(),
        tone,
    })
    .collect()
}

fn project_tool_card(
    card: &StateToolCard,
    live_servers: &BTreeMap<String, LiveServerMeta>,
    listed_tools: &BTreeMap<String, ListedToolMeta>,
) -> ToolCard {
    let parsed = parse_mcp_tool_name(&card.tool);
    let listed = listed_tools.get(&card.tool);
    let result = card.data.result.as_ref();
    let details = result.and_then(|r| r.details.as_ref());

    let detail_str = |key: &str| {
        details
            .and_then(|d| d.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };

    // Pin server identity to the tool call's own `mcp__<server>__<tool>`
    // namespace first so a withdrawn server or late/mismatched response can
    // never transfer ownership onto a replacement server.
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

    let server_id = live_servers
        .get(&server)
        .map(|meta| meta.server_id.clone())
        .unwrap_or_else(|| {
            if server.is_empty() {
                "withdrawn/unknown".to_owned()
            } else {
                format!("withdrawn/{server}")
            }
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
    let hints = extract_hints(annotations);

    let failed = result.filter(|r| r.error).map(|r| {
        let first_line = r.text.lines().next().unwrap_or_default();
        let (safe, _) = sanitize_text(first_line, 240);
        safe
    });

    let structured = details
        .and_then(|d| d.get("structuredContent"))
        .map(sanitize_value)
        .map(|safe| serde_json::to_string_pretty(&safe).unwrap_or_default());

    let (body_kind, preview, pairs, truncated) = if let Some(structured_text) =
        structured
    {
        let (safe, trunc) = sanitize_text(&structured_text, MAX_PREVIEW_BYTES);
        let kind = if failed.is_some() {
            BodyKind::Error
        } else {
            BodyKind::Structured
        };
        (kind, safe, Vec::new(), trunc)
    } else if let Some(res) = result.filter(|r| !r.text.is_empty()) {
        let (safe, trunc) = sanitize_text(&res.text, MAX_PREVIEW_BYTES);
        let kind = if res.error {
            BodyKind::Error
        } else {
            BodyKind::Text
        };
        (kind, safe, Vec::new(), trunc)
    } else if result.is_none()
        && let Some(partial) = card.data.partial.as_deref()
        && !partial.is_empty()
    {
        let (safe, trunc) = sanitize_text(partial, MAX_PREVIEW_BYTES);
        (BodyKind::Partial, safe, Vec::new(), trunc)
    } else if let Some(obj) = card.data.args.as_object() {
        let mut pairs = Vec::new();
        let mut truncated = false;
        for (k, v) in obj {
            if is_sensitive_key(k) {
                continue;
            }
            if pairs.len() >= MAX_PAIRS {
                truncated = true;
                break;
            }
            let safe_v = sanitize_value(v);
            let raw_str = match &safe_v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let (val, val_trunc) =
                sanitize_text(&raw_str, MAX_PAIR_VALUE_BYTES);
            if val_trunc {
                truncated = true;
            }
            pairs.push(KeyValue {
                key: display(k, 80),
                value: val,
            });
        }
        let kind = if failed.is_some() {
            BodyKind::Error
        } else {
            BodyKind::Args
        };
        (kind, String::new(), pairs, truncated)
    } else if failed.is_some() {
        (BodyKind::Error, String::new(), Vec::new(), false)
    } else {
        (BodyKind::Args, String::new(), Vec::new(), false)
    };

    ToolCard {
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

fn project_cards(
    run: &RunView,
    live_servers: &BTreeMap<String, LiveServerMeta>,
    listed_tools: &BTreeMap<String, ListedToolMeta>,
) -> Vec<ToolCard> {
    let mut cards = Vec::new();
    let mut seen_calls = BTreeSet::new();
    for item in &run.items {
        if cards.len() >= MAX_CARDS {
            break;
        }
        let Item::Tool(card) = item else {
            continue;
        };
        if !card.tool.starts_with("mcp__") {
            continue;
        }
        if !seen_calls.insert(card.call_id.clone()) {
            continue;
        }
        cards.push(project_tool_card(card, live_servers, listed_tools));
    }
    cards
}

impl McpContributions {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        selected: &SelectedRun<'_>,
    ) -> Option<Self> {
        if state
            .plugins
            .iter()
            .any(|plugin| plugin.name == PLUGIN_OWNER && !plugin.enabled)
        {
            return None;
        }
        let connection = state.remote_page_connection();
        if connection.is_some()
            && (state.client_scope.is_none()
                || state.client_scope.as_ref() != workspace.client_peer())
        {
            return None;
        }

        let catalog = &workspace.synced.catalog;
        let run = selected.run();
        let active_project =
            run.map(|r| r.project.as_str().to_owned()).or_else(|| {
                workspace
                    .active_project_id()
                    .map(|id| id.as_str().to_owned())
            });

        let listed_project = active_project.as_deref().and_then(|pid| {
            catalog.listed_projects().find(|row| row.id.as_str() == pid)
        });

        let project = listed_project.map(|row| row.id.as_str().to_owned());
        let project_raw =
            listed_project.and_then(|row| row.plugins.get(PLUGIN_OWNER));
        let global_raw = catalog.plugin_data.get(PLUGIN_OWNER);
        let effective_raw = project_raw.or(global_raw);

        let sidebar = project.as_ref().map(|pid| SidebarEntry {
            project: pid.clone(),
            label: "MCP servers".to_owned(),
            target_page: TARGET_SERVERS_PAGE.to_owned(),
        });

        let status = effective_raw.and_then(|v| project_status(v.json()));

        let inbox = match (project.as_deref(), project_raw) {
            (Some(pid), Some(raw)) => project_inbox(pid, raw.json()),
            _ => Vec::new(),
        };

        let (servers, listed_tools) = effective_raw
            .map(|raw| {
                collect_live_servers(
                    raw.json(),
                    project_raw.and(project.as_deref()),
                )
            })
            .unwrap_or_default();

        let cards = run
            .map(|r| project_cards(r, &servers, &listed_tools))
            .unwrap_or_default();

        let revision = digest((&project, &sidebar, &status, &inbox, &cards));

        Some(Self {
            view: View {
                revision,
                project,
                sidebar,
                status,
                inbox,
                cards,
            },
            servers,
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = state.with_workspace(|workspace| {
            let selected = workspace.selected_client_run();
            Self::capture(state, workspace, &selected)
        }) else {
            return;
        };
        if live.view.revision != self.view.revision || !live.admits(binding) {
            return;
        }
        let offline = state.remote_page_connection() == Some(false);

        match &binding.action {
            Action::OpenServers { project } => {
                let Some(entry) = live.view.sidebar.as_ref() else {
                    return;
                };
                if entry.project != *project
                    || entry.target_page != TARGET_SERVERS_PAGE
                {
                    return;
                }
                state.navigate_workspace(Route::Plugin {
                    plugin: PLUGIN_OWNER.to_owned(),
                    page: TARGET_SERVERS_PAGE.to_owned(),
                    params: BTreeMap::from([(
                        "project".to_owned(),
                        project.clone(),
                    )]),
                });
            }
            Action::ApprovePending {
                project,
                server,
                hash,
            }
            | Action::DeferPending {
                project,
                server,
                hash,
            } => {
                if offline
                    || !live.view.inbox.iter().any(|item| {
                        item.project == *project
                            && item.server == *server
                            && item.hash == *hash
                    })
                {
                    return;
                }
                let act = if matches!(
                    binding.action,
                    Action::ApprovePending { .. }
                ) {
                    "approve"
                } else {
                    "later"
                };
                emit_plugin_act(
                    state,
                    PLUGIN_OWNER,
                    json!({
                        "act": act,
                        "project": project,
                        "server": server,
                        "hash": hash,
                    }),
                );
            }
            Action::ReconnectServer { project, server }
            | Action::SignInServer { project, server } => {
                let sign_in =
                    matches!(binding.action, Action::SignInServer { .. });
                if offline
                    || !live.servers.get(server).is_some_and(|meta| {
                        meta.enabled
                            && meta.project == *project
                            && (!sign_in || meta.needs_sign_in)
                    })
                {
                    return;
                }
                emit_plugin_act(
                    state,
                    PLUGIN_OWNER,
                    json!({
                        "act": if sign_in { "sign_in" } else { "reconnect" },
                        "project": project,
                        "server": server,
                    }),
                );
            }
        }
    }
}

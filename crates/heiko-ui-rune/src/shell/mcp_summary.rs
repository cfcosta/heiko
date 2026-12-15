//! Selects the current MCP scope before projecting the allowlisted metadata.

use heiko_ui_client::{
    contract::valid_server_name,
    mcp_summary::{Phase, Scope, Server, Source, Status, View},
};
use heiko_ui_state::{route::Route, workspace::headless::HeadlessWorkspace};
use serde_json::Value;

use crate::RuneShellState;

const LIMIT: usize = 128;
const PLUGIN: &str = "heiko-mcp";
const PAGE: &str = "servers";

pub(super) fn capture(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<View> {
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
    let view = |phase, servers| {
        let bytes = serde_json::to_vec(&(&scope, &servers))
            .expect("MCP metadata is serializable");
        let digest = heiko_crdt::canonical::blake3_hash(&bytes);
        View {
            scope: scope.clone(),
            phase,
            can_manage: matches!(phase, Phase::Ready | Phase::TooManyServers)
                && management_available(state),
            revision: heiko_crdt::canonical::hex_encode(&digest),
            servers,
        }
    };
    let connection = state.remote_connection();
    if state
        .plugins
        .iter()
        .any(|plugin| plugin.name == PLUGIN && !plugin.enabled)
        || (connection.is_some()
            && (state.client_scope.is_none()
                || state.client_scope.as_ref() != workspace.client_peer()))
    {
        return Some(view(Phase::Denied, Vec::new()));
    }
    let catalog = &workspace.synced.catalog;
    let raw = match &scope {
        Scope::Global => catalog.plugin_data.get(PLUGIN),
        Scope::Project { project } => {
            let active = workspace.active_project_id();
            let row = catalog
                .listed_projects()
                .find(|row| row.id.as_str() == project);
            let Some(row) = row.filter(|_| {
                active
                    .as_ref()
                    .is_some_and(|active| active.as_str() == project)
            }) else {
                return Some(view(Phase::Denied, Vec::new()));
            };
            row.plugins.get(PLUGIN)
        }
    };
    let Some(raw) = raw else {
        return Some(view(Phase::Loading, Vec::new()));
    };
    let Some(servers) = raw.json()["servers"].as_array() else {
        return Some(view(Phase::Loading, Vec::new()));
    };
    let pending = raw.json()["pending"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if servers.len().saturating_add(pending.len()) > LIMIT {
        return Some(view(Phase::TooManyServers, Vec::new()));
    }
    let in_project = matches!(scope, Scope::Project { .. });
    let mut filtered = servers
        .iter()
        .filter_map(|row| server(row, in_project))
        .chain(pending.iter().filter_map(pending_server))
        .collect::<Vec<_>>();
    filtered.sort_unstable_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    filtered.dedup_by(|a, b| a.id == b.id);
    let phase = if connection == Some(false) {
        Phase::Cached
    } else {
        Phase::Ready
    };
    Some(view(phase, filtered))
}

fn server(row: &Value, in_project: bool) -> Option<Server> {
    let name = row["name"]
        .as_str()
        .filter(|name| valid_server_name(name))?;
    let source = match row["defined"].as_str() {
        Some("repo") => Source::Repository,
        Some("settings") => Source::Settings,
        Some("user") | None => Source::User,
        Some(_) => return None,
    };
    let status = if row["enabled"].as_bool() != Some(true) {
        Status::Off
    } else {
        match row["state"].as_str() {
            Some("disabled") => Status::Off,
            Some("connected") => Status::Connected,
            Some("connecting") => Status::Connecting,
            Some("closed" | "disconnected") => Status::Disconnected,
            Some("failed") => Status::Failed,
            Some("needs-auth") => Status::NeedsSignIn,
            _ => Status::Idle,
        }
    };
    Some(Server {
        id: format!("configured/{name}"),
        name: name.into(),
        source,
        status,
        inherited: in_project && source != Source::Repository,
        tools: row["tools"].as_array().map_or(0, Vec::len),
    })
}

fn pending_server(row: &Value) -> Option<Server> {
    let name = row["name"]
        .as_str()
        .filter(|name| valid_server_name(name))?;
    let repo = row["repo"].as_str().unwrap_or_default();
    let digest = heiko_crdt::canonical::hash_value(&(name, repo)).ok()?;
    Some(Server {
        id: format!("pending/{}", heiko_crdt::canonical::hex_encode(&digest)),
        name: name.into(),
        source: Source::Repository,
        status: Status::NeedsApproval,
        inherited: false,
        tools: 0,
    })
}

pub(super) fn management_destination(
    workspace: &HeadlessWorkspace,
    next: &Route,
) -> bool {
    let (
        Route::Plugin {
            plugin,
            page,
            params,
        },
        Route::Plugin {
            plugin: candidate,
            page: candidate_page,
            params: candidate_params,
        },
    ) = (workspace.route(), next)
    else {
        return false;
    };
    if plugin != PLUGIN
        || page != PAGE
        || plugin != candidate
        || page != candidate_page
    {
        return false;
    }
    let mut expected = params.clone();
    if expected.get("project").is_some_and(String::is_empty) {
        expected.remove("project");
    }
    expected.insert("manage".into(), "true".into());
    candidate_params == &expected
}

fn management_available(state: &RuneShellState) -> bool {
    !state.phone_preview
        && !cfg!(any(target_os = "android", target_os = "ios"))
        && state.remote_connection().is_none()
}

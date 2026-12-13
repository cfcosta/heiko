//! Bounded host projection and strict authorization for MCP row removal and
//! authorization actions (#311).

use heiko_ui_client::{
    contract::valid_server_name,
    mcp_actions::{
        Action,
        Binding,
        MAX_SERVERS,
        PendingRemoval,
        RowCapabilities,
        Scope,
        View,
        entry_hash,
        is_valid_entry_hash,
    },
};
use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use serde_json::{Value, json};

use super::canonical_digest as digest;
use crate::state::RuneShellState;

const PLUGIN: &str = "heiko-mcp";
const PAGE: &str = "servers";
const PENDING_REMOVAL_KEY: &str = "client-mcp-actions-removing";

#[derive(PartialEq)]
pub(super) struct McpActions {
    pub(super) view: View,
}

fn transient_key(scope: &Scope) -> String {
    match scope {
        Scope::Global => format!("{PENDING_REMOVAL_KEY}.global"),
        Scope::Project { project } => {
            format!("{PENDING_REMOVAL_KEY}.project.{project}")
        }
    }
}

fn management_available(state: &RuneShellState) -> bool {
    !state.phone_preview
        && !cfg!(any(target_os = "android", target_os = "ios"))
        && state.remote_page_connection().is_none()
}

fn row_capabilities(
    row: &Value,
    scope: &Scope,
    offline: bool,
) -> Option<RowCapabilities> {
    let name = row["name"]
        .as_str()
        .filter(|name| valid_server_name(name))?;
    let defined = row["defined"].as_str();
    match defined {
        Some("repo" | "settings" | "user") | None => {}
        Some(_) => return None,
    }
    let in_project = matches!(scope, Scope::Project { .. });
    let inherited = in_project && defined != Some("repo");
    let enabled = row["enabled"].as_bool() == Some(true);
    let state_str = row["state"].as_str();
    let auth = row.get("auth").filter(|value| !value.is_null());
    let signed_in = auth
        .and_then(|value| value.get("signed_in"))
        .and_then(Value::as_bool)
        == Some(true);

    let hash = if defined == Some("settings") && !inherited {
        row.get("entry")
            .filter(|value| !value.is_null())
            .map(entry_hash)
            .unwrap_or_default()
    } else {
        String::new()
    };

    let off = row["off"].as_str();
    let toggle_locked =
        off == Some("entry") || (in_project && off == Some("everywhere"));

    let can_remove = !offline
        && defined == Some("settings")
        && !inherited
        && is_valid_entry_hash(&hash);
    let can_toggle = !offline && !toggle_locked;
    let can_connect = !offline && enabled;
    let can_authorize = !offline
        && enabled
        && state_str == Some("needs-auth")
        && auth.is_some();

    Some(RowCapabilities {
        server_id: format!("configured/{name}"),
        name: name.to_owned(),
        scope: scope.clone(),
        entry_hash: hash,
        enabled,
        signed_in,
        can_remove,
        can_toggle,
        can_connect,
        can_authorize,
    })
}

fn read_pending_removal(
    state: &RuneShellState,
    scope: &Scope,
    rows: &[RowCapabilities],
) -> Option<PendingRemoval> {
    // Pending removal is strictly window-local UI state; never read from
    // shared workspace plugin_ui.
    let raw = state
        .local_plugin_ui
        .get(PLUGIN)
        .and_then(|values| values.get(&transient_key(scope)))?;
    let pending: PendingRemoval = serde_json::from_value(raw.clone()).ok()?;
    if pending.scope != *scope || !is_valid_entry_hash(&pending.entry_hash) {
        return None;
    }
    let matches_live = rows.iter().any(|row| {
        row.server_id == pending.server_id
            && row.name == pending.name
            && row.scope == *scope
            && row.entry_hash == pending.entry_hash
    });
    matches_live.then_some(pending)
}

fn clear_pending_removal(state: &mut RuneShellState, scope: &Scope) {
    let key = transient_key(scope);
    if let Some(values) = state.local_plugin_ui.get_mut(PLUGIN) {
        values.remove(&key);
        if values.is_empty() {
            state.local_plugin_ui.remove(PLUGIN);
        }
    }
}

fn set_pending_removal(
    state: &mut RuneShellState,
    scope: &Scope,
    pending: &PendingRemoval,
) {
    if let Ok(value) = serde_json::to_value(pending) {
        state
            .local_plugin_ui
            .entry(PLUGIN)
            .or_default()
            .insert(transient_key(scope), value);
    }
}

impl McpActions {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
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
        let connection = state.remote_page_connection();
        let offline = connection == Some(false);

        let empty_view = || {
            let revision =
                digest((&scope, offline, &Vec::<RowCapabilities>::new()));
            Self {
                view: View {
                    scope: scope.clone(),
                    revision,
                    offline,
                    rows: Vec::new(),
                    pending_removal: None,
                },
            }
        };

        if state
            .plugins
            .iter()
            .any(|plugin| plugin.name == PLUGIN && !plugin.enabled)
            || (connection.is_some()
                && (state.client_scope.is_none()
                    || state.client_scope.as_ref() != workspace.client_peer()))
        {
            return Some(empty_view());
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
                    return Some(empty_view());
                };
                row.plugins.get(PLUGIN)
            }
        };
        let Some(raw) = raw else {
            return Some(empty_view());
        };
        let Some(servers) = raw.json()["servers"].as_array() else {
            return Some(empty_view());
        };
        let pending_count =
            raw.json()["pending"].as_array().map_or(0, Vec::len);
        if servers.len().saturating_add(pending_count) > MAX_SERVERS {
            return Some(empty_view());
        }

        let mut rows: Vec<RowCapabilities> = servers
            .iter()
            .filter_map(|row| row_capabilities(row, &scope, offline))
            .collect();
        rows.sort_unstable_by(|a, b| {
            a.name.cmp(&b.name).then(a.server_id.cmp(&b.server_id))
        });
        rows.dedup_by(|a, b| a.server_id == b.server_id);

        let rows_revision = digest((&scope, offline, &rows));
        let pending_removal = read_pending_removal(state, &scope, &rows);
        let revision = digest((&rows_revision, &pending_removal));

        Some(Self {
            view: View {
                scope,
                revision,
                offline,
                rows,
                pending_removal,
            },
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) =
            state.with_workspace(|workspace| Self::capture(state, workspace))
        else {
            return;
        };
        if live.view.scope != self.view.scope || !live.admits(binding) {
            return;
        }
        match &binding.action {
            Action::ArmRemove {
                server_id, scope, ..
            } => {
                let Some(row) = live.view.rows.iter().find(|row| {
                    row.server_id == *server_id
                        && row.scope == *scope
                        && row.can_remove
                        && is_valid_entry_hash(&row.entry_hash)
                }) else {
                    return;
                };
                let pending = PendingRemoval {
                    server_id: row.server_id.clone(),
                    name: row.name.clone(),
                    scope: scope.clone(),
                    entry_hash: row.entry_hash.clone(),
                    revision: live.view.revision.clone(),
                };
                set_pending_removal(state, scope, &pending);
            }
            Action::CancelRemove { scope, .. } => {
                clear_pending_removal(state, scope);
            }
            Action::ConfirmRemove {
                server_id,
                name,
                scope,
                entry_hash,
                ..
            } => {
                // Always clear transient arm state before dispatching so
                // repeated clicks cannot emit a second removal.
                clear_pending_removal(state, scope);
                let still_matches = live.view.rows.iter().any(|row| {
                    row.server_id == *server_id
                        && row.name == *name
                        && row.scope == *scope
                        && row.can_remove
                        && row.entry_hash == *entry_hash
                });
                if !still_matches {
                    return;
                }
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "remove",
                            "name": name,
                            "expected": entry_hash,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
            Action::Connect {
                server_id, scope, ..
            } => {
                let Some(row) = live.view.rows.iter().find(|row| {
                    row.server_id == *server_id
                        && row.scope == *scope
                        && row.can_connect
                }) else {
                    return;
                };
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "reconnect",
                            "project": scope.project(),
                            "server": row.name,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
            Action::Authorize {
                server_id, scope, ..
            } => {
                let Some(row) = live.view.rows.iter().find(|row| {
                    row.server_id == *server_id
                        && row.scope == *scope
                        && row.can_authorize
                }) else {
                    return;
                };
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "sign_in",
                            "project": scope.project(),
                            "server": row.name,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
            Action::ToggleEnable {
                server_id,
                scope,
                enabled,
                ..
            } => {
                let Some(row) = live.view.rows.iter().find(|row| {
                    row.server_id == *server_id
                        && row.scope == *scope
                        && row.can_toggle
                        && row.enabled != *enabled
                }) else {
                    return;
                };
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "enable",
                            "project": scope.project(),
                            "name": row.name,
                            "enabled": enabled,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
        }
    }
}

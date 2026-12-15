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
use heiko_ui_plugin::wire_dto::mcp::McpServerRow;
use heiko_ui_state::{route::Route, workspace::headless::HeadlessWorkspace};
use serde_json::{Value, json};

use super::{
    canonical_digest as digest,
    plugin_helpers::{emit_plugin_act, local_ui_get, local_ui_set},
};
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
    raw: &Value,
    scope: &Scope,
    offline: bool,
) -> Option<RowCapabilities> {
    let row: McpServerRow = serde_json::from_value(raw.clone()).ok()?;
    if !valid_server_name(&row.name) {
        return None;
    }
    let defined = row.defined.as_deref();
    if !matches!(defined, Some("repo" | "settings" | "user") | None) {
        return None;
    }
    let in_project = matches!(scope, Scope::Project { .. });
    let inherited = in_project && defined != Some("repo");
    let hash = (defined == Some("settings") && !inherited)
        .then(|| row.entry.as_ref().filter(|v| !v.is_null()).map(entry_hash))
        .flatten()
        .unwrap_or_default();
    let off = row.off.as_deref();
    let toggle_locked =
        off == Some("entry") || (in_project && off == Some("everywhere"));

    Some(RowCapabilities {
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
            && row.state.as_deref() == Some("needs-auth")
            && row.auth.is_some(),
    })
}

fn read_pending_removal(
    state: &RuneShellState,
    scope: &Scope,
    rows: &[RowCapabilities],
) -> Option<PendingRemoval> {
    // Pending removal is strictly window-local UI state; never read from
    // shared workspace plugin_ui.
    let pending: PendingRemoval =
        local_ui_get(state, PLUGIN, &transient_key(scope))?;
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
    local_ui_set(state, PLUGIN, transient_key(scope), pending);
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
                emit_plugin_act(
                    state,
                    PLUGIN,
                    json!({
                        "act": "remove",
                        "name": name,
                        "expected": entry_hash,
                    }),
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
                emit_plugin_act(
                    state,
                    PLUGIN,
                    json!({
                        "act": "reconnect",
                        "project": scope.project(),
                        "server": row.name,
                    }),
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
                emit_plugin_act(
                    state,
                    PLUGIN,
                    json!({
                        "act": "sign_in",
                        "project": scope.project(),
                        "server": row.name,
                    }),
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
                emit_plugin_act(
                    state,
                    PLUGIN,
                    json!({
                        "act": "enable",
                        "project": scope.project(),
                        "name": row.name,
                        "enabled": enabled,
                    }),
                );
            }
        }
    }
}

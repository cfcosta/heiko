//! Bounded host projection and live-verified dispatch for plugin workspace
//! links, detail-page scope switching, plugin chats, and Write a plugin (#372).

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::plugin_chats::{
    Action,
    Binding,
    ChatRow,
    MAX_CHATS,
    MAX_SCOPES,
    ScopeOption,
    View,
};
use heiko_ui_plugin::{ENTRY, ProjectId, SCOPE};
use heiko_ui_state::{route::Route, workspace::headless::HeadlessWorkspace};
use serde_json::Value;

use super::{
    canonical_digest as digest,
    display_capped as capped,
    plugin_helpers::catalog_plugin_data_raw,
};
use crate::state::{RuneShellState, ShellAction, ShellRoute};

const MANAGER: &str = "heiko-luau-plugins";
const PAGE: &str = "luau-plugins";
const PACKAGE_ID_PARAM: &str = "package_id";
const WRITE_DRAFT_PREFIX: &str = "/plugin ";

#[derive(PartialEq)]
pub(super) struct PluginChats {
    pub(super) view: View,
    own_project: Option<String>,
    route_params: BTreeMap<String, String>,
}

impl PluginChats {
    pub(super) fn capture(workspace: &HeadlessWorkspace) -> Option<Self> {
        let Route::Plugin {
            plugin,
            page,
            params,
        } = workspace.route()
        else {
            return None;
        };
        if plugin != MANAGER || page != PAGE || params.contains_key("page") {
            return None;
        }

        let catalog = &workspace.synced.catalog;
        let managed = catalog_plugin_data_raw(workspace, MANAGER);
        let raw_entries = managed
            .and_then(|data| data.get("plugins"))
            .and_then(Value::as_array);

        let requested_entry = params
            .get(ENTRY)
            .map(|entry| entry.trim())
            .filter(|entry| !entry.is_empty());
        let requested_id = params.get(PACKAGE_ID_PARAM).map(String::as_str);

        // Leave custom `app.page` plugin routes on the existing plugin page path.
        if let Some(entry_name) = requested_entry
            && let Some(entries) = raw_entries
            && let Some(found) = entries.iter().find(|entry| {
                entry.get("name").and_then(Value::as_str) == Some(entry_name)
                    && requested_id
                        .is_none_or(|wanted| entry_id(entry) == wanted)
            })
            && found
                .get("app")
                .and_then(|app| app.get("page"))
                .is_some_and(|page| !page.is_null())
        {
            return None;
        }

        let own_project = managed
            .and_then(|data| data.get("own_project"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);

        let can_write_plugin = managed.is_some()
            && catalog.plugins.iter().any(|info| info.name == MANAGER);

        let workspace_available =
            own_project.as_deref().is_some_and(|own_id| {
                let project_ok = catalog
                    .projects
                    .iter()
                    .find(|project| project.id.as_str() == own_id)
                    .is_some_and(|project| !project.hidden);
                let has_repo = catalog
                    .repos
                    .iter()
                    .any(|repo| repo.project.as_str() == own_id);
                let repo_ok = !has_repo
                    || catalog.repos.iter().any(|repo| {
                        repo.project.as_str() == own_id && !repo.hidden
                    });
                project_ok && repo_ok
            });

        let notice = if !can_write_plugin {
            Some("Plugin writing is unavailable.".to_owned())
        } else if !workspace_available {
            Some("The plugins repository is not listed yet.".to_owned())
        } else {
            None
        };

        let entry = requested_entry.map(|name| capped(name, 128));
        let selected_scope = if entry.is_some() {
            params
                .get(SCOPE)
                .map(|scope| scope.trim().to_owned())
                .unwrap_or_default()
        } else {
            String::new()
        };

        let mut scopes = Vec::new();
        if entry.is_some() {
            scopes.push(ScopeOption {
                id: String::new(),
                label: "Everywhere".to_owned(),
                selected: selected_scope.is_empty(),
            });
            for project in catalog
                .listed_projects()
                .filter(|project| {
                    Some(project.id.as_str()) != own_project.as_deref()
                })
                .take(MAX_SCOPES.saturating_sub(1))
            {
                let label = if project.name.trim().is_empty() {
                    capped(project.id.as_str(), 120)
                } else {
                    capped(&project.name, 120)
                };
                scopes.push(ScopeOption {
                    selected: selected_scope == project.id.as_str(),
                    id: project.id.0.clone(),
                    label,
                });
            }
        }

        let chats = if entry.is_none()
            && workspace_available
            && let Some(own_id) = own_project.as_deref()
        {
            workspace
                .synced
                .runs
                .iter()
                .filter(|run| {
                    run.project.as_str() == own_id
                        && !run.title.trim().is_empty()
                })
                .take(MAX_CHATS)
                .map(|run| {
                    let live = run.status.is_live();
                    let revision =
                        digest((run.id.0.as_ref(), own_id, &run.title, live));
                    ChatRow {
                        run_id: run.id.0.to_string(),
                        revision,
                        title: capped(&run.title, 160),
                        live,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        let revision = digest((
            &entry,
            &selected_scope,
            &scopes,
            &chats,
            can_write_plugin,
            workspace_available,
            &notice,
        ));

        Some(Self {
            view: View {
                revision,
                entry,
                selected_scope,
                scopes,
                chats,
                can_write_plugin,
                workspace_available,
                notice,
            },
            own_project,
            route_params: params.clone(),
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        // Re-verify live route, workspace availability, and access on dispatch
        // so removed workspaces, revoked access, or delayed clicks after the
        // user moved/typed elsewhere are ignored.
        let Some(live) = state.with_workspace(Self::capture) else {
            return;
        };
        if !live.admits(binding) {
            return;
        }
        match &binding.action {
            Action::SelectScope { entry, project_id } => {
                let mut params = live.route_params;
                params.insert(ENTRY.to_owned(), entry.clone());
                if project_id.is_empty() {
                    params.remove(SCOPE);
                } else {
                    params.insert(SCOPE.to_owned(), project_id.clone());
                }
                state.navigate_workspace(Route::Plugin {
                    plugin: MANAGER.to_owned(),
                    page: PAGE.to_owned(),
                    params,
                });
            }
            Action::OpenChat { run_id } => {
                state.navigate_workspace(Route::Run(RunId(
                    run_id.clone().into(),
                )));
            }
            Action::WritePlugin {} => {
                let Some(own_project) = live.own_project else {
                    return;
                };
                let selectable = state.with_workspace(|ws| {
                    let id = ProjectId::from(own_project.clone());
                    ws.synced.catalog.projects.is_empty()
                        || ws.synced.catalog.is_listed_project(&id)
                });
                if selectable {
                    state.apply(ShellAction::SelectProject(own_project));
                    state.apply(ShellAction::Navigate(ShellRoute::NewRun));
                    let existing = state.composer_text();
                    let next = if existing.starts_with(WRITE_DRAFT_PREFIX) {
                        existing.to_owned()
                    } else if existing.is_empty() {
                        WRITE_DRAFT_PREFIX.to_owned()
                    } else {
                        format!("{WRITE_DRAFT_PREFIX}{existing}")
                    };
                    state.set_composer_text(next);
                    state.focus_plugin_composer = true;
                } else {
                    // Own-repo projects excluded from `listed_projects()` fall
                    // back to another project's draft key on `Route::NewRun`;
                    // use `put_plugin_composer_text` so any existing draft on
                    // another project is never overwritten.
                    state.put_plugin_composer_text(
                        WRITE_DRAFT_PREFIX.to_owned(),
                    );
                }
            }
        }
    }
}

fn entry_id(entry: &Value) -> String {
    let field = |k| entry.get(k).and_then(Value::as_str).unwrap_or_default();
    digest((field("name"), field("version"), field("approval_digest")))
}

//! Bounded host projection and reviewed decision dispatch for the
//! per-repository direnv Settings pane (#442).

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::direnv_settings::{
    Action,
    Binding,
    MAX_REPOS,
    PLUGIN_NAME,
    RepoSetting,
    SETTINGS_PAGE,
    View,
};
use heiko_ui_state::{
    route::{PROJECT_PARAM, Route},
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{canonical_digest as digest, display_capped as display};
use crate::state::RuneShellState;

/// Local mirror of `heiko-direnv`'s `ProjectData` JSON shape (plus optional
/// non-secret `digests` / `labels` metadata) so `heiko-ui-rune` projects
/// settings without depending on the plugin crate or exposing `.envrc` text.
#[derive(Debug, Default, Deserialize)]
struct DirenvProjectData {
    #[serde(default)]
    envrc: Vec<String>,
    #[serde(default)]
    direnv: bool,
    #[serde(default)]
    digests: BTreeMap<String, String>,
    #[serde(default)]
    labels: BTreeMap<String, String>,
}

/// Local mirror of `heiko-direnv`'s `Settings` JSON shape.
#[derive(Debug, Default, Deserialize)]
struct DirenvStoredSettings {
    #[serde(default)]
    repos: BTreeMap<String, bool>,
}

#[derive(Debug, Default, Deserialize)]
struct DirenvRunState {
    #[serde(default)]
    now: Option<DirenvRecord>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DirenvRecord {
    Asked {
        repo: String,
        envrc: String,
    },
    #[serde(other)]
    Other,
}

#[derive(PartialEq)]
pub(super) struct DirenvSettings {
    pub(super) view: View,
}

/// Computes non-secret `.envrc` content digests from live `Record::Asked` run
/// states in `workspace`. Raw `.envrc` text is hashed immediately and never
/// leaves this function.
fn live_asked_digests(
    workspace: &HeadlessWorkspace,
    scope_project: Option<&str>,
) -> BTreeMap<(String, String), String> {
    let mut digests: BTreeMap<(String, String), (String, String)> =
        BTreeMap::new();
    for run in &workspace.synced.runs {
        if !run.status.is_live() {
            continue;
        }
        let project_id = run.project.0.as_str();
        if scope_project.is_some_and(|scope| scope != project_id) {
            continue;
        }
        let Some(raw) = run.plugin_states.get(PLUGIN_NAME) else {
            continue;
        };
        let Ok(state) =
            serde_json::from_value::<DirenvRunState>(raw.json().clone())
        else {
            continue;
        };
        let Some(DirenvRecord::Asked { repo, envrc }) = state.now else {
            continue;
        };
        if repo.is_empty() {
            continue;
        }
        let content_digest = digest(("envrc-asked", project_id, &repo, envrc));
        let key = (project_id.to_owned(), repo);
        let run_id = run.id.0.as_ref();
        match digests.get_mut(&key) {
            Some((best_run, best_digest)) if run_id < best_run.as_str() => {
                *best_run = run_id.to_owned();
                *best_digest = content_digest;
            }
            Some(_) => {}
            None => {
                digests.insert(key, (run_id.to_owned(), content_digest));
            }
        }
    }
    digests
        .into_iter()
        .map(|(key, (_, content_digest))| (key, content_digest))
        .collect()
}

fn repo_label(
    workspace: &HeadlessWorkspace,
    project_id: &str,
    repo_id: &str,
    data: &DirenvProjectData,
) -> String {
    if let Some(explicit) = data.labels.get(repo_id) {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return display(trimmed, 120);
        }
    }
    if let Some(repo) = workspace.synced.catalog.repos.iter().find(|repo| {
        repo.project.0 == project_id
            && repo.id.0 == repo_id
            && !repo.name.trim().is_empty()
    }) {
        return display(repo.name.trim(), 120);
    }
    display(repo_id, 120)
}

fn parse_stored_settings(raw: Option<&Value>) -> DirenvStoredSettings {
    match raw {
        None | Some(Value::Null) => DirenvStoredSettings::default(),
        Some(value) => {
            serde_json::from_value::<DirenvStoredSettings>(value.clone())
                .unwrap_or_default()
        }
    }
}

impl DirenvSettings {
    pub(super) fn capture(
        _state: &RuneShellState,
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
        if plugin != PLUGIN_NAME || page != SETTINGS_PAGE {
            return None;
        }

        let scope_project = params
            .get(PROJECT_PARAM)
            .filter(|project| !project.is_empty())
            .cloned();

        let catalog = &workspace.synced.catalog;
        let stored = parse_stored_settings(
            catalog
                .settings_in(PLUGIN_NAME, scope_project.as_deref())
                .map(|value| value.json()),
        );
        let asked_digests =
            live_asked_digests(workspace, scope_project.as_deref());

        // Mirrors `heiko-direnv::ui::view::settings_pane`:
        // `direnv &= data.direnv` across every selected project.
        let mut direnv_available = true;
        let mut seen = BTreeSet::new();
        let mut raw_rows: Vec<(String, String, String, bool, String)> =
            Vec::new();

        for project in &catalog.projects {
            let project_id = project.id.0.as_str();
            if scope_project
                .as_deref()
                .is_some_and(|scope| scope != project_id)
            {
                continue;
            }
            let Some(plugin_value) = project.plugins.get(PLUGIN_NAME) else {
                continue;
            };
            let Ok(data) = serde_json::from_value::<DirenvProjectData>(
                plugin_value.json().clone(),
            ) else {
                direnv_available = false;
                continue;
            };
            direnv_available &= data.direnv;
            for repo_id in &data.envrc {
                if repo_id.is_empty()
                    || raw_rows.len() >= MAX_REPOS
                    || !seen.insert((project_id.to_owned(), repo_id.clone()))
                {
                    continue;
                }
                let enabled = stored.repos.get(repo_id).copied() == Some(true);
                let label = repo_label(workspace, project_id, repo_id, &data);
                let content_digest = data
                    .digests
                    .get(repo_id)
                    .filter(|d| !d.is_empty())
                    .cloned()
                    .or_else(|| {
                        asked_digests
                            .get(&(project_id.to_owned(), repo_id.clone()))
                            .cloned()
                    })
                    .unwrap_or_else(|| {
                        digest(("envrc-repo", project_id, repo_id))
                    });
                raw_rows.push((
                    project_id.to_owned(),
                    repo_id.clone(),
                    label,
                    enabled,
                    content_digest,
                ));
            }
        }

        let rows: Vec<RepoSetting> = raw_rows
            .into_iter()
            .map(|(project_id, repo_id, label, enabled, content_digest)| {
                let revision = digest((
                    &project_id,
                    &repo_id,
                    enabled,
                    &content_digest,
                    direnv_available,
                ));
                RepoSetting {
                    project_id,
                    repo_id,
                    label,
                    enabled,
                    content_digest,
                    revision,
                }
            })
            .collect();

        let has_review_slot = rows.iter().any(|row| {
            asked_digests
                .contains_key(&(row.project_id.clone(), row.repo_id.clone()))
        });
        let revision =
            digest((&scope_project, direnv_available, &rows, has_review_slot));

        Some(Self {
            view: View {
                revision,
                scope_project,
                direnv_available,
                rows,
                has_review_slot,
            },
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) =
            state.with_workspace(|workspace| Self::capture(state, workspace))
        else {
            return;
        };
        if !live.admits(binding) {
            return;
        }
        let Action::ToggleRepo {
            project_id,
            repo_id,
            load,
            content_digest,
        } = &binding.action;
        let Some(row) = live.view.row(project_id, repo_id) else {
            return;
        };
        if row.content_digest != *content_digest || *load != !row.enabled {
            return;
        }
        state
            .pending_workspace_events
            .push(WorkspaceEvent::PluginAct {
                plugin: PLUGIN_NAME.to_owned(),
                action: json!({
                    "act": "decide",
                    "repo": repo_id,
                    "load": load,
                }),
                asker: None,
                setup_scope: None,
                request: None,
            });
    }
}

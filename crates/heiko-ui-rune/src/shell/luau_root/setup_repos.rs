//! Native repository picker state and exact activation checks.

use std::collections::{BTreeMap, BTreeSet};

use heiko_crdt::canonical::{hash_value, hex_encode};
use heiko_ui_client::{
    plan::{VirtualViewport, virtual_range},
    setup_repos::{Action, Binding, FetchState, Row, View},
};
use heiko_ui_state::{
    route::Route,
    setup::{RepoChoice, ReposState, SetupStep},
    workspace::{AddTo, headless::HeadlessWorkspace},
};

use crate::{RuneShellState, plugins::plugin_setup_meta};

pub(super) const KEY: &str = "setup-repositories";
pub(super) const NAME: &str = "native/setup-project-name";
pub(super) const FILTER: &str = "native/setup-repository-filter";

pub(super) struct Index {
    view: View,
    rows: Vec<Row>,
    identities: BTreeMap<String, (String, Option<String>)>,
}

impl Index {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        if workspace.route() != &Route::Setup(SetupStep::Repos)
            || !workspace.project_add_clones.is_empty()
        {
            return None;
        }
        let filter = state.setup_repo_filter.text();
        let name = state.setup_project_name.text().trim();
        let (choices, hidden) =
            workspace.setup.shown(filter, state.repos_expanded);
        let selected = workspace.setup.selected().collect::<Vec<_>>();
        let total = workspace
            .setup
            .repos
            .iter()
            .filter(|repo| repo.available)
            .count();
        let unavailable_selected =
            selected.iter().filter(|repo| !repo.available).count();
        let show_project_name = matches!(workspace.adding_to, AddTo::New(_));
        let into = match &workspace.adding_to {
            AddTo::New(saved) => {
                let typed = if name.is_empty() { saved.trim() } else { name };
                (!typed.is_empty()).then(|| AddTo::New(typed.into()))
            }
            _ => workspace.adding_into(),
        };
        let destination_valid = into.is_some()
            && unavailable_selected == 0
            && (!selected.is_empty() || show_project_name);
        let can_skip = !matches!(workspace.adding_to, AddTo::Project(_));
        let title = match &workspace.adding_to {
            AddTo::New(_) => "New project".to_owned(),
            AddTo::Project(project) if workspace.scoped_project_clones() => {
                let catalog = &workspace.synced.catalog;
                match catalog
                    .project(project)
                    .filter(|_| catalog.is_listed_project(project))
                {
                    Some(project) => format!(
                        "Add a repository to {}",
                        capped(&project.name, 100)
                    ),
                    None => "The destination project is no longer listed."
                        .to_owned(),
                }
            }
            AddTo::Project(_) => "Add a repository".to_owned(),
            AddTo::Own => "Pick repositories".to_owned(),
        };
        let submit = match (&workspace.adding_to, selected.len()) {
            (AddTo::New(_), 0) => "Create project".into(),
            (AddTo::Project(_), 0) => "Add repositories".into(),
            (_, 0) => "Clone repositories".into(),
            (_, 1) => "Clone 1 repository".into(),
            (_, count) => format!("Clone {count} repositories"),
        };
        let workspace_generation = state.setup_revision;
        let form_revision = digest((
            workspace_generation,
            workspace.active_project_id(),
            &workspace.adding_to,
            into,
            filter,
            state.repos_expanded,
            &workspace.setup.repos_state,
            selected
                .iter()
                .map(|repo| (repo.identity(), repo.available))
                .collect::<Vec<_>>(),
        ));
        let fetch_state = match &workspace.setup.repos_state {
            ReposState::Idle => FetchState::Idle,
            ReposState::Loading => FetchState::Loading,
            ReposState::Ready if total == 0 => FetchState::Empty,
            ReposState::Ready => FetchState::Ready,
            ReposState::Failed(message) => FetchState::Failed {
                message: capped(message, 180),
            },
        };
        let mut identities = BTreeMap::new();
        let mut seen_names = BTreeSet::new();
        let mut duplicates = BTreeSet::new();
        for repo in workspace.setup.repos.iter().filter(|repo| repo.available) {
            if !seen_names.insert(repo.name.as_str()) {
                duplicates.insert(repo.name.as_str());
            }
        }
        let can_submit = destination_valid
            && !selected
                .iter()
                .any(|repo| duplicates.contains(repo.name.as_str()));
        let rows = choices
            .into_iter()
            .filter_map(|entry| {
                let name = capped(&entry.name, 128);
                if name.trim().is_empty()
                    || entry.available
                        && duplicates.contains(entry.name.as_str())
                {
                    return None;
                }
                let id = identity(entry);
                let revision = digest((
                    workspace_generation,
                    &id,
                    entry.selected,
                    entry.available,
                ));
                if identities.contains_key(&id) {
                    return None;
                }
                identities.insert(
                    id.clone(),
                    (entry.name.clone(), entry.identity().1.map(str::to_owned)),
                );
                Some(Row {
                    id,
                    revision,
                    name,
                    description: capped(&entry.description, 150),
                    branch: capped(&entry.branch, 64),
                    selected: entry.selected,
                    available: entry.available,
                })
            })
            .collect::<Vec<_>>();
        let more = if state.repos_expanded {
            Some("Show fewer".into())
        } else {
            (hidden > 0).then(|| format!("Show {hidden} more"))
        };
        let revision =
            digest(rows.iter().map(|row| &row.id).collect::<Vec<_>>());
        Some(Self {
            view: View {
                revision,
                form_revision,
                count: rows.len(),
                start: 0,
                anchor_index: None,
                rows: Vec::new(),
                total_repositories: total,
                selected: selected.len(),
                unavailable_selected,
                title,
                show_project_name,
                state: fetch_state,
                more,
                submit,
                can_submit,
                can_skip,
            },
            rows,
            identities,
        })
    }

    pub(super) fn view(&self, viewport: Option<&VirtualViewport>) -> View {
        let mut view = self.view.clone();
        view.anchor_index = viewport
            .filter(|viewport| viewport.revision != view.revision)
            .and_then(|viewport| viewport.anchor.as_ref())
            .and_then(|anchor| {
                self.rows.iter().position(|row| row.id == anchor.0)
            });
        let range = virtual_range(view.count, viewport, view.anchor_index);
        view.start = range.start;
        view.rows = self.rows[range].to_vec();
        view
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        if matches!(binding.action, Action::Submit {}) && !self.view.can_submit
        {
            return false;
        }
        if let Action::Toggle { row } = &binding.action {
            return self.rows.iter().any(|entry| {
                &entry.id == row && entry.revision == binding.revision
            });
        }
        self.view.bind(binding.action.clone()).as_ref() == Some(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::Toggle { row } => {
                let Some((name, remote)) = self.identities.get(row) else {
                    return;
                };
                state.update_workspace(|ws| {
                    ws.setup.toggle_identity(name, remote.as_deref());
                    ((), Vec::new())
                });
            }
            Action::Retry {} => {
                state.update_workspace(|ws| ((), vec![ws.retry_repos()]))
            }
            Action::More {} => state.repos_expanded = !state.repos_expanded,
            Action::Submit {} => {
                let steps = plugin_setup_meta(state);
                let typed = state.setup_project_name.text().to_owned();
                state.update_workspace(|ws| {
                    if !typed.trim().is_empty() {
                        ws.set_project_name(&typed);
                    }
                    ((), ws.clone_selected(&steps))
                });
            }
            Action::Skip {} => {
                let steps = plugin_setup_meta(state);
                state.update_workspace(|ws| ((), ws.skip_repos(&steps)));
            }
        }
    }
}

fn identity(repo: &RepoChoice) -> String {
    digest(repo.identity())
}

fn digest(value: impl serde::Serialize) -> String {
    hex_encode(
        &hash_value(&serde_json::to_value(value).expect("setup picker state"))
            .expect("setup picker digest"),
    )
}

fn capped(value: &str, limit: usize) -> String {
    let mut text: String = value
        .chars()
        .filter(|character| !character.is_control())
        .take(limit)
        .collect();
    text.truncate(text.floor_char_boundary(limit));
    text
}

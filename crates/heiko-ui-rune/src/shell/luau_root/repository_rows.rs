//! Resolves repository row actions against current repository and project IDs.

use std::collections::BTreeMap;

use heiko_agent::event::StopReason;
use heiko_ui_client::{
    plan::{VirtualViewport, virtual_window},
    repository_rows::{
        Action,
        Binding,
        Destinations,
        Project,
        RepoRun,
        Row,
        View,
    },
};
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_state::{
    attention::Attention,
    catalog::{Catalog, CheckoutStatus, Repo},
    route::Route,
    view::{Item, Origin, RunStatus, RunView},
    workspace::{
        RepoOperation,
        WorkspaceEvent,
        headless::{HeadlessWorkspace, run_attention},
    },
};

use super::{canonical_digest as digest, display_capped as capped};
use crate::RuneShellState;

pub(crate) const LIST: &str = "repository-rows";
pub(crate) const SCROLLER: &str = "client-list-repository-rows";
pub(crate) const ROW_HEIGHT: f32 = 72.0;
pub(super) const PROJECTS: &str = "repository-destinations";
pub(super) const ADD: &str = "native/repository-add";

#[derive(Clone, Default)]
pub(crate) struct Operations {
    rows: BTreeMap<RepoId, Operation>,
    picker: Option<(RepoId, ProjectId)>,
}

#[derive(Clone)]
struct Operation {
    scope: RepoOperation,
    state: OperationState,
}

#[derive(Clone)]
enum OperationState {
    Pending(&'static str),
    Failed(String),
}

impl Operations {
    pub(crate) fn close_picker(&mut self) -> bool {
        self.picker.take().is_some()
    }

    pub(crate) fn reconcile(&mut self, catalog: &Catalog, route: &Route) {
        self.rows.retain(|id, operation| {
            repo_visible(catalog, id, &operation.scope.owner)
        });
        if route != &Route::Repositories
            || self
                .picker
                .as_ref()
                .is_some_and(|(id, owner)| !repo_visible(catalog, id, owner))
        {
            self.picker = None;
        }
    }

    pub(crate) fn finish(
        &mut self,
        scope: &RepoOperation,
        error: Option<&str>,
    ) {
        let Some(current) = self.rows.get_mut(&scope.repository) else {
            return;
        };
        if current.scope != *scope
            || !matches!(current.state, OperationState::Pending(_))
        {
            return;
        }
        if let Some(error) = error {
            current.state = OperationState::Failed(capped(error, 240));
        } else {
            self.rows.remove(&scope.repository);
        }
    }

    fn state_for(&self, repo: &Repo) -> Option<&OperationState> {
        self.rows
            .get(&repo.id)
            .filter(|op| op.scope.owner == repo.project)
            .map(|op| &op.state)
    }

    pub(super) fn picker(&self) -> Option<&(RepoId, ProjectId)> {
        self.picker.as_ref()
    }

    pub(super) fn set_picker(&mut self, picker: Option<(RepoId, ProjectId)>) {
        self.picker = picker;
    }

    pub(super) fn pending(
        &self,
        catalog: &Catalog,
        repo: &Repo,
    ) -> Option<&'static str> {
        let local = match self.state_for(repo) {
            Some(OperationState::Pending(label)) => Some(*label),
            _ => None,
        };
        local.or_else(|| {
            matches!(&catalog.checkout, CheckoutStatus::Updating(name) if name == &repo.name)
                .then_some("Updating…")
        })
    }

    pub(super) fn error(&self, repo: &Repo) -> Option<String> {
        match self.state_for(repo) {
            Some(OperationState::Failed(error)) => Some(error.clone()),
            _ => None,
        }
    }
}

fn repo_visible(catalog: &Catalog, id: &RepoId, owner: &ProjectId) -> bool {
    catalog.repo_by_id(id).is_some_and(|repo| {
        repo.project == *owner
            && !repo.hidden
            && catalog.is_listed_project(owner)
    })
}

pub(super) fn capture(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    viewport: Option<&VirtualViewport>,
    destination_viewport: Option<&VirtualViewport>,
) -> Option<View> {
    if workspace.route() != &Route::Repositories {
        return None;
    }
    let catalog = &workspace.synced.catalog;
    let operations = &state.repository_operations;
    let repos = catalog.listed().collect::<Vec<_>>();
    let active = state
        .repo_row_menu
        .as_ref()
        .and_then(|id| repos.iter().find(|repo| &repo.id == id).copied());
    let count = repos.len();
    let revision =
        digest(repos.iter().map(|repo| &repo.id).collect::<Vec<_>>());
    let window = virtual_window(count, viewport, &revision, |anchor| {
        repos.iter().position(|repo| repo.id.0.as_str() == anchor)
    });
    let anchor_index = window.anchor_index;
    let range = window.range;
    let row = |repo: &Repo| Row {
        id: repo.id.0.to_string(),
        revision: row_revision(repo),
        name: capped(&repo.name, 120),
        branch: capped(repo.trunk.as_deref().unwrap_or("main"), 120),
        project: catalog
            .project(&repo.project)
            .map_or_else(String::new, |project| capped(&project.name, 120)),
        open_prs: repo.open_prs,
        runs: repo_runs(workspace, repo),
        unpushed: repo_unpushed(workspace, repo),
        pending: operations.pending(catalog, repo).map(str::to_owned),
        error: operations.error(repo),
    };
    let mut can_move = false;
    let destinations = active.and_then(|repo| {
        let projects = catalog
            .listed_projects()
            .filter(|project| project.id != repo.project)
            .collect::<Vec<_>>();
        can_move = !projects.is_empty();
        if operations.picker.as_ref()
            != Some(&(repo.id.clone(), repo.project.clone()))
        {
            return None;
        }
        let revision = digest((
            &repo.id,
            projects
                .iter()
                .map(|project| &project.id)
                .collect::<Vec<_>>(),
        ));
        let count = projects.len();
        let window =
            virtual_window(count, destination_viewport, &revision, |anchor| {
                projects
                    .iter()
                    .position(|project| project.id.as_str() == anchor)
            });
        Some(Destinations {
            revision,
            count,
            start: window.start,
            anchor_index: window.anchor_index,
            projects: projects[window.range]
                .iter()
                .map(|project| Project {
                    id: project.id.to_string(),
                    name: capped(&project.name, 120),
                })
                .collect(),
        })
    });
    Some(View {
        revision,
        count,
        anchor_index,
        start: range.start,
        rows: repos[range].iter().map(|repo| row(repo)).collect(),
        selected: active.map(row),
        destinations,
        can_move,
    })
}

pub(super) fn resolve(
    state: &RuneShellState,
    binding: &Binding,
) -> Option<(RepoId, ProjectId, String)> {
    state.with_workspace(|workspace| {
        let catalog = &workspace.synced.catalog;
        if workspace.route() != &Route::Repositories {
            return None;
        }
        let repo = catalog.listed().find(|repo| {
            repo.id.0.as_str() == binding.action.repository()
                && row_revision(repo) == binding.revision
        })?;
        let operations = &state.repository_operations;
        let picker = operations.picker.as_ref()
            == Some(&(repo.id.clone(), repo.project.clone()));
        let selected = state.repo_row_menu.as_ref() == Some(&repo.id);
        let ready = selected && operations.pending(catalog, repo).is_none();
        let allowed = match &binding.action {
            Action::Toggle { .. } => operations.picker.is_none(),
            Action::Update { .. } | Action::Remove { .. } => ready && !picker,
            Action::OpenPicker { .. } => {
                ready
                    && !picker
                    && catalog
                        .listed_projects()
                        .any(|project| project.id != repo.project)
            }
            Action::ClosePicker { .. } => selected && picker,
            Action::Move { project, .. } => {
                ready
                    && picker
                    && catalog.listed_projects().any(|destination| {
                        destination.id.as_str() == project
                            && destination.id != repo.project
                    })
            }
        };
        allowed
            .then(|| (repo.id.clone(), repo.project.clone(), repo.name.clone()))
    })
}

pub(super) fn apply(
    state: &mut RuneShellState,
    binding: &Binding,
    (id, owner, repo): (RepoId, ProjectId, String),
) {
    let operations = &mut state.repository_operations;
    let (label, build_event): (
        &'static str,
        fn(String, RepoOperation) -> WorkspaceEvent,
    ) = match &binding.action {
        Action::Toggle { .. } => {
            state.repo_row_menu =
                (state.repo_row_menu.as_ref() != Some(&id)).then_some(id);
            return;
        }
        Action::OpenPicker { .. } => {
            operations.picker = Some((id, owner));
            return;
        }
        Action::ClosePicker { .. } => {
            operations.picker = None;
            return;
        }
        Action::Update { .. } => {
            ("Updating…", |repo, scope| WorkspaceEvent::UpdateRepo {
                repo,
                scope: Some(scope),
            })
        }
        Action::Remove { .. } => {
            ("Removing…", |repo, scope| WorkspaceEvent::RemoveRepo {
                repo,
                scope: Some(scope),
            })
        }
        Action::Move { project, .. } => {
            operations.picker = None;
            let scope = operations.begin(id, owner, "Moving…");
            state
                .pending_workspace_events
                .push(WorkspaceEvent::MoveRepo {
                    repo,
                    project: project.as_str().into(),
                    scope: Some(scope),
                });
            return;
        }
    };
    let scope = operations.begin(id, owner, label);
    state
        .pending_workspace_events
        .push(build_event(repo, scope));
}

impl Operations {
    pub(super) fn begin(
        &mut self,
        repository: RepoId,
        owner: ProjectId,
        label: &'static str,
    ) -> RepoOperation {
        let scope = RepoOperation {
            repository: repository.clone(),
            owner,
            request: uuid::Uuid::new_v4(),
        };
        self.rows.insert(
            repository,
            Operation {
                scope: scope.clone(),
                state: OperationState::Pending(label),
            },
        );
        scope
    }
}

fn row_revision(repo: &Repo) -> String {
    digest((&repo.id, &repo.project, &repo.name))
}

fn repo_runs(workspace: &HeadlessWorkspace, repo: &Repo) -> Vec<RepoRun> {
    workspace
        .synced
        .runs
        .iter()
        .filter(|run| {
            !workspace.synced.closed.contains(&run.id)
                && run.ending.is_none()
                && !matches!(run.origin, Origin::SubAgent { .. })
                && run.repos.contains(&repo.id)
                && run
                    .landings
                    .iter()
                    .find(|landing| landing.repo == repo.id)
                    .is_none_or(|landing| landing.landed.is_none())
        })
        .map(|run| RepoRun {
            title: capped(&run.title, 80),
            status: run_status_mark(run).to_owned(),
        })
        .collect()
}

fn run_status_mark(run: &RunView) -> &'static str {
    match run_attention(run) {
        Attention::Working { .. } => "running",
        Attention::Asks { .. } => "waiting",
        Attention::ReadyToLand { .. } => "ready",
        Attention::WouldConflict { .. } | Attention::ConflictsOnMain { .. } => {
            "flagged"
        }
        Attention::Queued(_) => "held",
        Attention::Failed => "failed",
        Attention::Interrupted | Attention::Dropped => "stopped",
        Attention::Landed => "landed",
        Attention::Idle => match &run.status {
            RunStatus::Planning | RunStatus::Running => "running",
            RunStatus::Interrupted => "stopped",
            RunStatus::Finished(StopReason::Stop) => "done",
            RunStatus::Finished(StopReason::Error(_)) => "failed",
            RunStatus::Finished(
                StopReason::Cancelled | StopReason::Limit(_),
            ) => "stopped",
        },
    }
}

fn repo_unpushed(workspace: &HeadlessWorkspace, repo: &Repo) -> usize {
    workspace
        .synced
        .runs
        .iter()
        .map(|run| {
            if let Some(landing) =
                run.landings.iter().find(|landing| landing.repo == repo.id)
            {
                landing.landed.unwrap_or(0)
            } else if run.repos.first() == Some(&repo.id) {
                run.items
                    .iter()
                    .filter_map(|item| match item {
                        Item::Landed(card) => Some(card.changes.len()),
                        _ => None,
                    })
                    .sum()
            } else {
                0
            }
        })
        .sum()
}

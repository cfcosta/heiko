//! Shared repository folder picker and repository operation helpers.

use std::{collections::BTreeMap, path::PathBuf};

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, sp, text_style},
};
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_state::{
    catalog::{Catalog, CheckoutStatus, Repo},
    route::Route,
    workspace::{RepoOperation, WorkspaceEvent},
};
use rune::{El, FileDialogOptions, Tx, col, row, text};

use crate::{
    RuneShellState,
    shell::{luau_root::display_capped as capped, root::ActiveRoot},
    state::ShellLayout,
};

pub(crate) const REPO_LIST: &str = "repository-rows";
pub(crate) const REPO_SCROLLER: &str = "client-list-repository-rows";
pub(crate) const REPO_ROW_HEIGHT: f32 = 72.0;
pub(crate) const REPO_ADD_SLOT: &str = "native/repository-add";

const GONE: &str = "The destination project is no longer listed.";
const REVOKED: &str = "Folder access is no longer available.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FolderStatus {
    Choosing,
    Adding,
    Added,
    DestinationGone,
    AccessRevoked,
    ChooserFailed,
    ImportFailed,
}

#[derive(Clone, Default)]
pub(crate) enum Flow {
    #[default]
    Idle,
    Choosing(FolderRequest),
    Adding(FolderRequest),
    Finished {
        status: FolderStatus,
        result: Result<String, String>,
    },
}

impl Flow {
    pub(crate) fn status(&self) -> Option<FolderStatus> {
        match self {
            Self::Idle => None,
            Self::Choosing(_) => Some(FolderStatus::Choosing),
            Self::Adding(_) => Some(FolderStatus::Adding),
            Self::Finished { status, .. } => Some(*status),
        }
    }

    fn failed(status: FolderStatus, message: impl Into<String>) -> Self {
        Self::Finished {
            status,
            result: Err(message.into()),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FolderRequest {
    id: String,
    project: ProjectId,
    installation: Option<u64>,
}

fn root_installation(state: &RuneShellState) -> Option<u64> {
    match &state.window_root {
        ActiveRoot::Bundled => None,
        ActiveRoot::Installed { installation, .. } => Some(*installation),
    }
}

pub(crate) fn supports_folder(state: &RuneShellState) -> bool {
    state.local_repo_folders_available
        && !state.is_compact()
        && state.client_scope.is_none()
}

pub(crate) fn pending(state: &RuneShellState) -> bool {
    matches!(&state.local_repo_add, Flow::Choosing(request) | Flow::Adding(request)
        if root_installation(state) == request.installation)
}

pub(crate) fn choose_folder(
    state: &mut RuneShellState,
    tx: &mut Tx,
    project: ProjectId,
) {
    if !supports_folder(state)
        || pending(state)
        || !state.with_workspace(|ws| {
            ws.route() == &Route::Repositories
                && ws.synced.catalog.is_listed_project(&project)
        })
    {
        return;
    }
    let request = FolderRequest {
        id: uuid::Uuid::new_v4().to_string(),
        project,
        installation: root_installation(state),
    };
    state.local_repo_add = Flow::Choosing(request.clone());
    tx.open_folder(
        FileDialogOptions {
            title: "Choose a Git or Jujutsu repository".to_owned(),
            ..Default::default()
        },
        move |state: &mut RuneShellState, answer, _| {
            resolve_folder(
                state,
                &request,
                answer.map_err(|error| error.to_string()),
            );
        },
    );
}

fn resolve_folder(
    state: &mut RuneShellState,
    request: &FolderRequest,
    answer: Result<Option<PathBuf>, String>,
) {
    if !matches!(&state.local_repo_add, Flow::Choosing(ticket) if ticket == request)
    {
        return;
    }
    let folder = match answer {
        Ok(Some(folder)) => folder,
        Ok(None) => {
            state.local_repo_add = Flow::Idle;
            return;
        }
        Err(error) => {
            state.local_repo_add =
                Flow::failed(FolderStatus::ChooserFailed, error);
            return;
        }
    };
    if !supports_folder(state)
        || root_installation(state) != request.installation
    {
        state.local_repo_add =
            Flow::failed(FolderStatus::AccessRevoked, REVOKED);
        return;
    }
    if !state.with_workspace(|ws| {
        ws.synced.catalog.is_listed_project(&request.project)
    }) {
        state.local_repo_add =
            Flow::failed(FolderStatus::DestinationGone, GONE);
        return;
    }
    state
        .pending_workspace_events
        .push(WorkspaceEvent::AddLocalRepo {
            request: request.id.clone(),
            folder,
            project: request.project.clone(),
        });
    state.local_repo_add = Flow::Adding(request.clone());
}

pub(crate) fn finish(
    state: &mut RuneShellState,
    id: &str,
    result: &Result<String, String>,
) {
    let Flow::Adding(request) = &state.local_repo_add else {
        return;
    };
    if id != request.id {
        return;
    }
    if state.client_scope.is_some()
        || root_installation(state) != request.installation
    {
        state.local_repo_add = Flow::Idle;
        return;
    }
    state.local_repo_add = Flow::Finished {
        status: if result.is_ok() {
            FolderStatus::Added
        } else {
            FolderStatus::ImportFailed
        },
        result: result.clone(),
    };
}

fn add_local_folder(s: &RuneShellState, project: ProjectId, t: &Theme) -> El {
    pieces::btn_with(
        None,
        "Add local folder",
        None,
        BtnKind::Secondary,
        BtnSize::Base,
        pending(s),
        t,
    )
    .key("add-local-folder")
    .on_press_tx(move |state: &mut RuneShellState, tx| {
        choose_folder(state, tx, project.clone());
    })
}

pub(crate) fn repository_add_actions(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let add_btn =
        pieces::btn("Add a repository", BtnKind::Secondary, BtnSize::Base, t)
            .key("add-repository")
            .on_press(|state: &mut RuneShellState| {
                let steps = crate::plugins::plugin_setup_meta(state);
                state.update_workspace(|ws| ((), ws.pick_repos(&steps)));
            });
    let mut actions = row().w_full().justify_end().gap(sp(2.0));
    if supports_folder(s)
        && !layout.is_phone()
        && let Some(project) = s.selected_project()
    {
        actions = actions.child(add_local_folder(
            s,
            ProjectId::from(project.as_str()),
            t,
        ));
        let (message, color) = match &s.local_repo_add {
            Flow::Idle | Flow::Choosing(_) => (
                "Add an existing Git or Jujutsu checkout in place. A Git folder gets a colocated .jj directory.".to_owned(),
                t.muted,
            ),
            Flow::Adding(_) => ("Adding local repository…".to_owned(), t.muted),
            Flow::Finished {
                result: Ok(name), ..
            } => (format!("Added {name}"), t.green),
            Flow::Finished {
                result: Err(error),
                ..
            } => (format!("Could not add local folder: {error}"), t.red),
        };
        col()
            .w_full()
            .min_w(0.0)
            .gap(sp(2.0))
            .child(actions.child(add_btn))
            .child(
                text(message)
                    .key("local-repo-status")
                    .font(text_style(Type::CAPTION))
                    .color(color)
                    .wrap(),
            )
    } else {
        actions.child(add_btn)
    }
}

#[derive(Clone, Default)]
pub(crate) struct RepositoryOperations {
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

impl RepositoryOperations {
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

    pub(crate) fn begin(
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

    fn state_for(&self, repo: &Repo) -> Option<&OperationState> {
        self.rows
            .get(&repo.id)
            .filter(|op| op.scope.owner == repo.project)
            .map(|op| &op.state)
    }

    pub(crate) fn picker(&self) -> Option<&(RepoId, ProjectId)> {
        self.picker.as_ref()
    }

    pub(crate) fn set_picker(&mut self, picker: Option<(RepoId, ProjectId)>) {
        self.picker = picker;
    }

    pub(crate) fn pending(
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

    pub(crate) fn error(&self, repo: &Repo) -> Option<String> {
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

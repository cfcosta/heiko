//! The native repository chooser owns the folder and its requesting project.

use std::path::PathBuf;

use heiko_ui_client::{
    plan::{VirtualViewport, virtual_window},
    repository_add::{
        Action,
        Binding,
        CloneRow,
        CloneStatus,
        Progress,
        Status,
        View,
    },
};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, sp, text_style},
};
use heiko_ui_plugin::ProjectId;
use heiko_ui_state::{
    route::Route,
    setup::{CloneState, SetupStep},
    workspace::{AddTo, WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{El, FileDialogOptions, Tx, col, row, text};

use super::canonical_digest as digest;
use crate::{RuneShellState, shell::root::ActiveRoot, state::ShellLayout};

pub(super) const PROGRESS: &str = "repository-clone-progress";

const GONE: &str = "The destination project is no longer listed.";
const REVOKED: &str = "Folder access is no longer available.";

#[derive(Clone, Default)]
pub(crate) enum Flow {
    #[default]
    Idle,
    Choosing(FolderRequest),
    Adding(FolderRequest),
    Finished {
        status: Status,
        result: Result<String, String>,
    },
}

impl Flow {
    pub(super) fn status(&self) -> Option<Status> {
        match self {
            Self::Idle => None,
            Self::Choosing(_) => Some(Status::Choosing),
            Self::Adding(_) => Some(Status::Adding),
            Self::Finished { status, .. } => Some(*status),
        }
    }

    fn failed(status: Status, message: impl Into<String>) -> Self {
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
            state.local_repo_add = Flow::failed(Status::ChooserFailed, error);
            return;
        }
    };
    if !supports_folder(state)
        || root_installation(state) != request.installation
    {
        state.local_repo_add = Flow::failed(Status::AccessRevoked, REVOKED);
        return;
    }
    if !state.with_workspace(|ws| {
        ws.synced.catalog.is_listed_project(&request.project)
    }) {
        state.local_repo_add = Flow::failed(Status::DestinationGone, GONE);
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
            Status::Added
        } else {
            Status::ImportFailed
        },
        result: result.clone(),
    };
}

pub(super) struct Entry {
    view: View,
    project: Option<ProjectId>,
}

impl Entry {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        viewport: Option<&VirtualViewport>,
    ) -> Option<Self> {
        let catalog = &workspace.synced.catalog;
        let progressing = workspace.route() == &Route::Setup(SetupStep::Repos)
            && workspace.scoped_project_clones()
            && !workspace.project_add_clones.is_empty();
        let project = match workspace.route() {
            Route::Repositories => workspace
                .project
                .as_ref()
                .filter(|id| catalog.is_listed_project(id)),
            Route::Setup(SetupStep::Repos) if progressing => {
                match &workspace.adding_to {
                    AddTo::Project(project) => Some(project),
                    _ => return None,
                }
            }
            _ => return None,
        };
        let name = project
            .and_then(|id| catalog.project(id))
            .map(|project| display(&project.name));
        let revision = digest((project, root_installation(state)));
        let clones = project
            .filter(|_| progressing)
            .map(|project| capture_progress(workspace, project, viewport));
        Some(Self {
            view: View {
                revision,
                project: name,
                can_choose_folder: !progressing
                    && project.is_some()
                    && supports_folder(state)
                    && !pending(state),
                status: state.local_repo_add.status().filter(|status| {
                    !progressing
                        && (!matches!(
                            status,
                            Status::Choosing | Status::Adding
                        ) || pending(state))
                }),
                clones,
            },
            project: project.cloned(),
        })
    }

    pub(super) fn into_view(self) -> View {
        self.view
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.bind(binding.action.clone()).as_ref() == Some(binding)
    }

    pub(super) fn apply(
        self,
        state: &mut RuneShellState,
        tx: Option<&mut Tx>,
        action: Action,
    ) {
        match action {
            Action::Clone {} => {
                let steps = crate::plugins::plugin_setup_meta(state);
                state.update_workspace(|ws| {
                    let events = match self.project {
                        Some(project) => {
                            ws.pick_project_repos_scoped(project, &steps)
                        }
                        None => ws.new_project(&steps),
                    };
                    ((), events)
                });
            }
            Action::ChooseFolder {} => {
                if let (Some(project), Some(tx)) = (self.project, tx) {
                    choose_folder(state, tx, project);
                }
            }
            Action::RetryClone { row } => {
                state.update_workspace(|workspace| {
                    let name = workspace
                        .project_add_clones
                        .iter()
                        .find(|clone| digest(&clone.name) == row)
                        .map(|clone| clone.name.clone());
                    let event =
                        name.and_then(|name| workspace.retry_clone(&name));
                    ((), event.into_iter().collect())
                });
            }
        }
    }
}

fn capture_progress(
    workspace: &HeadlessWorkspace,
    project: &ProjectId,
    viewport: Option<&VirtualViewport>,
) -> Progress {
    let clones = &workspace.project_add_clones;
    let ids = clones
        .iter()
        .map(|clone| digest(&clone.name))
        .collect::<Vec<_>>();
    let revision = digest((project, &ids));
    let window = virtual_window(clones.len(), viewport, &revision, |anchor| {
        ids.iter().position(|id| id == anchor)
    });
    Progress {
        revision,
        count: clones.len(),
        start: window.start,
        anchor_index: window.anchor_index,
        destination_available: workspace
            .synced
            .catalog
            .is_listed_project(project),
        rows: window
            .range
            .map(|index| {
                let clone = &clones[index];
                let id = &ids[index];
                let (state, percent) = match &clone.state {
                    CloneState::Cloning { share, .. } => (
                        CloneStatus::Cloning,
                        (share.clamp(0.0, 1.0) * 100.0) as u8,
                    ),
                    CloneState::Ready => (CloneStatus::Ready, 100),
                    CloneState::Failed(_) => (CloneStatus::Failed, 0),
                };
                CloneRow {
                    id: id.clone(),
                    revision: digest((
                        project,
                        id,
                        workspace.project_clone_request(&clone.name),
                    )),
                    name: display(&clone.name),
                    percent,
                    state,
                }
            })
            .collect(),
    }
}

fn display(text: &str) -> String {
    super::display_capped(text, 128)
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

pub(super) fn repository_add_actions(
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
        && let Some(project) = &s.selected_project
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

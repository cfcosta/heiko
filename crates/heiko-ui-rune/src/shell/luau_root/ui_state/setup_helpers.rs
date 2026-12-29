//! Shared repository folder picker and repository operation helpers.

use std::{collections::BTreeMap, path::PathBuf};

use heiko_ui_client::bridge::state::setup::RepositoryStatus;
use heiko_ui_plugin::{RepoId, agents::work::RepositoryRegistration};
use heiko_ui_state::{
    RequestId,
    catalog::Catalog,
    route::Route,
    setup::ImportOutcome,
    workspace::{HostCommand, RepoAction, RepoOperation, WorkspaceEvent},
};

use crate::{
    RuneShellState,
    effect::ShellEffect,
    shell::luau_root::display_capped as capped,
};

pub(crate) const REPO_LIST: &str = "repository-rows";
pub(crate) const REPO_SCROLLER: &str = "client-list-repository-rows";
pub(crate) const REPO_ROW_HEIGHT: f32 = 72.0;

#[derive(Clone, Default)]
pub(crate) enum Flow {
    #[default]
    Idle,
    Choosing(FolderRequest),
    Adding(FolderRequest),
    Added,
    AccessRevoked,
    ChooserFailed,
    ImportFailed,
}

pub(crate) fn folder_status(state: &RuneShellState) -> Option<&'static str> {
    Some(match &state.local_repo_add {
        Flow::Idle => return None,
        Flow::Choosing(_) | Flow::Adding(_) if !pending(state) => return None,
        Flow::Choosing(_) => "choosing",
        Flow::Adding(_) => "adding",
        Flow::Added => "added",
        Flow::AccessRevoked => "access_revoked",
        Flow::ChooserFailed => "chooser_failed",
        Flow::ImportFailed => "import_failed",
    })
}

pub use crate::effect::FolderRequest;

pub(crate) fn supports_folder(state: &RuneShellState) -> bool {
    state.local_repo_folders_available()
        && !state.is_compact()
        && state.client_scope.is_none()
}

pub(crate) fn pending(state: &RuneShellState) -> bool {
    matches!(&state.local_repo_add, Flow::Choosing(request) | Flow::Adding(request)
        if state.window_root.installation() == request.installation)
}

pub(crate) fn choose_folder(state: &mut RuneShellState) -> Option<ShellEffect> {
    if !supports_folder(state)
        || pending(state)
        || !state.with_workspace(|ws| ws.route() == &Route::Repositories)
    {
        return None;
    }
    let request = FolderRequest {
        id: RequestId::fresh(),
        installation: state.window_root.installation(),
    };
    state.local_repo_add = Flow::Choosing(request.clone());
    Some(ShellEffect::OpenRepoFolderDialog {
        title: "Choose a Git or Jujutsu repository".to_owned(),
        request,
    })
}

pub(crate) fn resolve_folder(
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
        Err(_) => {
            state.local_repo_add = Flow::ChooserFailed;
            return;
        }
    };
    if !supports_folder(state)
        || state.window_root.installation() != request.installation
    {
        state.local_repo_add = Flow::AccessRevoked;
        return;
    }
    state
        .pending_workspace_events
        .push(WorkspaceEvent::AddLocalRepo {
            request: request.id,
            folder,
        });
    state.local_repo_add = Flow::Adding(request.clone());
}

pub(crate) fn finish(
    state: &mut RuneShellState,
    id: &RequestId,
    result: &ImportOutcome,
) {
    let Flow::Adding(request) = &state.local_repo_add else {
        return;
    };
    if *id != request.id {
        return;
    }
    if state.client_scope.is_some()
        || state.window_root.installation() != request.installation
    {
        state.local_repo_add = Flow::Idle;
        return;
    }
    state.local_repo_add = match result {
        ImportOutcome::Added => Flow::Added,
        ImportOutcome::Failed => Flow::ImportFailed,
    };
}

/// A queued click must still refer to the listing the person saw.
pub(crate) fn row_key(
    id: &RepoId,
    registration: RepositoryRegistration,
) -> String {
    crate::shell::luau_root::canonical_digest((id, registration))
}

#[derive(Clone, Default)]
pub(crate) struct RepositoryOperations {
    rows: BTreeMap<RepositoryRegistration, Operation>,
}

#[derive(Clone)]
enum Operation {
    Pending(RepoOperation),
    Failed(String),
}

impl RepositoryOperations {
    pub(crate) fn reconcile(&mut self, catalog: &Catalog) {
        self.rows.retain(|id, _| {
            catalog
                .registrations()
                .any(|(_, access)| access.registration == *id)
        });
    }

    pub(crate) fn finish(
        &mut self,
        scope: &RepoOperation,
        error: Option<&str>,
    ) {
        let Some(current) = self.rows.get_mut(&scope.registration) else {
            return;
        };
        if !matches!(&*current, Operation::Pending(op) if op == scope) {
            return;
        }
        if let Some(error) = error {
            *current = Operation::Failed(capped(error, 240));
        } else {
            self.rows.remove(&scope.registration);
        }
    }

    pub(crate) fn begin(
        &mut self,
        repository: RepoId,
        registration: RepositoryRegistration,
        action: RepoAction,
    ) -> WorkspaceEvent {
        let scope = RepoOperation {
            repository,
            registration,
            action,
            request: uuid::Uuid::new_v4(),
        };
        self.rows
            .insert(registration, Operation::Pending(scope.clone()));
        WorkspaceEvent::Command(HostCommand::Repository { scope })
    }

    pub(crate) fn status(
        &self,
        catalog: &Catalog,
        repo: &RepoId,
        registration: RepositoryRegistration,
    ) -> RepositoryStatus {
        use RepositoryStatus::*;
        let action =
            match (self.rows.get(&registration), catalog.maintenance.get(repo))
            {
                (Some(Operation::Pending(op)), _) => op.action,
                (_, Some(action)) => *action,
                (Some(Operation::Failed(error)), None) => {
                    return Failed {
                        message: error.clone(),
                    };
                }
                (None, None) => return Ready,
            };
        Pending {
            message: match action {
                RepoAction::Update => "Updating…",
                RepoAction::Remove => "Removing…",
            },
        }
    }
}

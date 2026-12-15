//! Host adapter and trusted confirmation slot for the scoped Workspace discard
//! prompt (#353).

use heiko_ui_client::workspace_discard::{
    Action,
    Binding,
    ChangeKind,
    DiscardPhase,
    RepoIdentity,
    ReviewedFile,
    View,
};
use heiko_ui_state::project_workspace::{
    ProjectWorkspaceIntent,
    ProjectWorkspaceSurface,
    WorkspaceDiscardScope,
};

use super::{
    canonical_digest as digest,
    display_capped as display,
    plugin_helpers::{
        CapturedWorkspace,
        capture_workspace_vm,
        confirm_if_current,
        discard_confirm_prompt,
        map_change_kind,
    },
};
use crate::RuneShellState;

#[derive(PartialEq)]
pub(super) struct WorkspaceDiscard {
    pub(super) view: View,
    expected_scope: Option<WorkspaceDiscardScope>,
}

impl WorkspaceDiscard {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let CapturedWorkspace {
            vm,
            project,
            snapshot_revision,
            discard_scope,
            ..
        } = capture_workspace_vm(
            state,
            Some(ProjectWorkspaceSurface::YourChanges),
        )?;
        let phase = if vm.confirming_discard && discard_scope.is_some() {
            DiscardPhase::Confirming
        } else {
            DiscardPhase::Idle
        };
        let can_offer = vm.can_discard && phase == DiscardPhase::Idle;
        let prompt = (phase == DiscardPhase::Confirming)
            .then(|| discard_confirm_prompt(&vm));
        let notice = vm
            .last_notice
            .as_deref()
            .filter(|n| !n.is_empty())
            .map(|n| display(n, 320));

        let repos: Vec<RepoIdentity> = discard_scope
            .as_ref()
            .map(|scope| {
                scope
                    .repo_identities
                    .iter()
                    .map(|(repo, id)| RepoIdentity {
                        repo: repo.clone(),
                        megamerge_commit_id: id.megamerge_commit_id.clone(),
                        wc_commit_id: id.wc_commit_id.clone(),
                        user_commits_above_megamerge: id
                            .user_commits_above_megamerge,
                    })
                    .collect()
            })
            .unwrap_or_default();

        let files: Vec<ReviewedFile> = discard_scope
            .as_ref()
            .map(|scope| {
                scope
                    .dirty_files
                    .iter()
                    .map(|(repo, path, kind, added, removed)| ReviewedFile {
                        repo: repo.clone(),
                        path: path.clone(),
                        kind: map_change_kind(
                            *kind,
                            ChangeKind::Added,
                            ChangeKind::Modified,
                            ChangeKind::Removed,
                        ),
                        added: *added,
                        removed: *removed,
                    })
                    .collect()
            })
            .unwrap_or_default();

        let user_commits_above_megamerge = discard_scope
            .as_ref()
            .map(|scope| scope.user_commits_above_megamerge)
            .unwrap_or(vm.user_commits_above_megamerge);
        let expected_scope = if phase == DiscardPhase::Confirming {
            discard_scope.clone()
        } else {
            None
        };

        let revision = digest((
            &project,
            snapshot_revision,
            phase,
            can_offer,
            &prompt,
            &notice,
            &repos,
            &files,
            user_commits_above_megamerge,
            &discard_scope,
        ));

        Some(Self {
            view: View {
                project,
                snapshot_revision,
                revision,
                phase,
                can_offer,
                prompt,
                notice,
                repos,
                files,
                user_commits_above_megamerge,
            },
            expected_scope,
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = Self::capture(state) else {
            return;
        };
        if !live.admits(binding) {
            return;
        }
        match &binding.action {
            Action::Offer { .. } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickDiscard,
                );
            }
            Action::Confirm { .. } => {
                if let Some(expected_scope) = &self.expected_scope {
                    confirm_if_current(
                        state,
                        &self.view.project,
                        self.view.snapshot_revision,
                        expected_scope,
                    );
                }
            }
            Action::Cancel { .. } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::CancelDiscard,
                );
            }
        }
    }
}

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
use heiko_ui_data::diff::ChangeKind as DataChangeKind;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::Theme,
};
use heiko_ui_state::{
    project_workspace::{
        ProjectWorkspaceIntent,
        ProjectWorkspaceSurface,
        ProjectWorkspaceViewModel,
        WorkspaceDiscardScope,
    },
    route::Route,
};
use rune::El;

use super::{canonical_digest as digest, display_capped as display};
use crate::{
    RuneShellState,
    state::{ShellLayout, resolve_workspace_project_id},
};

pub(super) const CONFIRM_SLOT: &str = "native/workspace-discard-confirm";

#[derive(PartialEq)]
pub(super) struct WorkspaceDiscard {
    pub(super) view: View,
    expected_scope: Option<WorkspaceDiscardScope>,
}

fn map_change_kind(kind: DataChangeKind) -> ChangeKind {
    match kind {
        DataChangeKind::Added => ChangeKind::Added,
        DataChangeKind::Modified => ChangeKind::Modified,
        DataChangeKind::Removed => ChangeKind::Removed,
    }
}

fn discard_confirm_prompt(vm: &ProjectWorkspaceViewModel) -> String {
    let files = vm.dirty_file_count;
    let repos = vm.dirty_repo_count;
    let saved = vm.user_commits_above_megamerge;
    let file_noun = if files == 1 { "file" } else { "files" };
    let saved_noun = if saved == 1 { "change" } else { "changes" };

    match (files > 0, saved > 0) {
        (true, true) if repos > 1 => format!(
            "Discard {files} {file_noun} across {repos} repositories and {saved} saved {saved_noun}?"
        ),
        (true, true) => {
            format!(
                "Discard {files} {file_noun} and {saved} saved {saved_noun}?"
            )
        }
        (true, false) if repos > 1 => {
            format!("Discard {files} {file_noun} across {repos} repositories?")
        }
        (true, false) => format!("Discard {files} {file_noun}?"),
        (false, true) => format!("Discard {saved} saved {saved_noun}?"),
        (false, false) => "Discard workspace changes?".to_owned(),
    }
}

fn confirm_if_current(
    state: &mut RuneShellState,
    expected_project: &str,
    expected_revision: u64,
    expected_scope: &WorkspaceDiscardScope,
) {
    let live_match = state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Workspace) {
            return false;
        }
        let Some(proj_id) = resolve_workspace_project_id(ws) else {
            return false;
        };
        if proj_id.0 != expected_project {
            return false;
        }
        let Some(snap) = ws.project_workspace(&proj_id) else {
            return false;
        };
        snap.revision == expected_revision
            && &snap.discard_scope() == expected_scope
    });
    let vm = crate::workspace_screen::view_model_for(state);
    if live_match && vm.confirming_discard {
        state
            .dispatch_project_workspace(ProjectWorkspaceIntent::ConfirmDiscard);
    } else if vm.confirming_discard {
        state.dispatch_project_workspace(ProjectWorkspaceIntent::CancelDiscard);
    }
}

impl WorkspaceDiscard {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let (is_workspace, snapshot_revision, discard_scope) = state
            .with_workspace(|ws| {
                let is_workspace = matches!(ws.route(), Route::Workspace);
                let snap = resolve_workspace_project_id(ws)
                    .and_then(|id| ws.project_workspace(&id));
                let rev = snap.map(|s| s.revision).unwrap_or(0);
                let scope = snap.map(|s| s.discard_scope());
                (is_workspace, rev, scope)
            });
        if !is_workspace {
            return None;
        }

        let vm = crate::workspace_screen::view_model_for(state);
        if vm.surface != ProjectWorkspaceSurface::YourChanges {
            return None;
        }

        let project = vm
            .project
            .as_ref()
            .map(|id| id.0.clone())
            .unwrap_or_default();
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
                        kind: map_change_kind(*kind),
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
        let has_confirm_slot = phase == DiscardPhase::Confirming;
        let expected_scope = if has_confirm_slot {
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
            has_confirm_slot,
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
                has_confirm_slot,
            },
            expected_scope,
        })
    }

    pub(super) fn draw_confirm_slot(
        &self,
        layout: ShellLayout,
        theme: &Theme,
    ) -> Option<El> {
        if !self.view.has_confirm_slot {
            return None;
        }
        let expected_scope = self.expected_scope.clone()?;
        let expected_project = self.view.project.clone();
        let expected_revision = self.view.snapshot_revision;
        let btn_sz = if layout.is_phone() {
            BtnSize::Touch
        } else {
            BtnSize::Base
        };
        Some(
            pieces::btn("Discard", BtnKind::Danger, btn_sz, theme)
                .key("ws-btn-confirm-discard")
                .label("Confirm discard")
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    confirm_if_current(
                        state,
                        &expected_project,
                        expected_revision,
                        &expected_scope,
                    );
                }),
        )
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
            Action::Cancel { .. } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::CancelDiscard,
                );
            }
        }
    }
}

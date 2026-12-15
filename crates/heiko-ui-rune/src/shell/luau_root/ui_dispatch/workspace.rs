//! Direct dispatch handler for workspace & diff screens.

use heiko_agent::tool::RunId;
use heiko_ui_state::{
    project_workspace::{
        CombinedDiffLoadState,
        ConflictResolutionState,
        ManualConflictChoice,
        ProjectWorkspaceIntent,
        ProjectWorkspaceSurface,
        WorkspaceExtractOutcome,
        WorkspaceMoveFeedback,
        WorkspacePrimaryAction,
    },
    route::Route,
};
use rune::Tx;
use serde::Deserialize;

use super::super::{
    phone_layout,
    plugin_helpers::{
        CapturedWorkspace,
        capture_workspace_vm,
        map_model_ref,
        map_provider_model_ref,
    },
};
use crate::{RuneShellState, state::resolve_workspace_project_id};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ManualChoicePayload {
    WorkingCopy,
    KeepPresent,
    Delete,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WorkspaceDispatchEvent {
    // Workspace rail
    WorkspaceToggleExclude {
        project: String,
        snapshot_revision: u64,
        run: String,
    },
    WorkspaceOpenRun {
        project: String,
        run: String,
    },
    WorkspaceRebaseRun {
        project: String,
        snapshot_revision: u64,
        run: String,
    },
    WorkspaceCancelQueuedRoute {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceRetryRefresh {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceUpdateFromMain {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceResolveWithAgent {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceOpenTerminal {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceLaunchTerminal {
        project: String,
        snapshot_revision: u64,
        #[serde(default)]
        repo: Option<String>,
    },
    WorkspaceCloseTerminalPicker {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceOpenEditor {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceAddRepositories {
        project: String,
    },

    // Workspace diff
    WorkspaceDiffSetRepoFilter {
        project: String,
        snapshot_revision: u64,
        #[serde(default)]
        repo: Option<String>,
    },
    WorkspaceDiffSetRunFilter {
        project: String,
        snapshot_revision: u64,
        #[serde(default)]
        run: Option<String>,
    },
    WorkspaceDiffClearFilters {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceDiffSelectFile {
        project: String,
        snapshot_revision: u64,
        repo: String,
        path: String,
    },
    WorkspaceDiffRetryFileDiff {
        project: String,
        snapshot_revision: u64,
        repo: String,
        path: String,
    },

    // Workspace conflicts
    WorkspaceConflictsExcludeRun {
        project: String,
        snapshot_revision: u64,
        run: String,
    },
    WorkspaceConflictsApplyManualResolution {
        project: String,
        snapshot_revision: u64,
        repo: String,
        path: String,
        choice: ManualChoicePayload,
    },
    WorkspaceConflictsResolveWithAgent {
        project: String,
        snapshot_revision: u64,
        provider: String,
        model: String,
        effort: String,
        speed: String,
    },
    WorkspaceConflictsOpenInEditor {
        project: String,
        snapshot_revision: u64,
        repo: String,
        path: String,
    },

    // Workspace move
    WorkspaceMovePickTargetRun {
        project: String,
        snapshot_revision: u64,
        run: String,
    },
    WorkspaceMoveToRun {
        project: String,
        snapshot_revision: u64,
        target_run: String,
    },
    WorkspaceMoveStartNewRun {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceMoveChooseDependencyFork {
        project: String,
        snapshot_revision: u64,
        parent_run: String,
    },
    WorkspaceMoveChooseDependencyMove {
        project: String,
        snapshot_revision: u64,
        target_run: String,
    },
    WorkspaceMoveDismissDependency {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceMoveCancelQueuedRoute {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceMoveClickDiscard {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceMoveConfirmDiscard {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceMoveCancelDiscard {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceMoveSelectDirtyFile {
        project: String,
        snapshot_revision: u64,
        repo: String,
        path: String,
    },
    WorkspaceMoveOpenDirtyInEditor {
        project: String,
        snapshot_revision: u64,
        repo: String,
        path: String,
    },

    // Workspace extract
    WorkspaceExtractStart {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceExtractOpenCreatedRun {
        project: String,
        run: String,
    },

    // Workspace discard
    WorkspaceDiscardOffer {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceDiscardConfirm {
        project: String,
        snapshot_revision: u64,
    },
    WorkspaceDiscardCancel {
        project: String,
        snapshot_revision: u64,
    },
}

fn matches_snapshot(
    cap: &CapturedWorkspace,
    project: &str,
    snapshot_revision: u64,
) -> bool {
    cap.project == project && cap.snapshot_revision == snapshot_revision
}

fn can_launch_desktop(state: &RuneShellState) -> bool {
    state.supports_client_workspace_terminal() && !phone_layout(state)
}

/// Attempts to parse and apply a workspace/diff direct dispatch payload.
/// Returns `true` if the payload matched a workspace event kind (whether
/// applied or rejected as stale).
pub(super) fn try_apply(
    state: &mut RuneShellState,
    _tx: Option<&mut Tx>,
    value: &serde_json::Value,
) -> bool {
    let Ok(event) =
        serde_json::from_value::<WorkspaceDispatchEvent>(value.clone())
    else {
        return false;
    };

    match event {
        WorkspaceDispatchEvent::WorkspaceToggleExclude {
            project,
            snapshot_revision,
            run,
        } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.runs.iter().any(|r| r.run.0.as_ref() == run.as_str())
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ToggleExclude {
                        run: RunId(run.into()),
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceOpenRun { project, run } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            let known = cap
                .vm
                .runs
                .iter()
                .any(|r| r.run.0.as_ref() == run.as_str())
                || matches!(
                    &cap.vm.move_feedback,
                    Some(WorkspaceMoveFeedback::Applied { target_run })
                        if target_run.0.as_ref() == run.as_str()
                )
                || matches!(
                    &cap.vm.extract_outcome,
                    Some(WorkspaceExtractOutcome::Created { run: created, .. })
                        if created.0.as_ref() == run.as_str()
                );
            if cap.project == project && known {
                state.navigate_workspace(Route::Run(RunId(run.into())));
            }
        }
        WorkspaceDispatchEvent::WorkspaceRebaseRun {
            project,
            snapshot_revision,
            run,
        } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            let allowed = matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.runs.iter().any(|r| {
                    r.run.0.as_ref() == run.as_str()
                        && !r.effective_excluded
                        && !r.main_conflict_paths.is_empty()
                });
            if allowed {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickRebaseConflictedRun {
                        run: RunId(run.into()),
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceCancelQueuedRoute {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            let has_queued = cap.vm.queued_route.is_some()
                || cap.vm.runs.iter().any(|r| r.queued_route.is_some());
            if matches_snapshot(&cap, &project, snapshot_revision) && has_queued
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::CancelQueuedRoute,
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceRetryRefresh {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && !cap.vm.repo_errors.is_empty()
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::RetryRefresh,
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceUpdateFromMain {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.snapshot_loaded
                && cap.vm.surface != ProjectWorkspaceSurface::EmptyNoRepos
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickUpdateFromMain,
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceResolveWithAgent {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.primary_action
                    == Some(WorkspacePrimaryAction::ResolveConflicts)
                && !cap.vm.resolving_with_agent
            {
                let model = state.active_model_choice();
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickResolveWithAgent { model },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceOpenTerminal {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && can_launch_desktop(state)
                && cap.vm.snapshot_loaded
                && cap.vm.surface != ProjectWorkspaceSurface::EmptyNoRepos
            {
                let intent = if cap.vm.repo_names.len() > 1 {
                    ProjectWorkspaceIntent::ToggleTerminalPicker
                } else {
                    ProjectWorkspaceIntent::ClickOpenTerminal { repo: None }
                };
                state.dispatch_project_workspace(intent);
            }
        }
        WorkspaceDispatchEvent::WorkspaceLaunchTerminal {
            project,
            snapshot_revision,
            repo,
        } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            let repo_valid = repo
                .as_ref()
                .is_none_or(|name| cap.vm.repo_names.contains(name));
            if matches_snapshot(&cap, &project, snapshot_revision)
                && can_launch_desktop(state)
                && cap.vm.terminal_picker_open
                && cap.vm.repo_names.len() > 1
                && repo_valid
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickOpenTerminal { repo },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceCloseTerminalPicker {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.terminal_picker_open
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::CloseTerminalPicker,
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceOpenEditor {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && can_launch_desktop(state)
                && cap.vm.snapshot_loaded
                && !matches!(
                    cap.vm.surface,
                    ProjectWorkspaceSurface::EmptyNoRepos
                        | ProjectWorkspaceSurface::Conflicts
                )
            {
                let file =
                    if cap.vm.surface == ProjectWorkspaceSurface::YourChanges {
                        None
                    } else {
                        cap.vm.selected_file
                    };
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickOpenInEditor { file },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceAddRepositories { project } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::EmptyNoRepos),
            ) else {
                return true;
            };
            if cap.project == project {
                state.navigate_workspace(Route::Repositories);
            }
        }

        // Workspace diff
        WorkspaceDispatchEvent::WorkspaceDiffSetRepoFilter {
            project,
            snapshot_revision,
            repo,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::CombinedDiff),
            ) else {
                return true;
            };
            let repo_valid = repo
                .as_ref()
                .is_none_or(|name| cap.vm.repo_names.contains(name));
            if matches_snapshot(&cap, &project, snapshot_revision) && repo_valid
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::SetRepoFilter(repo),
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceDiffSetRunFilter {
            project,
            snapshot_revision,
            run,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::CombinedDiff),
            ) else {
                return true;
            };
            let run_valid = run.as_ref().is_none_or(|id| {
                cap.vm.runs.iter().any(|row| {
                    !row.effective_excluded && row.run.0.as_ref() == id.as_str()
                })
            });
            if matches_snapshot(&cap, &project, snapshot_revision) && run_valid
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::SetRunFilter(
                        run.map(|id| RunId(id.into())),
                    ),
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceDiffClearFilters {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::CombinedDiff),
            ) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && (cap.vm.repo_filter.is_some() || cap.vm.run_filter.is_some())
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClearFilters,
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceDiffSelectFile {
            project,
            snapshot_revision,
            repo,
            path,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::CombinedDiff),
            ) else {
                return true;
            };
            let visible = cap
                .vm
                .visible_combined_files
                .iter()
                .any(|f| f.repo == repo && f.path == path);
            if matches_snapshot(&cap, &project, snapshot_revision) && visible {
                let is_selected = cap
                    .vm
                    .selected_file
                    .as_ref()
                    .is_some_and(|(r, p)| *r == repo && *p == path);
                let next = if is_selected {
                    None
                } else {
                    Some((repo, path))
                };
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::SelectFile(next),
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceDiffRetryFileDiff {
            project,
            snapshot_revision,
            repo,
            path,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::CombinedDiff),
            ) else {
                return true;
            };
            let visible = cap
                .vm
                .visible_combined_files
                .iter()
                .any(|f| f.repo == repo && f.path == path);
            let selected = cap
                .vm
                .selected_file
                .as_ref()
                .is_some_and(|(r, p)| *r == repo && *p == path);
            let retryable = matches!(
                cap.vm.selected_diff_state,
                Some(
                    CombinedDiffLoadState::Unavailable { .. }
                        | CombinedDiffLoadState::Failed { .. }
                )
            );
            if matches_snapshot(&cap, &project, snapshot_revision)
                && visible
                && selected
                && retryable
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::RetryFileDiff { repo, path },
                );
            }
        }

        // Workspace conflicts
        WorkspaceDispatchEvent::WorkspaceConflictsExcludeRun {
            project,
            snapshot_revision,
            run,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::Conflicts),
            ) else {
                return true;
            };
            let colliding = cap.vm.conflicts.iter().any(|c| {
                c.colliding_runs
                    .iter()
                    .any(|id| id.0.as_ref() == run.as_str())
            });
            if matches_snapshot(&cap, &project, snapshot_revision) && colliding
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ToggleExclude {
                        run: RunId(run.into()),
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceConflictsApplyManualResolution {
            project,
            snapshot_revision,
            repo,
            path,
            choice,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::Conflicts),
            ) else {
                return true;
            };
            let matching_conflict = cap
                .vm
                .conflicts
                .iter()
                .find(|c| c.repo == repo && c.path == path);
            let Some(conflict) = matching_conflict else {
                return true;
            };
            let mapped = match (conflict.resolution_state, choice) {
                (
                    ConflictResolutionState::ReadyToApply,
                    ManualChoicePayload::WorkingCopy,
                ) => Some(ManualConflictChoice::WorkingCopy),
                (
                    ConflictResolutionState::MarkerlessNeedsChoice,
                    ManualChoicePayload::KeepPresent,
                ) => Some(ManualConflictChoice::KeepPresent),
                (
                    ConflictResolutionState::MarkerlessNeedsChoice,
                    ManualChoicePayload::Delete,
                ) => Some(ManualConflictChoice::Delete),
                _ => None,
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && let Some(mapped) = mapped
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ApplyManualResolution {
                        repo,
                        path,
                        choice: mapped,
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceConflictsResolveWithAgent {
            project,
            snapshot_revision,
            provider,
            model,
            effort,
            speed,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::Conflicts),
            ) else {
                return true;
            };
            let live_choice = state.active_model_choice();
            let (live_provider, live_model) =
                map_provider_model_ref(&live_choice, |p, m| (p, m));
            let (_, live_effort, live_speed) =
                map_model_ref(&live_choice, |m, e, s| (m, e, s));
            if matches_snapshot(&cap, &project, snapshot_revision)
                && !cap.vm.resolving_with_agent
                && !cap.vm.conflicts.is_empty()
                && live_provider == provider
                && live_model == model
                && live_effort == effort
                && live_speed == speed
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickResolveWithAgent {
                        model: live_choice,
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceConflictsOpenInEditor {
            project,
            snapshot_revision,
            repo,
            path,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::Conflicts),
            ) else {
                return true;
            };
            let exists = cap
                .vm
                .conflicts
                .iter()
                .any(|c| c.repo == repo && c.path == path);
            if matches_snapshot(&cap, &project, snapshot_revision)
                && can_launch_desktop(state)
                && exists
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickOpenInEditor {
                        file: Some((repo, path)),
                    },
                );
            }
        }

        // Workspace move
        WorkspaceDispatchEvent::WorkspaceMovePickTargetRun {
            project,
            snapshot_revision,
            run,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            let valid_target = cap.vm.runs.iter().any(|row| {
                !row.effective_excluded && row.run.0.as_ref() == run.as_str()
            });
            if matches_snapshot(&cap, &project, snapshot_revision)
                && valid_target
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::PickTargetRun(RunId(run.into())),
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveToRun {
            project,
            snapshot_revision,
            target_run,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            let target_matches = cap
                .vm
                .target_run
                .as_ref()
                .is_some_and(|r| r.0.as_ref() == target_run.as_str())
                && cap.vm.runs.iter().any(|row| {
                    !row.effective_excluded
                        && row.run.0.as_ref() == target_run.as_str()
                });
            if matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.can_move_to_run
                && target_matches
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickMoveToRun,
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveStartNewRun {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.can_start_new_run
            {
                let model = state.active_model_choice();
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickStartNewRun {
                        model,
                        request: None,
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveChooseDependencyFork {
            project,
            snapshot_revision,
            parent_run,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            let matches_dep =
                cap.vm.dependency_block.as_ref().is_some_and(|block| {
                    block
                        .blocking_runs
                        .first()
                        .is_some_and(|r| r.0.as_ref() == parent_run.as_str())
                });
            if matches_snapshot(&cap, &project, snapshot_revision)
                && matches_dep
            {
                let model = state.active_model_choice();
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ChooseDependencyFork {
                        parent_run: RunId(parent_run.into()),
                        model,
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveChooseDependencyMove {
            project,
            snapshot_revision,
            target_run,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            let matches_dep =
                cap.vm.dependency_block.as_ref().is_some_and(|block| {
                    block
                        .blocking_runs
                        .first()
                        .is_some_and(|r| r.0.as_ref() == target_run.as_str())
                });
            if matches_snapshot(&cap, &project, snapshot_revision)
                && matches_dep
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ChooseDependencyMove {
                        target_run: RunId(target_run.into()),
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveDismissDependency {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.dependency_block.is_some()
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::DismissDependency,
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveCancelQueuedRoute {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.queued_route.is_some()
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::CancelQueuedRoute,
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveClickDiscard {
            project,
            snapshot_revision,
        }
        | WorkspaceDispatchEvent::WorkspaceDiscardOffer {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.can_discard
                && !cap.vm.confirming_discard
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickDiscard,
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveConfirmDiscard {
            project,
            snapshot_revision,
        }
        | WorkspaceDispatchEvent::WorkspaceDiscardConfirm {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.confirming_discard
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ConfirmDiscard,
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveCancelDiscard {
            project,
            snapshot_revision,
        }
        | WorkspaceDispatchEvent::WorkspaceDiscardCancel {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            if matches_snapshot(&cap, &project, snapshot_revision)
                && cap.vm.confirming_discard
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::CancelDiscard,
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveSelectDirtyFile {
            project,
            snapshot_revision,
            repo,
            path,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            let exists = cap
                .vm
                .dirty_files
                .iter()
                .any(|f| f.repo == repo && f.path == path);
            if matches_snapshot(&cap, &project, snapshot_revision) && exists {
                let target = (repo, path);
                let next = if cap.vm.selected_file.as_ref() == Some(&target) {
                    None
                } else {
                    Some(target)
                };
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::SelectFile(next),
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveOpenDirtyInEditor {
            project,
            snapshot_revision,
            repo,
            path,
        } => {
            let Some(cap) = capture_workspace_vm(
                state,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) else {
                return true;
            };
            let exists = cap
                .vm
                .dirty_files
                .iter()
                .any(|f| f.repo == repo && f.path == path);
            if matches_snapshot(&cap, &project, snapshot_revision)
                && can_launch_desktop(state)
                && exists
            {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickOpenInEditor {
                        file: Some((repo, path)),
                    },
                );
            }
        }

        // Workspace extract
        WorkspaceDispatchEvent::WorkspaceExtractStart {
            project,
            snapshot_revision,
        } => {
            let Some(cap) = capture_workspace_vm(state, None) else {
                return true;
            };
            if !matches_snapshot(&cap, &project, snapshot_revision)
                || !cap.vm.can_start_new_run
                || project.is_empty()
            {
                return true;
            }
            let valid = state.with_workspace(|ws| {
                let Some(proj_id) = resolve_workspace_project_id(ws) else {
                    return false;
                };
                if proj_id.0 != project {
                    return false;
                }
                let rev_matches = ws
                    .project_workspace(&proj_id)
                    .is_some_and(|snap| snap.revision == snapshot_revision);
                let not_pending = ws
                    .project_workspace_view(&proj_id)
                    .is_none_or(|view| view.pending_extract.is_none());
                rev_matches && not_pending
            });
            if !valid {
                return true;
            }
            let model = state.active_model_choice();
            let request_id = uuid::Uuid::new_v4().to_string();
            state.dispatch_project_workspace(
                ProjectWorkspaceIntent::ClickStartNewRun {
                    model,
                    request: Some(request_id),
                },
            );
        }
        WorkspaceDispatchEvent::WorkspaceExtractOpenCreatedRun {
            project,
            run,
        } => {
            let matches_live = state.with_workspace(|ws| {
                let Some(proj_id) = resolve_workspace_project_id(ws) else {
                    return false;
                };
                if proj_id.0 != project {
                    return false;
                }
                ws.project_workspace_view(&proj_id).is_some_and(|view| {
                    matches!(
                        &view.extract_outcome,
                        Some(WorkspaceExtractOutcome::Created {
                            run: created,
                            ..
                        }) if created.0.as_ref() == run.as_str()
                    )
                })
            });
            if matches_live {
                state.navigate_workspace(Route::Run(RunId(run.into())));
            }
        }
    }

    true
}

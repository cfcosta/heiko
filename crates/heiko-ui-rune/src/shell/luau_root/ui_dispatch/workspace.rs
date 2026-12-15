//! Direct dispatch handler for workspace & diff screens, operating directly on
//! `ProjectWorkspaceSnapshot` + `RuneShellState::workspace_ui`.

use heiko_agent::tool::RunId;
use heiko_ui_plugin::ProjectId;
use heiko_ui_state::{
    project_workspace::{
        ConflictResolutionState,
        ManualConflictChoice,
        ProjectWorkspaceSnapshot,
        ProjectWorkspaceSurface,
    },
    route::Route,
    workspace::WorkspaceEvent,
};
use rune::Tx;
use serde::Deserialize;

use super::super::{
    phone_layout,
    plugin_helpers::{map_model_ref, map_provider_model_ref},
};
use crate::{
    RuneShellState,
    state::resolve_workspace_project_id,
    workspace_view::{
        ExtractOutcome,
        MoveFeedback,
        file_exists_on_surface,
        visible_combined_files,
    },
};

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

fn can_launch_desktop(state: &RuneShellState) -> bool {
    state.supports_client_workspace_terminal() && !phone_layout(state)
}

/// Captures the live `ProjectWorkspaceSnapshot` if on `Route::Workspace`,
/// `project` and `snapshot_revision` match, and (optionally) surface matches.
fn live_snapshot(
    state: &RuneShellState,
    project: &str,
    snapshot_revision: u64,
    required_surface: Option<ProjectWorkspaceSurface>,
) -> Option<(ProjectId, ProjectWorkspaceSnapshot)> {
    state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Workspace) {
            return None;
        }
        let proj_id = resolve_workspace_project_id(ws)?;
        if proj_id.0 != project {
            return None;
        }
        let snap = ws.project_workspace(&proj_id)?;
        if snap.revision != snapshot_revision {
            return None;
        }
        if required_surface.is_some_and(|expected| snap.surface() != expected) {
            return None;
        }
        Some((proj_id, snap.clone()))
    })
}

fn flush_commit_title(state: &mut RuneShellState, proj_id: &ProjectId) {
    state.workspace_commit_title.push_to_workspace(|v| {
        state
            .workspace_ui
            .entry(proj_id.clone())
            .or_default()
            .commit_title = crate::workspace_view::sanitize_single_line(&v);
    });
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
            if let Some((proj_id, snap)) =
                live_snapshot(state, &project, snapshot_revision, None)
                && snap.runs.iter().any(|r| r.run.0.as_ref() == run.as_str())
            {
                let run_id = RunId(run.into());
                let ui = state.workspace_ui_mut(proj_id);
                let next = !ui.effective_excluded(&snap, &run_id);
                ui.optimistic_excluded
                    .insert(run_id.clone(), (snap.revision, next));
                ui.sanitize(Some(&snap));
                state.pending_workspace_events.push(
                    WorkspaceEvent::SetRunWorkspaceExcluded {
                        project: snap.project,
                        run: run_id,
                        excluded: next,
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceOpenRun { project, run } => {
            let allowed = state.with_workspace(|ws| {
                if !matches!(ws.route(), Route::Workspace) {
                    return false;
                }
                let Some(proj_id) = resolve_workspace_project_id(ws) else {
                    return false;
                };
                if proj_id.0 != project {
                    return false;
                }
                let in_snap = ws.project_workspace(&proj_id).is_some_and(|s| {
                    s.runs.iter().any(|r| r.run.0.as_ref() == run.as_str())
                });
                let in_ui =
                    state.workspace_ui_for(&proj_id).is_some_and(|ui| {
                        matches!(
                            &ui.move_feedback,
                            Some(MoveFeedback::Applied { target_run })
                                if target_run.0.as_ref() == run.as_str()
                        ) || matches!(
                            &ui.extract_outcome,
                            Some(ExtractOutcome::Created { run: created, .. })
                                if created.0.as_ref() == run.as_str()
                        )
                    });
                in_snap || in_ui
            });
            if allowed {
                state.navigate_workspace(Route::Run(RunId(run.into())));
            }
        }
        WorkspaceDispatchEvent::WorkspaceRebaseRun {
            project,
            snapshot_revision,
            run,
        } => {
            if let Some((proj_id, snap)) =
                live_snapshot(state, &project, snapshot_revision, None)
            {
                let run_id = RunId(run.into());
                let excluded = state
                    .workspace_ui_for(&proj_id)
                    .is_some_and(|ui| ui.effective_excluded(&snap, &run_id));
                let has_main_conflict = snap
                    .origin_sync
                    .main_conflicted_runs
                    .iter()
                    .any(|(r, paths)| r == &run_id && !paths.is_empty());
                if !excluded
                    && snap.runs.iter().any(|r| r.run == run_id)
                    && has_main_conflict
                {
                    state.pending_workspace_events.push(
                        WorkspaceEvent::RebaseConflictedWorkspaceRun {
                            project: snap.project,
                            run: run_id,
                        },
                    );
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceCancelQueuedRoute {
            project,
            snapshot_revision,
        }
        | WorkspaceDispatchEvent::WorkspaceMoveCancelQueuedRoute {
            project,
            snapshot_revision,
        } => {
            if let Some((proj_id, snap)) =
                live_snapshot(state, &project, snapshot_revision, None)
            {
                let ui = state.workspace_ui_mut(proj_id);
                if ui.effective_queued_route(&snap).is_some() {
                    state.pending_workspace_events.push(
                        WorkspaceEvent::CancelQueuedWorkspaceRoute {
                            project: snap.project,
                        },
                    );
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceRetryRefresh {
            project,
            snapshot_revision,
        } => {
            if let Some((_, snap)) =
                live_snapshot(state, &project, snapshot_revision, None)
                && !snap.repo_errors.is_empty()
            {
                state.pending_workspace_events.push(
                    WorkspaceEvent::RefreshProjectWorkspace {
                        project: snap.project,
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceUpdateFromMain {
            project,
            snapshot_revision,
        } => {
            if let Some((_, snap)) =
                live_snapshot(state, &project, snapshot_revision, None)
                && snap.surface() != ProjectWorkspaceSurface::EmptyNoRepos
            {
                state.pending_workspace_events.push(
                    WorkspaceEvent::UpdateProjectFromMain {
                        project: snap.project,
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceResolveWithAgent {
            project,
            snapshot_revision,
        } => {
            if let Some((_, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::Conflicts),
            ) && !snap.resolving_with_agent
            {
                let model = state.active_model_choice();
                state.pending_workspace_events.push(
                    WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
                        project: snap.project,
                        model,
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceOpenTerminal {
            project,
            snapshot_revision,
        } => {
            if can_launch_desktop(state)
                && let Some((proj_id, snap)) =
                    live_snapshot(state, &project, snapshot_revision, None)
                && snap.surface() != ProjectWorkspaceSurface::EmptyNoRepos
            {
                let ui = state.workspace_ui_mut(proj_id);
                if snap.repo_names.len() > 1 {
                    ui.terminal_picker_open = !ui.terminal_picker_open;
                } else {
                    ui.terminal_picker_open = false;
                    state.pending_workspace_events.push(
                        WorkspaceEvent::OpenProjectTerminal {
                            project: snap.project,
                            repo: None,
                        },
                    );
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceLaunchTerminal {
            project,
            snapshot_revision,
            repo,
        } => {
            if can_launch_desktop(state)
                && let Some((proj_id, snap)) =
                    live_snapshot(state, &project, snapshot_revision, None)
                && snap.repo_names.len() > 1
                && repo
                    .as_ref()
                    .is_none_or(|name| snap.repo_names.contains(name))
            {
                let ui = state.workspace_ui_mut(proj_id);
                if ui.terminal_picker_open {
                    ui.terminal_picker_open = false;
                    state.pending_workspace_events.push(
                        WorkspaceEvent::OpenProjectTerminal {
                            project: snap.project,
                            repo,
                        },
                    );
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceCloseTerminalPicker {
            project,
            snapshot_revision,
        } => {
            if let Some((proj_id, _)) =
                live_snapshot(state, &project, snapshot_revision, None)
            {
                let ui = state.workspace_ui_mut(proj_id);
                ui.terminal_picker_open = false;
            }
        }
        WorkspaceDispatchEvent::WorkspaceOpenEditor {
            project,
            snapshot_revision,
        } => {
            if can_launch_desktop(state)
                && let Some((proj_id, snap)) =
                    live_snapshot(state, &project, snapshot_revision, None)
                && !matches!(
                    snap.surface(),
                    ProjectWorkspaceSurface::EmptyNoRepos
                        | ProjectWorkspaceSurface::Conflicts
                )
            {
                let file =
                    if snap.surface() == ProjectWorkspaceSurface::YourChanges {
                        None
                    } else {
                        state.workspace_ui_for(&proj_id).and_then(|ui| {
                            let rf = ui.sanitized_repo_filter(&snap);
                            let runf = ui.sanitized_run_filter(&snap);
                            ui.sanitized_selected_file(
                                &snap,
                                rf.as_deref(),
                                runf.as_ref(),
                            )
                        })
                    };
                state.pending_workspace_events.push(
                    WorkspaceEvent::OpenProjectInEditor {
                        project: snap.project,
                        file,
                    },
                );
            }
        }
        WorkspaceDispatchEvent::WorkspaceAddRepositories { project } => {
            let allowed = state.with_workspace(|ws| {
                if !matches!(ws.route(), Route::Workspace) {
                    return false;
                }
                let proj_id = ws.active_project_id();
                let snap =
                    proj_id.as_ref().and_then(|id| ws.project_workspace(id));
                match snap {
                    Some(s) => {
                        s.surface() == ProjectWorkspaceSurface::EmptyNoRepos
                            && s.project.0 == project
                    }
                    None => {
                        let repos_empty = proj_id.as_ref().is_none_or(|id| {
                            ws.synced.catalog.repos_of(id).is_empty()
                        });
                        repos_empty && project.is_empty()
                    }
                }
            });
            if allowed {
                state.navigate_workspace(Route::Repositories);
            }
        }

        // Workspace diff
        WorkspaceDispatchEvent::WorkspaceDiffSetRepoFilter {
            project,
            snapshot_revision,
            repo,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::CombinedDiff),
            ) && repo
                .as_ref()
                .is_none_or(|name| snap.repo_names.contains(name))
            {
                let ui = state.workspace_ui_mut(proj_id);
                ui.repo_filter = repo.clone();
                ui.sanitize(Some(&snap));
                state.observe_workspace_repository_filter(repo);
            }
        }
        WorkspaceDispatchEvent::WorkspaceDiffSetRunFilter {
            project,
            snapshot_revision,
            run,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::CombinedDiff),
            ) {
                let ui = state.workspace_ui_mut(proj_id);
                let run_valid = run.as_ref().is_none_or(|id| {
                    snap.runs.iter().any(|row| {
                        !ui.effective_excluded(&snap, &row.run)
                            && row.run.0.as_ref() == id.as_str()
                    })
                });
                if run_valid {
                    ui.run_filter = run.map(|id| RunId(id.into()));
                    ui.sanitize(Some(&snap));
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceDiffClearFilters {
            project,
            snapshot_revision,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::CombinedDiff),
            ) {
                let ui = state.workspace_ui_mut(proj_id);
                if ui.repo_filter.is_some() || ui.run_filter.is_some() {
                    ui.repo_filter = None;
                    ui.run_filter = None;
                    ui.sanitize(Some(&snap));
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceDiffSelectFile {
            project,
            snapshot_revision,
            repo,
            path,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::CombinedDiff),
            ) {
                let ui = state.workspace_ui_mut(proj_id);
                ui.sanitize(Some(&snap));
                let visible = visible_combined_files(
                    &snap,
                    ui.repo_filter.as_deref(),
                    ui.run_filter.as_ref(),
                )
                .into_iter()
                .any(|f| f.repo == repo && f.path == path);
                if visible {
                    let is_selected = ui
                        .selected_file
                        .as_ref()
                        .is_some_and(|(r, p)| *r == repo && *p == path);
                    if is_selected {
                        ui.selected_file = None;
                    } else {
                        ui.selected_file = Some((repo.clone(), path.clone()));
                        if let Some(ev) =
                            ui.request_combined_diff(&snap, (repo, path))
                        {
                            state.pending_workspace_events.push(ev);
                        }
                    }
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceDiffRetryFileDiff {
            project,
            snapshot_revision,
            repo,
            path,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::CombinedDiff),
            ) {
                let ui = state.workspace_ui_mut(proj_id);
                ui.sanitize(Some(&snap));
                let visible = file_exists_on_surface(
                    &snap,
                    ui.repo_filter.as_deref(),
                    ui.run_filter.as_ref(),
                    &repo,
                    &path,
                );
                let selected = ui
                    .selected_file
                    .as_ref()
                    .is_some_and(|(r, p)| *r == repo && *p == path);
                let retryable =
                    ui.loaded_diff_for(&snap, &repo, &path).is_none()
                        && ui.diff_outcome_for(&snap, &repo, &path).is_some();
                if visible && selected && retryable {
                    if let Some(ev) =
                        ui.request_combined_diff(&snap, (repo, path))
                    {
                        state.pending_workspace_events.push(ev);
                    }
                }
            }
        }

        // Workspace conflicts
        WorkspaceDispatchEvent::WorkspaceConflictsExcludeRun {
            project,
            snapshot_revision,
            run,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::Conflicts),
            ) {
                let colliding = snap.conflicts.iter().any(|c| {
                    c.colliding_runs
                        .iter()
                        .any(|id| id.0.as_ref() == run.as_str())
                });
                if colliding {
                    let run_id = RunId(run.into());
                    let ui = state.workspace_ui_mut(proj_id);
                    let next = !ui.effective_excluded(&snap, &run_id);
                    ui.optimistic_excluded
                        .insert(run_id.clone(), (snap.revision, next));
                    ui.sanitize(Some(&snap));
                    state.pending_workspace_events.push(
                        WorkspaceEvent::SetRunWorkspaceExcluded {
                            project: snap.project,
                            run: run_id,
                            excluded: next,
                        },
                    );
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceConflictsApplyManualResolution {
            project,
            snapshot_revision,
            repo,
            path,
            choice,
        } => {
            if let Some((_, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::Conflicts),
            ) && let Some(conflict) = snap
                .conflicts
                .iter()
                .find(|c| c.repo == repo && c.path == path)
            {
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
                if let Some(choice) = mapped {
                    state.pending_workspace_events.push(
                        WorkspaceEvent::ApplyManualWorkspaceResolution {
                            project: snap.project,
                            repo,
                            path,
                            choice,
                        },
                    );
                }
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
            if let Some((_, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::Conflicts),
            ) && !snap.resolving_with_agent
                && !snap.conflicts.is_empty()
            {
                let live_choice = state.active_model_choice();
                let (live_provider, live_model) =
                    map_provider_model_ref(&live_choice, |p, m| (p, m));
                let (_, live_effort, live_speed) =
                    map_model_ref(&live_choice, |m, e, s| (m, e, s));
                if live_provider == provider
                    && live_model == model
                    && live_effort == effort
                    && live_speed == speed
                {
                    state.pending_workspace_events.push(
                        WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
                            project: snap.project,
                            model: live_choice,
                        },
                    );
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceConflictsOpenInEditor {
            project,
            snapshot_revision,
            repo,
            path,
        } => {
            if can_launch_desktop(state)
                && let Some((_, snap)) = live_snapshot(
                    state,
                    &project,
                    snapshot_revision,
                    Some(ProjectWorkspaceSurface::Conflicts),
                )
                && snap
                    .conflicts
                    .iter()
                    .any(|c| c.repo == repo && c.path == path)
            {
                state.pending_workspace_events.push(
                    WorkspaceEvent::OpenProjectInEditor {
                        project: snap.project,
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
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) {
                let ui = state.workspace_ui_mut(proj_id);
                if snap.runs.iter().any(|row| {
                    !ui.effective_excluded(&snap, &row.run)
                        && row.run.0.as_ref() == run.as_str()
                }) {
                    ui.target_run = Some(RunId(run.into()));
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveToRun {
            project,
            snapshot_revision,
            target_run,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) {
                flush_commit_title(state, &proj_id);
                let ui = state.workspace_ui_mut(proj_id);
                ui.sanitize(Some(&snap));
                let resolved_target = ui.sanitized_target_run(&snap);
                if ui.can_act_on_dirty(&snap)
                    && let Some(target) = resolved_target
                    && target.0.as_ref() == target_run.as_str()
                {
                    let title = ui.commit_title.trim().to_owned();
                    let ev = ui.begin_move_to_run(&snap, target, title);
                    state.pending_workspace_events.push(ev);
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveStartNewRun {
            project,
            snapshot_revision,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) {
                flush_commit_title(state, &proj_id);
                let model = state.active_model_choice();
                let ui = state.workspace_ui_mut(proj_id);
                ui.sanitize(Some(&snap));
                if ui.can_act_on_dirty(&snap) {
                    let ev = ui.begin_extract(&snap, model, None);
                    if let WorkspaceEvent::StartRunFromWorkspace {
                        project: ref p,
                        request: Some(ref id),
                        ..
                    } = ev
                    {
                        state.pending_open_fork = Some((
                            Route::Workspace,
                            Some(p.clone()),
                            id.clone(),
                        ));
                    }
                    state.pending_workspace_events.push(ev);
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveChooseDependencyFork {
            project,
            snapshot_revision,
            parent_run,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) {
                flush_commit_title(state, &proj_id);
                let model = state.active_model_choice();
                let ui = state.workspace_ui_mut(proj_id);
                if ui.pending_move.is_none()
                    && ui.pending_extract.is_none()
                    && let Some(block) = ui.effective_dependency_block(&snap)
                    && block
                        .blocking_runs
                        .first()
                        .is_some_and(|r| r.0.as_ref() == parent_run.as_str())
                {
                    let typed = ui.commit_title.trim();
                    let title = if typed.is_empty() {
                        block.commit_title
                    } else {
                        typed.to_owned()
                    };
                    ui.had_dirty_or_queued = true;
                    let id = uuid::Uuid::new_v4().to_string();
                    state.pending_open_fork = Some((
                        Route::Workspace,
                        Some(snap.project.clone()),
                        id.clone(),
                    ));
                    state.pending_workspace_events.push(
                        WorkspaceEvent::ForkRunFromWorkspaceDependency {
                            project: snap.project,
                            parent_run: RunId(parent_run.into()),
                            title,
                            model,
                            request: Some(id),
                        },
                    );
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveChooseDependencyMove {
            project,
            snapshot_revision,
            target_run,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) {
                flush_commit_title(state, &proj_id);
                let ui = state.workspace_ui_mut(proj_id);
                if ui.pending_move.is_none()
                    && ui.pending_extract.is_none()
                    && let Some(block) = ui.effective_dependency_block(&snap)
                    && block
                        .blocking_runs
                        .first()
                        .is_some_and(|r| r.0.as_ref() == target_run.as_str())
                {
                    let typed = ui.commit_title.trim();
                    let title = if typed.is_empty() {
                        block.commit_title
                    } else {
                        typed.to_owned()
                    };
                    let target_id = RunId(target_run.into());
                    ui.target_run = Some(target_id.clone());
                    let ev = ui.begin_move_to_run(&snap, target_id, title);
                    state.pending_workspace_events.push(ev);
                }
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveDismissDependency {
            project,
            snapshot_revision,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) && state
                .workspace_ui_mut(proj_id)
                .effective_dependency_block(&snap)
                .is_some()
            {
                state.pending_workspace_events.push(
                    WorkspaceEvent::DismissWorkspaceDependency {
                        project: snap.project,
                    },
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
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) {
                let ui = state.workspace_ui_mut(proj_id);
                ui.sanitize(Some(&snap));
                if ui.can_act_on_dirty(&snap)
                    && !ui.confirming_discard_valid(&snap)
                {
                    ui.local_notice = None;
                    ui.confirming_discard = Some(snap.discard_scope());
                }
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
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) {
                let ui = state.workspace_ui_mut(proj_id);
                if let Some(scope) = ui.confirming_discard.take()
                    && ui.can_act_on_dirty(&snap)
                {
                    if scope == snap.discard_scope() {
                        state.pending_workspace_events.push(
                            WorkspaceEvent::DiscardWorkspaceEdits {
                                project: snap.project,
                                expected: Some(scope),
                            },
                        );
                    } else {
                        ui.local_notice = Some(
                            "Your changes updated \u{2014} review the latest changes before discarding."
                                .to_owned(),
                        );
                    }
                }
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
            if let Some((proj_id, _)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) {
                state.workspace_ui_mut(proj_id).confirming_discard = None;
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveSelectDirtyFile {
            project,
            snapshot_revision,
            repo,
            path,
        } => {
            if let Some((proj_id, snap)) = live_snapshot(
                state,
                &project,
                snapshot_revision,
                Some(ProjectWorkspaceSurface::YourChanges),
            ) && snap
                .dirty_files
                .iter()
                .any(|f| f.repo == repo && f.path == path)
            {
                let ui = state.workspace_ui_mut(proj_id);
                let target = (repo, path);
                ui.selected_file = if ui.selected_file.as_ref() == Some(&target)
                {
                    None
                } else {
                    Some(target)
                };
            }
        }
        WorkspaceDispatchEvent::WorkspaceMoveOpenDirtyInEditor {
            project,
            snapshot_revision,
            repo,
            path,
        } => {
            if can_launch_desktop(state)
                && let Some((_, snap)) = live_snapshot(
                    state,
                    &project,
                    snapshot_revision,
                    Some(ProjectWorkspaceSurface::YourChanges),
                )
                && snap
                    .dirty_files
                    .iter()
                    .any(|f| f.repo == repo && f.path == path)
            {
                state.pending_workspace_events.push(
                    WorkspaceEvent::OpenProjectInEditor {
                        project: snap.project,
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
            if !project.is_empty()
                && let Some((proj_id, snap)) = live_snapshot(
                    state,
                    &project,
                    snapshot_revision,
                    Some(ProjectWorkspaceSurface::YourChanges),
                )
            {
                flush_commit_title(state, &proj_id);
                let model = state.active_model_choice();
                let ui = state.workspace_ui_mut(proj_id);
                ui.sanitize(Some(&snap));
                if ui.can_act_on_dirty(&snap) && ui.pending_extract.is_none() {
                    let request_id = uuid::Uuid::new_v4().to_string();
                    let ev = ui.begin_extract(
                        &snap,
                        model,
                        Some(request_id.clone()),
                    );
                    state.pending_open_fork = Some((
                        Route::Workspace,
                        Some(snap.project),
                        request_id,
                    ));
                    state.pending_workspace_events.push(ev);
                }
            }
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
                state.workspace_ui_for(&proj_id).is_some_and(|view| {
                    matches!(
                        &view.extract_outcome,
                        Some(ExtractOutcome::Created { run: created, .. })
                            if created.0.as_ref() == run.as_str()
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

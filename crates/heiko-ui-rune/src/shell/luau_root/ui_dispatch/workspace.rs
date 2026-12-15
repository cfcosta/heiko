//! Direct dispatch handler for workspace & diff screens, operating directly on
//! `ProjectWorkspaceSnapshot` + `RuneShellState::workspace_ui`.

use heiko_agent::tool::RunId;
use heiko_ui_plugin::ProjectId;
use heiko_ui_state::{
    project_workspace::{
        ConflictResolutionState,
        ManualConflictChoice,
        ProjectWorkspaceSnapshot,
        ProjectWorkspaceSurface as Surface,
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
struct FileRef {
    repo: String,
    path: String,
}

#[derive(Debug, Deserialize)]
struct WorkspaceEnvelope {
    project: String,
    #[serde(flatten)]
    event: WorkspaceDispatchEvent,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(clippy::enum_variant_names)]
enum WorkspaceDispatchEvent {
    WorkspaceToggleExclude {
        snapshot_revision: u64,
        run: String,
    },
    WorkspaceOpenRun {
        run: String,
    },
    WorkspaceRebaseRun {
        snapshot_revision: u64,
        run: String,
    },
    #[serde(alias = "workspace_move_cancel_queued_route")]
    WorkspaceCancelQueuedRoute {
        snapshot_revision: u64,
    },
    WorkspaceRetryRefresh {
        snapshot_revision: u64,
    },
    WorkspaceUpdateFromMain {
        snapshot_revision: u64,
    },
    WorkspaceResolveWithAgent {
        snapshot_revision: u64,
    },
    WorkspaceOpenTerminal {
        snapshot_revision: u64,
    },
    WorkspaceLaunchTerminal {
        snapshot_revision: u64,
        #[serde(default)]
        repo: Option<String>,
    },
    WorkspaceCloseTerminalPicker {
        snapshot_revision: u64,
    },
    WorkspaceOpenEditor {
        snapshot_revision: u64,
    },
    WorkspaceAddRepositories,

    WorkspaceDiffSetRepoFilter {
        snapshot_revision: u64,
        #[serde(default)]
        repo: Option<String>,
    },
    WorkspaceDiffSetRunFilter {
        snapshot_revision: u64,
        #[serde(default)]
        run: Option<String>,
    },
    WorkspaceDiffClearFilters {
        snapshot_revision: u64,
    },
    WorkspaceDiffSelectFile {
        snapshot_revision: u64,
        #[serde(flatten)]
        file: FileRef,
    },
    WorkspaceDiffRetryFileDiff {
        snapshot_revision: u64,
        #[serde(flatten)]
        file: FileRef,
    },

    WorkspaceConflictsExcludeRun {
        snapshot_revision: u64,
        run: String,
    },
    WorkspaceConflictsApplyManualResolution {
        snapshot_revision: u64,
        #[serde(flatten)]
        file: FileRef,
        choice: ManualChoicePayload,
    },
    WorkspaceConflictsResolveWithAgent {
        snapshot_revision: u64,
        provider: String,
        model: String,
        effort: String,
        speed: String,
    },
    WorkspaceConflictsOpenInEditor {
        snapshot_revision: u64,
        #[serde(flatten)]
        file: FileRef,
    },

    WorkspaceMovePickTargetRun {
        snapshot_revision: u64,
        run: String,
    },
    WorkspaceMoveToRun {
        snapshot_revision: u64,
        target_run: String,
    },
    WorkspaceMoveStartNewRun {
        snapshot_revision: u64,
    },
    WorkspaceMoveChooseDependencyFork {
        snapshot_revision: u64,
        parent_run: String,
    },
    WorkspaceMoveChooseDependencyMove {
        snapshot_revision: u64,
        target_run: String,
    },
    WorkspaceMoveDismissDependency {
        snapshot_revision: u64,
    },
    #[serde(alias = "workspace_discard_offer")]
    WorkspaceMoveClickDiscard {
        snapshot_revision: u64,
    },
    #[serde(alias = "workspace_discard_confirm")]
    WorkspaceMoveConfirmDiscard {
        snapshot_revision: u64,
    },
    #[serde(alias = "workspace_discard_cancel")]
    WorkspaceMoveCancelDiscard {
        snapshot_revision: u64,
    },
    WorkspaceMoveSelectDirtyFile {
        snapshot_revision: u64,
        #[serde(flatten)]
        file: FileRef,
    },
    WorkspaceMoveOpenDirtyInEditor {
        snapshot_revision: u64,
        #[serde(flatten)]
        file: FileRef,
    },

    WorkspaceExtractStart {
        snapshot_revision: u64,
    },
    WorkspaceExtractOpenCreatedRun {
        run: String,
    },
}

fn can_launch_desktop(state: &RuneShellState) -> bool {
    state.supports_client_workspace_terminal() && !phone_layout(state)
}

fn live_snapshot(
    state: &RuneShellState,
    project: &str,
    rev: u64,
    surface: Option<Surface>,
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
        if snap.revision != rev || surface.is_some_and(|s| snap.surface() != s)
        {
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

fn toggle_run_excluded(
    state: &mut RuneShellState,
    proj_id: ProjectId,
    snap: ProjectWorkspaceSnapshot,
    run: String,
) {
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

fn resolve_dependency_title(
    state: &mut RuneShellState,
    proj_id: &ProjectId,
    snap: &ProjectWorkspaceSnapshot,
    expected_run: &str,
) -> Option<String> {
    flush_commit_title(state, proj_id);
    let ui = state.workspace_ui_mut(proj_id.clone());
    if ui.pending_move.is_some() || ui.pending_extract.is_some() {
        return None;
    }
    let block = ui.effective_dependency_block(snap)?;
    if block
        .blocking_runs
        .first()
        .is_none_or(|r| r.0.as_ref() != expected_run)
    {
        return None;
    }
    let typed = ui.commit_title.trim();
    Some(if typed.is_empty() {
        block.commit_title
    } else {
        typed.to_owned()
    })
}

fn begin_extract_run(
    state: &mut RuneShellState,
    proj_id: ProjectId,
    snap: ProjectWorkspaceSnapshot,
    explicit_request: bool,
) {
    flush_commit_title(state, &proj_id);
    let model = state.active_model_choice();
    let ui = state.workspace_ui_mut(proj_id);
    ui.sanitize(Some(&snap));
    if !ui.can_act_on_dirty(&snap)
        || (explicit_request && ui.pending_extract.is_some())
    {
        return;
    }
    let req_id = explicit_request.then(|| uuid::Uuid::new_v4().to_string());
    let ev = ui.begin_extract(&snap, model, req_id.clone());
    if let Some(id) = req_id {
        state.pending_open_fork =
            Some((Route::Workspace, Some(snap.project), id));
    } else if let WorkspaceEvent::StartRunFromWorkspace {
        project: ref p,
        request: Some(ref id),
        ..
    } = ev
    {
        state.pending_open_fork =
            Some((Route::Workspace, Some(p.clone()), id.clone()));
    }
    state.pending_workspace_events.push(ev);
}

fn open_file_in_editor(
    state: &mut RuneShellState,
    project: &str,
    rev: u64,
    surface: Surface,
    file: FileRef,
    exists: impl FnOnce(&ProjectWorkspaceSnapshot, &str, &str) -> bool,
) {
    if can_launch_desktop(state)
        && let Some((_, snap)) =
            live_snapshot(state, project, rev, Some(surface))
        && exists(&snap, &file.repo, &file.path)
    {
        state.pending_workspace_events.push(
            WorkspaceEvent::OpenProjectInEditor {
                project: snap.project,
                file: Some((file.repo, file.path)),
            },
        );
    }
}

/// Attempts to parse and apply a workspace/diff direct dispatch payload.
/// Returns `true` if the payload matched a workspace event kind (whether
/// applied or rejected as stale).
pub(super) fn try_apply(
    state: &mut RuneShellState,
    _tx: Option<&mut Tx>,
    value: &serde_json::Value,
) -> bool {
    let Ok(WorkspaceEnvelope { project, event }) =
        serde_json::from_value::<WorkspaceEnvelope>(value.clone())
    else {
        return false;
    };

    let snap =
        |st: &RuneShellState, rev, surf| live_snapshot(st, &project, rev, surf);
    let snap_on = |st: &RuneShellState, rev, surf| {
        live_snapshot(st, &project, rev, Some(surf))
    };

    use WorkspaceDispatchEvent as E;
    match event {
        E::WorkspaceToggleExclude {
            snapshot_revision: rev,
            run,
        } => {
            if let Some((pid, s)) = snap(state, rev, None)
                && s.runs.iter().any(|r| r.run.0.as_ref() == run.as_str())
            {
                toggle_run_excluded(state, pid, s, run);
            }
        }
        E::WorkspaceOpenRun { run } => {
            let allowed = state.with_workspace(|ws| {
                let Some(pid) = matches!(ws.route(), Route::Workspace)
                    .then(|| resolve_workspace_project_id(ws))
                    .flatten()
                    .filter(|id| id.0 == project)
                else {
                    return false;
                };
                let in_snap = ws.project_workspace(&pid).is_some_and(|s| {
                    s.runs.iter().any(|r| r.run.0.as_ref() == run.as_str())
                });
                let in_ui = state.workspace_ui_for(&pid).is_some_and(|ui| {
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
        E::WorkspaceRebaseRun {
            snapshot_revision: rev,
            run,
        } => {
            if let Some((pid, s)) = snap(state, rev, None) {
                let run_id = RunId(run.into());
                let excluded = state
                    .workspace_ui_for(&pid)
                    .is_some_and(|ui| ui.effective_excluded(&s, &run_id));
                let has_conflict = s
                    .origin_sync
                    .main_conflicted_runs
                    .iter()
                    .any(|(r, paths)| r == &run_id && !paths.is_empty());
                if !excluded
                    && s.runs.iter().any(|r| r.run == run_id)
                    && has_conflict
                {
                    state.pending_workspace_events.push(
                        WorkspaceEvent::RebaseConflictedWorkspaceRun {
                            project: s.project,
                            run: run_id,
                        },
                    );
                }
            }
        }
        E::WorkspaceCancelQueuedRoute {
            snapshot_revision: rev,
        } => {
            if let Some((pid, s)) = snap(state, rev, None)
                && state
                    .workspace_ui_mut(pid)
                    .effective_queued_route(&s)
                    .is_some()
            {
                state.pending_workspace_events.push(
                    WorkspaceEvent::CancelQueuedWorkspaceRoute {
                        project: s.project,
                    },
                );
            }
        }
        E::WorkspaceRetryRefresh {
            snapshot_revision: rev,
        } => {
            if let Some((_, s)) = snap(state, rev, None)
                && !s.repo_errors.is_empty()
            {
                state.pending_workspace_events.push(
                    WorkspaceEvent::RefreshProjectWorkspace {
                        project: s.project,
                    },
                );
            }
        }
        E::WorkspaceUpdateFromMain {
            snapshot_revision: rev,
        } => {
            if let Some((_, s)) = snap(state, rev, None)
                && s.surface() != Surface::EmptyNoRepos
            {
                state.pending_workspace_events.push(
                    WorkspaceEvent::UpdateProjectFromMain {
                        project: s.project,
                    },
                );
            }
        }
        E::WorkspaceResolveWithAgent {
            snapshot_revision: rev,
        } => {
            if let Some((_, s)) = snap_on(state, rev, Surface::Conflicts)
                && !s.resolving_with_agent
            {
                let model = state.active_model_choice();
                state.pending_workspace_events.push(
                    WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
                        project: s.project,
                        model,
                    },
                );
            }
        }
        E::WorkspaceOpenTerminal {
            snapshot_revision: rev,
        } => {
            if can_launch_desktop(state)
                && let Some((pid, s)) = snap(state, rev, None)
                && s.surface() != Surface::EmptyNoRepos
            {
                let ui = state.workspace_ui_mut(pid);
                if s.repo_names.len() > 1 {
                    ui.terminal_picker_open = !ui.terminal_picker_open;
                } else {
                    ui.terminal_picker_open = false;
                    state.pending_workspace_events.push(
                        WorkspaceEvent::OpenProjectTerminal {
                            project: s.project,
                            repo: None,
                        },
                    );
                }
            }
        }
        E::WorkspaceLaunchTerminal {
            snapshot_revision: rev,
            repo,
        } => {
            if can_launch_desktop(state)
                && let Some((pid, s)) = snap(state, rev, None)
                && s.repo_names.len() > 1
                && repo.as_ref().is_none_or(|n| s.repo_names.contains(n))
            {
                let ui = state.workspace_ui_mut(pid);
                if ui.terminal_picker_open {
                    ui.terminal_picker_open = false;
                    state.pending_workspace_events.push(
                        WorkspaceEvent::OpenProjectTerminal {
                            project: s.project,
                            repo,
                        },
                    );
                }
            }
        }
        E::WorkspaceCloseTerminalPicker {
            snapshot_revision: rev,
        } => {
            if let Some((pid, _)) = snap(state, rev, None) {
                state.workspace_ui_mut(pid).terminal_picker_open = false;
            }
        }
        E::WorkspaceOpenEditor {
            snapshot_revision: rev,
        } => {
            if can_launch_desktop(state)
                && let Some((pid, s)) = snap(state, rev, None)
                && !matches!(
                    s.surface(),
                    Surface::EmptyNoRepos | Surface::Conflicts
                )
            {
                let file = if s.surface() == Surface::YourChanges {
                    None
                } else {
                    state.workspace_ui_for(&pid).and_then(|ui| {
                        let rf = ui.sanitized_repo_filter(&s);
                        let runf = ui.sanitized_run_filter(&s);
                        ui.sanitized_selected_file(
                            &s,
                            rf.as_deref(),
                            runf.as_ref(),
                        )
                    })
                };
                state.pending_workspace_events.push(
                    WorkspaceEvent::OpenProjectInEditor {
                        project: s.project,
                        file,
                    },
                );
            }
        }
        E::WorkspaceAddRepositories => {
            let allowed = state.with_workspace(|ws| {
                if !matches!(ws.route(), Route::Workspace) {
                    return false;
                }
                let pid = ws.active_project_id();
                match pid.as_ref().and_then(|id| ws.project_workspace(id)) {
                    Some(s) => {
                        s.surface() == Surface::EmptyNoRepos
                            && s.project.0 == project
                    }
                    None => {
                        project.is_empty()
                            && pid.as_ref().is_none_or(|id| {
                                ws.synced.catalog.repos_of(id).is_empty()
                            })
                    }
                }
            });
            if allowed {
                state.navigate_workspace(Route::Repositories);
            }
        }

        // Workspace diff
        E::WorkspaceDiffSetRepoFilter {
            snapshot_revision: rev,
            repo,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::CombinedDiff)
                && repo.as_ref().is_none_or(|n| s.repo_names.contains(n))
            {
                let ui = state.workspace_ui_mut(pid);
                ui.repo_filter = repo.clone();
                ui.sanitize(Some(&s));
                state.observe_workspace_repository_filter(repo);
            }
        }
        E::WorkspaceDiffSetRunFilter {
            snapshot_revision: rev,
            run,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::CombinedDiff) {
                let ui = state.workspace_ui_mut(pid);
                let valid = run.as_ref().is_none_or(|id| {
                    s.runs.iter().any(|row| {
                        !ui.effective_excluded(&s, &row.run)
                            && row.run.0.as_ref() == id.as_str()
                    })
                });
                if valid {
                    ui.run_filter = run.map(|id| RunId(id.into()));
                    ui.sanitize(Some(&s));
                }
            }
        }
        E::WorkspaceDiffClearFilters {
            snapshot_revision: rev,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::CombinedDiff) {
                let ui = state.workspace_ui_mut(pid);
                if ui.repo_filter.is_some() || ui.run_filter.is_some() {
                    ui.repo_filter = None;
                    ui.run_filter = None;
                    ui.sanitize(Some(&s));
                }
            }
        }
        E::WorkspaceDiffSelectFile {
            snapshot_revision: rev,
            file: FileRef { repo, path },
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::CombinedDiff) {
                let ui = state.workspace_ui_mut(pid);
                ui.sanitize(Some(&s));
                let visible = visible_combined_files(
                    &s,
                    ui.repo_filter.as_deref(),
                    ui.run_filter.as_ref(),
                )
                .into_iter()
                .any(|f| f.repo == repo && f.path == path);
                if visible {
                    if ui
                        .selected_file
                        .as_ref()
                        .is_some_and(|(r, p)| *r == repo && *p == path)
                    {
                        ui.selected_file = None;
                    } else {
                        ui.selected_file = Some((repo.clone(), path.clone()));
                        if let Some(ev) =
                            ui.request_combined_diff(&s, (repo, path))
                        {
                            state.pending_workspace_events.push(ev);
                        }
                    }
                }
            }
        }
        E::WorkspaceDiffRetryFileDiff {
            snapshot_revision: rev,
            file: FileRef { repo, path },
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::CombinedDiff) {
                let ui = state.workspace_ui_mut(pid);
                ui.sanitize(Some(&s));
                let ok = file_exists_on_surface(
                    &s,
                    ui.repo_filter.as_deref(),
                    ui.run_filter.as_ref(),
                    &repo,
                    &path,
                ) && ui
                    .selected_file
                    .as_ref()
                    .is_some_and(|(r, p)| *r == repo && *p == path)
                    && ui.loaded_diff_for(&s, &repo, &path).is_none()
                    && ui.diff_outcome_for(&s, &repo, &path).is_some();
                if ok
                    && let Some(ev) = ui.request_combined_diff(&s, (repo, path))
                {
                    state.pending_workspace_events.push(ev);
                }
            }
        }

        // Workspace conflicts
        E::WorkspaceConflictsExcludeRun {
            snapshot_revision: rev,
            run,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::Conflicts)
                && s.conflicts.iter().any(|c| {
                    c.colliding_runs
                        .iter()
                        .any(|id| id.0.as_ref() == run.as_str())
                })
            {
                toggle_run_excluded(state, pid, s, run);
            }
        }
        E::WorkspaceConflictsApplyManualResolution {
            snapshot_revision: rev,
            file: FileRef { repo, path },
            choice,
        } => {
            if let Some((_, s)) = snap_on(state, rev, Surface::Conflicts)
                && let Some(c) = s
                    .conflicts
                    .iter()
                    .find(|c| c.repo == repo && c.path == path)
            {
                let mapped = match (c.resolution_state, choice) {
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
                            project: s.project,
                            repo,
                            path,
                            choice,
                        },
                    );
                }
            }
        }
        E::WorkspaceConflictsResolveWithAgent {
            snapshot_revision: rev,
            provider,
            model,
            effort,
            speed,
        } => {
            if let Some((_, s)) = snap_on(state, rev, Surface::Conflicts)
                && !s.resolving_with_agent
                && !s.conflicts.is_empty()
            {
                let live_choice = state.active_model_choice();
                let (lp, lm) =
                    map_provider_model_ref(&live_choice, |p, m| (p, m));
                let (_, le, ls) =
                    map_model_ref(&live_choice, |m, e, s| (m, e, s));
                if lp == provider && lm == model && le == effort && ls == speed
                {
                    state.pending_workspace_events.push(
                        WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
                            project: s.project,
                            model: live_choice,
                        },
                    );
                }
            }
        }
        E::WorkspaceConflictsOpenInEditor {
            snapshot_revision: rev,
            file,
        } => open_file_in_editor(
            state,
            &project,
            rev,
            Surface::Conflicts,
            file,
            |s, r, p| s.conflicts.iter().any(|c| c.repo == r && c.path == p),
        ),

        // Workspace move & extract
        E::WorkspaceMovePickTargetRun {
            snapshot_revision: rev,
            run,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::YourChanges) {
                let ui = state.workspace_ui_mut(pid);
                if s.runs.iter().any(|row| {
                    !ui.effective_excluded(&s, &row.run)
                        && row.run.0.as_ref() == run.as_str()
                }) {
                    ui.target_run = Some(RunId(run.into()));
                }
            }
        }
        E::WorkspaceMoveToRun {
            snapshot_revision: rev,
            target_run,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::YourChanges) {
                flush_commit_title(state, &pid);
                let ui = state.workspace_ui_mut(pid);
                ui.sanitize(Some(&s));
                if ui.can_act_on_dirty(&s)
                    && let Some(target) = ui.sanitized_target_run(&s)
                    && target.0.as_ref() == target_run.as_str()
                {
                    let title = ui.commit_title.trim().to_owned();
                    let ev = ui.begin_move_to_run(&s, target, title);
                    state.pending_workspace_events.push(ev);
                }
            }
        }
        E::WorkspaceMoveStartNewRun {
            snapshot_revision: rev,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::YourChanges) {
                begin_extract_run(state, pid, s, false);
            }
        }
        E::WorkspaceExtractStart {
            snapshot_revision: rev,
        } => {
            if !project.is_empty()
                && let Some((pid, s)) =
                    snap_on(state, rev, Surface::YourChanges)
            {
                begin_extract_run(state, pid, s, true);
            }
        }
        E::WorkspaceMoveChooseDependencyFork {
            snapshot_revision: rev,
            parent_run,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::YourChanges)
                && let Some(title) =
                    resolve_dependency_title(state, &pid, &s, &parent_run)
            {
                let model = state.active_model_choice();
                state.workspace_ui_mut(pid).had_dirty_or_queued = true;
                let id = uuid::Uuid::new_v4().to_string();
                state.pending_open_fork = Some((
                    Route::Workspace,
                    Some(s.project.clone()),
                    id.clone(),
                ));
                state.pending_workspace_events.push(
                    WorkspaceEvent::ForkRunFromWorkspaceDependency {
                        project: s.project,
                        parent_run: RunId(parent_run.into()),
                        title,
                        model,
                        request: Some(id),
                    },
                );
            }
        }
        E::WorkspaceMoveChooseDependencyMove {
            snapshot_revision: rev,
            target_run,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::YourChanges)
                && let Some(title) =
                    resolve_dependency_title(state, &pid, &s, &target_run)
            {
                let ui = state.workspace_ui_mut(pid);
                let target_id = RunId(target_run.into());
                ui.target_run = Some(target_id.clone());
                let ev = ui.begin_move_to_run(&s, target_id, title);
                state.pending_workspace_events.push(ev);
            }
        }
        E::WorkspaceMoveDismissDependency {
            snapshot_revision: rev,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::YourChanges)
                && state
                    .workspace_ui_mut(pid)
                    .effective_dependency_block(&s)
                    .is_some()
            {
                state.pending_workspace_events.push(
                    WorkspaceEvent::DismissWorkspaceDependency {
                        project: s.project,
                    },
                );
            }
        }
        E::WorkspaceMoveClickDiscard {
            snapshot_revision: rev,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::YourChanges) {
                let ui = state.workspace_ui_mut(pid);
                ui.sanitize(Some(&s));
                if ui.can_act_on_dirty(&s) && !ui.confirming_discard_valid(&s) {
                    ui.local_notice = None;
                    ui.confirming_discard = Some(s.discard_scope());
                }
            }
        }
        E::WorkspaceMoveConfirmDiscard {
            snapshot_revision: rev,
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::YourChanges) {
                let ui = state.workspace_ui_mut(pid);
                if let Some(scope) = ui.confirming_discard.take()
                    && ui.can_act_on_dirty(&s)
                {
                    if scope == s.discard_scope() {
                        state.pending_workspace_events.push(
                            WorkspaceEvent::DiscardWorkspaceEdits {
                                project: s.project,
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
        E::WorkspaceMoveCancelDiscard {
            snapshot_revision: rev,
        } => {
            if let Some((pid, _)) = snap_on(state, rev, Surface::YourChanges) {
                state.workspace_ui_mut(pid).confirming_discard = None;
            }
        }
        E::WorkspaceMoveSelectDirtyFile {
            snapshot_revision: rev,
            file: FileRef { repo, path },
        } => {
            if let Some((pid, s)) = snap_on(state, rev, Surface::YourChanges)
                && s.dirty_files
                    .iter()
                    .any(|f| f.repo == repo && f.path == path)
            {
                let ui = state.workspace_ui_mut(pid);
                let target = (repo, path);
                ui.selected_file = (ui.selected_file.as_ref() != Some(&target))
                    .then_some(target);
            }
        }
        E::WorkspaceMoveOpenDirtyInEditor {
            snapshot_revision: rev,
            file,
        } => open_file_in_editor(
            state,
            &project,
            rev,
            Surface::YourChanges,
            file,
            |s, r, p| s.dirty_files.iter().any(|f| f.repo == r && f.path == p),
        ),
        E::WorkspaceExtractOpenCreatedRun { run } => {
            let ok = state.with_workspace(|ws| {
                resolve_workspace_project_id(ws)
                    .filter(|id| id.0 == project)
                    .and_then(|id| state.workspace_ui_for(&id))
                    .is_some_and(|view| {
                        matches!(
                            &view.extract_outcome,
                            Some(ExtractOutcome::Created { run: created, .. })
                                if created.0.as_ref() == run.as_str()
                        )
                    })
            });
            if ok {
                state.navigate_workspace(Route::Run(RunId(run.into())));
            }
        }
    }

    true
}

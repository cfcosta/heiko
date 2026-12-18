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

use super::super::phone_layout;
use crate::{RuneShellState, state::resolve_workspace_project_id};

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
    WorkspaceOpenTerminal,
    WorkspaceLaunchTerminal {
        #[serde(default)]
        repo: Option<String>,
    },
    WorkspaceCloseTerminalPicker,
    WorkspaceOpenEditor,
    WorkspaceAddRepositories,

    WorkspaceDiffSetRepoFilter {
        #[serde(default)]
        repo: Option<String>,
    },
    WorkspaceDiffSetRunFilter {
        #[serde(default)]
        run: Option<String>,
    },
    WorkspaceDiffClearFilters,
    WorkspaceDiffSelectFile {
        #[serde(flatten)]
        file: FileRef,
    },
    WorkspaceDiffRetryFileDiff {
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
    },
    WorkspaceConflictsOpenInEditor {
        #[serde(flatten)]
        file: FileRef,
    },

    WorkspaceMovePickTargetRun {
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
    WorkspaceMoveClickDiscard,
    #[serde(alias = "workspace_discard_confirm")]
    WorkspaceMoveConfirmDiscard {
        snapshot_revision: u64,
    },
    #[serde(alias = "workspace_discard_cancel")]
    WorkspaceMoveCancelDiscard,
    WorkspaceMoveSelectDirtyFile {
        #[serde(flatten)]
        file: FileRef,
    },
    WorkspaceMoveOpenDirtyInEditor {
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
    rev: Option<u64>,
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
        if rev.is_some_and(|r| snap.revision != r)
            || surface.is_some_and(|s| snap.surface() != s)
        {
            return None;
        }
        Some((proj_id, snap.clone()))
    })
}

fn flush_commit_title(state: &mut RuneShellState, proj_id: &ProjectId) {
    state
        .edit_buffers
        .synced_mut(crate::SyncedField::WorkspaceCommitTitle)
        .push_to_workspace(|v| {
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
    surface: Surface,
    file: FileRef,
) {
    if can_launch_desktop(state)
        && let Some((_, snap)) =
            live_snapshot(state, project, None, Some(surface))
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

    use WorkspaceDispatchEvent as E;
    match event {
        E::WorkspaceToggleExclude {
            snapshot_revision: rev,
            run,
        } => {
            if let Some((pid, s)) = snap(state, Some(rev), None)
                && s.runs.iter().any(|r| r.run.0.as_ref() == run.as_str())
            {
                toggle_run_excluded(state, pid, s, run);
            }
        }
        E::WorkspaceOpenRun { run }
        | E::WorkspaceExtractOpenCreatedRun { run } => {
            if !run.is_empty() {
                state.navigate_workspace(Route::Run(RunId(run.into())));
            }
        }
        E::WorkspaceRebaseRun {
            snapshot_revision: rev,
            run,
        } => {
            if let Some((pid, s)) = snap(state, Some(rev), None) {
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
            if let Some((pid, s)) = snap(state, Some(rev), None)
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
            if let Some((_, s)) = snap(state, Some(rev), None)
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
            if let Some((_, s)) = snap(state, Some(rev), None)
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
        }
        | E::WorkspaceConflictsResolveWithAgent {
            snapshot_revision: rev,
        } => {
            if let Some((_, s)) =
                snap(state, Some(rev), Some(Surface::Conflicts))
                && !s.resolving_with_agent
                && !s.conflicts.is_empty()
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
        E::WorkspaceOpenTerminal => {
            if can_launch_desktop(state)
                && let Some((pid, s)) = snap(state, None, None)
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
        E::WorkspaceLaunchTerminal { repo } => {
            if can_launch_desktop(state)
                && let Some((pid, s)) = snap(state, None, None)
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
        E::WorkspaceCloseTerminalPicker => {
            if let Some((pid, _)) = snap(state, None, None) {
                state.workspace_ui_mut(pid).terminal_picker_open = false;
            }
        }
        E::WorkspaceOpenEditor => {
            if can_launch_desktop(state)
                && let Some((pid, s)) = snap(state, None, None)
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
            state.navigate_workspace(Route::Repositories);
        }

        // Workspace diff
        E::WorkspaceDiffSetRepoFilter { repo } => {
            if let Some((pid, s)) =
                snap(state, None, Some(Surface::CombinedDiff))
            {
                let ui = state.workspace_ui_mut(pid);
                ui.repo_filter = repo.clone();
                ui.sanitize(Some(&s));
                state.observe_workspace_repository_filter(repo);
            }
        }
        E::WorkspaceDiffSetRunFilter { run } => {
            if let Some((pid, s)) =
                snap(state, None, Some(Surface::CombinedDiff))
            {
                let ui = state.workspace_ui_mut(pid);
                ui.run_filter = run.map(|id| RunId(id.into()));
                ui.sanitize(Some(&s));
            }
        }
        E::WorkspaceDiffClearFilters => {
            if let Some((pid, s)) =
                snap(state, None, Some(Surface::CombinedDiff))
            {
                let ui = state.workspace_ui_mut(pid);
                ui.repo_filter = None;
                ui.run_filter = None;
                ui.sanitize(Some(&s));
            }
        }
        E::WorkspaceDiffSelectFile {
            file: FileRef { repo, path },
        } => {
            if let Some((pid, s)) =
                snap(state, None, Some(Surface::CombinedDiff))
            {
                let ui = state.workspace_ui_mut(pid);
                ui.sanitize(Some(&s));
                if ui
                    .selected_file
                    .as_ref()
                    .is_some_and(|(r, p)| *r == repo && *p == path)
                {
                    ui.selected_file = None;
                } else {
                    ui.selected_file = Some((repo.clone(), path.clone()));
                    if let Some(ev) = ui.request_combined_diff(&s, (repo, path))
                    {
                        state.pending_workspace_events.push(ev);
                    }
                }
            }
        }
        E::WorkspaceDiffRetryFileDiff {
            file: FileRef { repo, path },
        } => {
            if let Some((pid, s)) =
                snap(state, None, Some(Surface::CombinedDiff))
            {
                let ui = state.workspace_ui_mut(pid);
                ui.sanitize(Some(&s));
                if let Some(ev) = ui.request_combined_diff(&s, (repo, path)) {
                    state.pending_workspace_events.push(ev);
                }
            }
        }

        // Workspace conflicts
        E::WorkspaceConflictsExcludeRun {
            snapshot_revision: rev,
            run,
        } => {
            if let Some((pid, s)) =
                snap(state, Some(rev), Some(Surface::Conflicts))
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
            if let Some((_, s)) =
                snap(state, Some(rev), Some(Surface::Conflicts))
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
        E::WorkspaceConflictsOpenInEditor { file } => {
            open_file_in_editor(state, &project, Surface::Conflicts, file);
        }

        // Workspace move & extract
        E::WorkspaceMovePickTargetRun { run } => {
            if let Some((pid, _)) =
                snap(state, None, Some(Surface::YourChanges))
            {
                state.workspace_ui_mut(pid).target_run =
                    Some(RunId(run.into()));
            }
        }
        E::WorkspaceMoveToRun {
            snapshot_revision: rev,
            target_run,
        } => {
            if let Some((pid, s)) =
                snap(state, Some(rev), Some(Surface::YourChanges))
            {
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
            if let Some((pid, s)) =
                snap(state, Some(rev), Some(Surface::YourChanges))
            {
                begin_extract_run(state, pid, s, false);
            }
        }
        E::WorkspaceExtractStart {
            snapshot_revision: rev,
        } => {
            if !project.is_empty()
                && let Some((pid, s)) =
                    snap(state, Some(rev), Some(Surface::YourChanges))
            {
                begin_extract_run(state, pid, s, true);
            }
        }
        E::WorkspaceMoveChooseDependencyFork {
            snapshot_revision: rev,
            parent_run,
        } => {
            if let Some((pid, s)) =
                snap(state, Some(rev), Some(Surface::YourChanges))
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
            if let Some((pid, s)) =
                snap(state, Some(rev), Some(Surface::YourChanges))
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
            if let Some((pid, s)) =
                snap(state, Some(rev), Some(Surface::YourChanges))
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
        E::WorkspaceMoveClickDiscard => {
            if let Some((pid, s)) =
                snap(state, None, Some(Surface::YourChanges))
            {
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
            if let Some((pid, s)) =
                snap(state, Some(rev), Some(Surface::YourChanges))
            {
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
        E::WorkspaceMoveCancelDiscard => {
            if let Some((pid, _)) =
                snap(state, None, Some(Surface::YourChanges))
            {
                state.workspace_ui_mut(pid).confirming_discard = None;
            }
        }
        E::WorkspaceMoveSelectDirtyFile {
            file: FileRef { repo, path },
        } => {
            if let Some((pid, _)) =
                snap(state, None, Some(Surface::YourChanges))
            {
                let ui = state.workspace_ui_mut(pid);
                let target = (repo, path);
                ui.selected_file = (ui.selected_file.as_ref() != Some(&target))
                    .then_some(target);
            }
        }
        E::WorkspaceMoveOpenDirtyInEditor { file } => {
            open_file_in_editor(state, &project, Surface::YourChanges, file);
        }
    }

    true
}

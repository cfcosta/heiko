//! Projects `ProjectWorkspaceSnapshot` + ephemeral `WorkspaceUiState` directly
//! into `window.state` for `client/default/src/workspace-*.luau`.

use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::state::workspace::{
    OriginSyncState,
    WorkspaceConflictItem,
    WorkspaceConflictsState,
    WorkspaceDependencyBlock,
    WorkspaceDiffFile,
    WorkspaceDiffSelectedState,
    WorkspaceDiffState,
    WorkspaceDirtyFile,
    WorkspaceDiscardFile,
    WorkspaceDiscardRepo,
    WorkspaceDiscardState,
    WorkspaceExtractOutcome,
    WorkspaceExtractState,
    WorkspaceModelRef,
    WorkspaceMoveFeedback,
    WorkspaceMoveState,
    WorkspaceOmittedFile,
    WorkspaceQueuedRoute,
    WorkspaceQueuedSlip,
    WorkspaceRailRun,
    WorkspaceRailState,
    WorkspaceRepoError,
    WorkspaceRunLabel,
    WorkspaceTargetRun,
};
use heiko_ui_data::format::counted;
use heiko_ui_state::{
    project_workspace::{
        ConflictResolutionState,
        ProjectWorkspaceRun,
        ProjectWorkspaceSnapshot,
        ProjectWorkspaceSurface,
        WorkspaceRunStatus,
    },
    route::Route,
};
use serde_json::{Map, Value};

use super::{
    super::{
        display_capped as display,
        native_diff,
        plugin_helpers::{map_model_ref, map_provider_model_ref},
    },
    insert_view,
};
use crate::{
    RuneShellState,
    workspace_view::{
        DiffOutcome,
        ExtractOutcome,
        MoveFeedback,
        WorkspaceUiState,
        visible_combined_files,
    },
};

const MAX_DIFF_PREVIEW_LINES: usize = 24;
const MAX_DIFF_PREVIEW_CHARS: usize = 1200;

fn surface_str(surface: ProjectWorkspaceSurface) -> &'static str {
    match surface {
        ProjectWorkspaceSurface::EmptyNoRepos => "empty_no_repos",
        ProjectWorkspaceSurface::Conflicts => "conflicts",
        ProjectWorkspaceSurface::YourChanges => "your_changes",
        ProjectWorkspaceSurface::CombinedDiff => "combined_diff",
    }
}

fn primary_action_str(
    surface: ProjectWorkspaceSurface,
    snapshot_loaded: bool,
) -> Option<&'static str> {
    if !snapshot_loaded {
        return None;
    }
    match surface {
        ProjectWorkspaceSurface::EmptyNoRepos => None,
        ProjectWorkspaceSurface::Conflicts => Some("resolve_conflicts"),
        ProjectWorkspaceSurface::YourChanges => Some("move_to_run"),
        ProjectWorkspaceSurface::CombinedDiff => Some("open_terminal"),
    }
}

fn run_title_for(runs: &[ProjectWorkspaceRun], run_id: &RunId) -> String {
    let raw = runs
        .iter()
        .find(|row| &row.run == run_id)
        .map(|row| row.title.as_str())
        .filter(|title| !title.is_empty())
        .unwrap_or(run_id.0.as_ref());
    display(raw, 180)
}

fn dirty_repo_count(snap: &ProjectWorkspaceSnapshot) -> usize {
    snap.dirty_files
        .iter()
        .map(|f| f.repo.as_str())
        .filter(|r| !r.is_empty())
        .collect::<BTreeSet<_>>()
        .len()
}

fn discard_confirm_prompt(snap: &ProjectWorkspaceSnapshot) -> String {
    let files = snap.dirty_files.len();
    let repos = dirty_repo_count(snap);
    let saved = snap.user_commits_above_megamerge;
    let file_part = counted(files, "file");
    let saved_part = counted(saved, "saved change");

    match (files > 0, saved > 0) {
        (true, true) if repos > 1 => format!(
            "Discard {file_part} across {repos} repositories and {saved_part}?"
        ),
        (true, true) => format!("Discard {file_part} and {saved_part}?"),
        (true, false) if repos > 1 => {
            format!("Discard {file_part} across {repos} repositories?")
        }
        (true, false) => format!("Discard {file_part}?"),
        (false, true) => format!("Discard {saved_part}?"),
        (false, false) => "Discard workspace changes?".to_owned(),
    }
}

fn bounded_diff_preview(unified: &str) -> Option<String> {
    if unified.trim().is_empty() {
        return None;
    }
    let mut lines = Vec::new();
    let mut remaining = MAX_DIFF_PREVIEW_CHARS;
    let mut truncated = false;
    for line in unified.lines() {
        if lines.len() >= MAX_DIFF_PREVIEW_LINES || remaining == 0 {
            truncated = true;
            break;
        }
        let clean: String = line
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .take(remaining)
            .collect();
        remaining = remaining.saturating_sub(clean.chars().count() + 1);
        lines.push(clean);
    }
    if lines.is_empty() {
        return None;
    }
    if truncated {
        lines.push("\u{2026}".to_owned());
    }
    Some(lines.join("\n"))
}

fn notice_for(
    snap: &ProjectWorkspaceSnapshot,
    ui: &WorkspaceUiState,
) -> Option<String> {
    ui.local_notice
        .as_deref()
        .or(snap.last_notice.as_deref())
        .filter(|n| !n.is_empty())
        .map(|n| display(n, 320))
}

fn build_rail(
    snap: Option<&ProjectWorkspaceSnapshot>,
    ui: &WorkspaceUiState,
    project: &str,
    loading_repos: &[String],
    surface: ProjectWorkspaceSurface,
    can_launch: bool,
) -> WorkspaceRailState {
    let Some(s) = snap else {
        return WorkspaceRailState {
            project: project.to_owned(),
            surface: surface_str(surface),
            can_open_terminal: can_launch,
            can_open_editor: can_launch,
            repo_names: loading_repos.to_vec(),
            has_surface: surface != ProjectWorkspaceSurface::EmptyNoRepos,
            ..Default::default()
        };
    };

    let queued_route = ui.effective_queued_route(s);
    let mut included_run_count = 0usize;
    let runs: Vec<WorkspaceRailRun> = s
        .runs
        .iter()
        .map(|row| {
            let excluded = ui.effective_excluded(s, &row.run);
            if !excluded {
                included_run_count += 1;
            }
            let optimistic_pending = ui
                .optimistic_excluded
                .get(&row.run)
                .is_some_and(|(_, ex)| *ex != row.excluded);
            let status = match row.status {
                WorkspaceRunStatus::InProgress => "in_progress",
                WorkspaceRunStatus::InReview => "in_review",
            };
            let main_conflict_paths = s
                .origin_sync
                .main_conflicted_runs
                .iter()
                .find(|(r, _)| r == &row.run)
                .map(|(_, paths)| paths.clone())
                .unwrap_or_default();
            let queued_route = queued_route
                .filter(|q| q.target_run == row.run)
                .map(|q| WorkspaceQueuedRoute {
                    target_run: q.target_run.0.to_string(),
                    commit_title: display(&q.commit_title, 180),
                    file_count: q.file_count,
                });
            WorkspaceRailRun {
                id: row.run.0.to_string(),
                title: display(&row.title, 180),
                status,
                running: row.running,
                excluded,
                optimistic_pending,
                touched_repos: row.touched_repos.clone(),
                conflicted: row.conflicted,
                needs_rebase: s.origin_sync.un_rebased_runs.contains(&row.run),
                main_conflict_paths,
                queued_route,
            }
        })
        .collect();

    let repo_errors = s
        .repo_errors
        .iter()
        .map(|(repo, msg)| WorkspaceRepoError {
            repo: display(repo, 120),
            message: display(msg, 240),
        })
        .collect();
    let omitted_large_files = s
        .omitted_large_files
        .iter()
        .map(|f| WorkspaceOmittedFile {
            repo: f.repo.clone(),
            path: f.path.clone(),
            size: f.size,
            max_size: f.max_size,
        })
        .collect();
    let move_feedback = ui.move_feedback.as_ref().map(|fb| match fb {
        MoveFeedback::Pending { target_run } => {
            WorkspaceMoveFeedback::Pending {
                target_run: target_run.0.to_string(),
                target_title: run_title_for(&s.runs, target_run),
            }
        }
        MoveFeedback::Queued {
            target_run,
            file_count,
        } => WorkspaceMoveFeedback::Queued {
            target_run: target_run.0.to_string(),
            target_title: run_title_for(&s.runs, target_run),
            file_count: *file_count,
        },
        MoveFeedback::Applied { target_run } => {
            WorkspaceMoveFeedback::Applied {
                target_run: target_run.0.to_string(),
                target_title: run_title_for(&s.runs, target_run),
            }
        }
        MoveFeedback::Failed {
            target_run,
            message,
        } => WorkspaceMoveFeedback::Failed {
            target_run: target_run.0.to_string(),
            target_title: run_title_for(&s.runs, target_run),
            message: display(message, 240),
        },
    });
    let extract_outcome = ui.extract_outcome.as_ref().map(|out| match out {
        ExtractOutcome::Pending => WorkspaceExtractOutcome::Pending,
        ExtractOutcome::Created {
            run,
            title,
            file_count,
        } => WorkspaceExtractOutcome::Created {
            run: run.0.to_string(),
            title: display(title, 180),
            file_count: *file_count,
        },
        ExtractOutcome::Failed { message } => WorkspaceExtractOutcome::Failed {
            message: display(message, 240),
        },
    });

    WorkspaceRailState {
        project: project.to_owned(),
        snapshot_revision: s.revision,
        snapshot_loaded: true,
        surface: surface_str(surface),
        primary_action: primary_action_str(surface, true),
        can_open_terminal: can_launch,
        can_open_editor: can_launch,
        resolving_with_agent: s.resolving_with_agent,
        terminal_picker_open: ui.terminal_picker_open && s.repo_names.len() > 1,
        has_dirty: s.is_dirty(),
        dirty_added: s.dirty_added,
        dirty_removed: s.dirty_removed,
        user_commits_above_megamerge: s.user_commits_above_megamerge,
        repo_names: s.repo_names.clone(),
        included_run_count,
        runs,
        origin_sync: OriginSyncState {
            up_to_date: s.origin_sync.up_to_date,
            behind_commits: s.origin_sync.behind_commits,
        },
        last_notice: notice_for(s, ui),
        repo_errors,
        omitted_large_files,
        move_feedback,
        extract_outcome,
        has_surface: surface != ProjectWorkspaceSurface::EmptyNoRepos,
    }
}

fn build_diff(
    snap: Option<&ProjectWorkspaceSnapshot>,
    ui: &WorkspaceUiState,
    project: &str,
    loading_repos: &[String],
) -> WorkspaceDiffState {
    let Some(s) = snap else {
        return WorkspaceDiffState {
            project: project.to_owned(),
            repo_names: loading_repos.to_vec(),
            ..Default::default()
        };
    };

    let repo_filter = ui.sanitized_repo_filter(s);
    let run_filter = ui.sanitized_run_filter(s);
    let selected_file = ui.sanitized_selected_file(
        s,
        repo_filter.as_deref(),
        run_filter.as_ref(),
    );
    let runs = s
        .runs
        .iter()
        .filter(|row| !ui.effective_excluded(s, &row.run))
        .map(|row| WorkspaceRunLabel {
            id: row.run.0.to_string(),
            title: display(&row.title, 180),
        })
        .collect();
    let visible =
        visible_combined_files(s, repo_filter.as_deref(), run_filter.as_ref());
    let files = visible
        .iter()
        .map(|file| WorkspaceDiffFile {
            repo: file.repo.clone(),
            path: file.path.clone(),
            kind: file.kind.name(),
            added: file.added,
            removed: file.removed,
            touched_by: file
                .touched_by
                .iter()
                .map(|id| run_title_for(&s.runs, id))
                .collect(),
            selected: selected_file
                .as_ref()
                .is_some_and(|(r, p)| r == &file.repo && p == &file.path),
        })
        .collect();

    let selected_state = selected_file.as_ref().map(|(repo, path)| {
        if ui.loaded_diff_for(s, repo, path).is_some() {
            WorkspaceDiffSelectedState::Loaded {
                slot: native_diff::SLOT,
            }
        } else if let Some(outcome) = ui.diff_outcome_for(s, repo, path) {
            match outcome {
                DiffOutcome::Unavailable { reason } => {
                    WorkspaceDiffSelectedState::Unavailable {
                        reason: reason
                            .as_deref()
                            .filter(|r| !r.is_empty())
                            .map(|r| display(r, 240)),
                    }
                }
                DiffOutcome::Failed { message } => {
                    WorkspaceDiffSelectedState::Failed {
                        message: display(message, 240),
                    }
                }
            }
        } else {
            WorkspaceDiffSelectedState::Loading
        }
    });

    WorkspaceDiffState {
        project: project.to_owned(),
        snapshot_revision: s.revision,
        snapshot_loaded: true,
        repo_names: s.repo_names.clone(),
        repo_filter,
        runs,
        run_filter: run_filter.map(|id| id.0.to_string()),
        total_file_count: s.combined_files.len(),
        has_repo_errors: !s.repo_errors.is_empty(),
        has_omitted_files: !s.omitted_large_files.is_empty(),
        files,
        selected_state,
    }
}

fn active_model_ref(
    state: &RuneShellState,
    with_provider: bool,
) -> WorkspaceModelRef {
    let choice = state.active_model_choice();
    let provider = with_provider
        .then(|| map_provider_model_ref(&choice, |p, _| p.to_owned()));
    map_model_ref(&choice, |model, effort, speed| WorkspaceModelRef {
        provider,
        model: model.to_owned(),
        effort: effort.to_owned(),
        speed: speed.to_owned(),
    })
}

fn build_conflicts(
    state: &RuneShellState,
    snap: &ProjectWorkspaceSnapshot,
    ui: &WorkspaceUiState,
    project: &str,
    can_open_editor: bool,
) -> WorkspaceConflictsState {
    let mut seen = BTreeSet::new();
    let mut colliding_runs = Vec::new();
    for conflict in &snap.conflicts {
        for run_id in &conflict.colliding_runs {
            if seen.insert(run_id.clone()) {
                colliding_runs.push(WorkspaceRunLabel {
                    id: run_id.0.to_string(),
                    title: run_title_for(&snap.runs, run_id),
                });
            }
        }
    }

    let conflicts = snap
        .conflicts
        .iter()
        .map(|conflict| {
            let resolution_state = match conflict.resolution_state {
                ConflictResolutionState::Unresolved => "unresolved",
                ConflictResolutionState::ReadyToApply => "ready_to_apply",
                ConflictResolutionState::MarkerlessNeedsChoice => {
                    "markerless_needs_choice"
                }
            };
            let (added, removed, diff_preview) =
                if let Some(diff) = &conflict.diff {
                    (
                        diff.added,
                        diff.removed,
                        bounded_diff_preview(&diff.unified()),
                    )
                } else {
                    (0, 0, None)
                };
            WorkspaceConflictItem {
                repo: conflict.repo.clone(),
                path: conflict.path.clone(),
                colliding_runs: conflict
                    .colliding_runs
                    .iter()
                    .map(|id| run_title_for(&snap.runs, id))
                    .collect(),
                resolution_state,
                added,
                removed,
                can_open_editor,
                diff_preview,
            }
        })
        .collect();

    WorkspaceConflictsState {
        project: project.to_owned(),
        snapshot_revision: snap.revision,
        multi_repo: snap.repo_names.len() > 1,
        resolving_with_agent: snap.resolving_with_agent,
        selected_model: active_model_ref(state, true),
        colliding_runs,
        conflicts,
        local_error: notice_for(snap, ui),
    }
}

fn build_move(
    state: &RuneShellState,
    snap: &ProjectWorkspaceSnapshot,
    ui: &WorkspaceUiState,
    project: &str,
    can_open_editor: bool,
) -> WorkspaceMoveState {
    let target_run_id = ui.sanitized_target_run(snap);
    let selected_file = ui.sanitized_selected_file(snap, None, None);
    let target_runs = snap
        .runs
        .iter()
        .filter(|row| !ui.effective_excluded(snap, &row.run))
        .map(|row| WorkspaceTargetRun {
            id: row.run.0.to_string(),
            title: display(&row.title, 180),
            selected: target_run_id.as_ref() == Some(&row.run),
        })
        .collect();
    let target_run = target_run_id.as_ref().map(|r| r.0.to_string());
    let target_title =
        target_run_id.as_ref().map(|r| run_title_for(&snap.runs, r));

    let can_act = ui.can_act_on_dirty(snap);
    let can_move_to_run = can_act && target_run_id.is_some();
    let confirming_discard = ui.confirming_discard_valid(snap);
    let move_pending_title = match &ui.move_feedback {
        Some(MoveFeedback::Pending { target_run }) => {
            Some(run_title_for(&snap.runs, target_run))
        }
        _ => None,
    };
    let extract_pending =
        matches!(ui.extract_outcome, Some(ExtractOutcome::Pending));
    let discard_prompt =
        confirming_discard.then(|| discard_confirm_prompt(snap));

    let dependency = ui.effective_dependency_block(snap).and_then(|block| {
        let first_run = block.blocking_runs.first()?;
        Some(WorkspaceDependencyBlock {
            blocking_runs: block
                .blocking_runs
                .iter()
                .map(|id| run_title_for(&snap.runs, id))
                .collect(),
            first_run_id: first_run.0.to_string(),
            first_run_title: run_title_for(&snap.runs, first_run),
            paths: block.paths.iter().map(|p| display(p, 240)).collect(),
            selected_model: active_model_ref(state, false),
        })
    });
    let queued_slip =
        ui.effective_queued_route(snap)
            .map(|queued| WorkspaceQueuedSlip {
                target_title: run_title_for(&snap.runs, &queued.target_run),
                file_count: queued.file_count,
            });
    let dirty_files = snap
        .dirty_files
        .iter()
        .map(|dirty| WorkspaceDirtyFile {
            repo: dirty.repo.clone(),
            path: dirty.path.clone(),
            kind: dirty.kind.name(),
            added: dirty.added,
            removed: dirty.removed,
            selected: selected_file
                .as_ref()
                .is_some_and(|(r, p)| r == &dirty.repo && p == &dirty.path),
            can_open_editor,
        })
        .collect();

    WorkspaceMoveState {
        project: project.to_owned(),
        snapshot_revision: snap.revision,
        multi_repo: snap.repo_names.len() > 1,
        dirty_file_count: snap.dirty_files.len(),
        dirty_repo_count: dirty_repo_count(snap),
        dirty_added: snap.dirty_added,
        dirty_removed: snap.dirty_removed,
        user_commits_above_megamerge: snap.user_commits_above_megamerge,
        target_runs,
        target_run,
        target_title,
        can_move_to_run,
        can_start_new_run: can_act,
        can_discard: can_act,
        confirming_discard,
        discard_prompt,
        move_pending_title,
        extract_pending,
        dependency,
        queued_slip,
        dirty_files,
    }
}

fn build_extract(
    state: &RuneShellState,
    snap: Option<&ProjectWorkspaceSnapshot>,
    ui: &WorkspaceUiState,
    project: &str,
) -> WorkspaceExtractState {
    let model = (!state.active_model_choice().model.is_empty())
        .then(|| active_model_ref(state, false));
    let dirty_count = snap.map(|s| s.dirty_files.len()).unwrap_or(0);
    let (phase, created_run, created_title, file_count, error) =
        if let Some(pending) = &ui.pending_extract {
            ("pending", None, None, pending.file_count, None)
        } else {
            match &ui.extract_outcome {
                Some(ExtractOutcome::Pending) => {
                    ("pending", None, None, dirty_count, None)
                }
                Some(ExtractOutcome::Created {
                    run,
                    title,
                    file_count,
                }) => (
                    "created",
                    Some(run.0.to_string()),
                    Some(display(title, 180)),
                    *file_count,
                    None,
                ),
                Some(ExtractOutcome::Failed { message }) => (
                    "failed",
                    None,
                    None,
                    dirty_count,
                    Some(display(message, 240)),
                ),
                None => ("idle", None, None, dirty_count, None),
            }
        };
    let can_start = snap.is_some_and(|s| ui.can_act_on_dirty(s))
        && phase != "pending"
        && !project.is_empty();

    WorkspaceExtractState {
        project: project.to_owned(),
        snapshot_revision: snap.map(|s| s.revision).unwrap_or(0),
        can_start,
        phase,
        model,
        created_run,
        created_title,
        file_count,
        error,
    }
}

fn build_discard(
    snap: &ProjectWorkspaceSnapshot,
    ui: &WorkspaceUiState,
    project: &str,
) -> WorkspaceDiscardState {
    let scope = snap.discard_scope();
    let confirming = ui.confirming_discard_valid(snap);
    let repos = scope
        .repo_identities
        .iter()
        .map(|(repo, id)| WorkspaceDiscardRepo {
            repo: repo.clone(),
            megamerge_commit_id: id.megamerge_commit_id.clone(),
            wc_commit_id: id.wc_commit_id.clone(),
            user_commits_above_megamerge: id.user_commits_above_megamerge,
        })
        .collect();
    let files = scope
        .dirty_files
        .iter()
        .map(|(repo, path, kind, added, removed)| WorkspaceDiscardFile {
            repo: repo.clone(),
            path: path.clone(),
            kind: kind.name(),
            added: *added,
            removed: *removed,
        })
        .collect();

    WorkspaceDiscardState {
        project: project.to_owned(),
        snapshot_revision: snap.revision,
        phase: if confirming { "confirming" } else { "idle" },
        can_offer: ui.can_act_on_dirty(snap) && !confirming,
        prompt: confirming.then(|| discard_confirm_prompt(snap)),
        notice: notice_for(snap, ui),
        repos,
        files,
        user_commits_above_megamerge: scope.user_commits_above_megamerge,
    }
}

/// Inserts workspace & diff screen states into `window.state` when on
/// `Route::Workspace`.
pub(super) fn insert(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    compact: bool,
) {
    let captured = state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Workspace) {
            return None;
        }
        let proj_id = ws.active_project_id();
        let snap = proj_id
            .as_ref()
            .and_then(|id| ws.project_workspace(id).cloned());
        let loading_repos: Vec<String> = if snap.is_none() {
            proj_id
                .as_ref()
                .map(|id| {
                    ws.synced
                        .catalog
                        .repos_of(id)
                        .into_iter()
                        .map(|r| r.name.clone())
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        Some((proj_id, snap, loading_repos))
    });
    let Some((proj_id, snap, loading_repos)) = captured else {
        return;
    };

    let default_ui = WorkspaceUiState::default();
    let ui = proj_id
        .as_ref()
        .and_then(|id| state.workspace_ui_for(id))
        .unwrap_or(&default_ui);
    let project = match (&snap, &proj_id) {
        (Some(s), _) => s.project.0.clone(),
        (None, Some(id)) if !loading_repos.is_empty() => id.0.clone(),
        _ => String::new(),
    };
    let can_launch = state.supports_client_workspace_terminal() && !compact;
    let surface = match &snap {
        Some(s) => s.surface(),
        None if loading_repos.is_empty() => {
            ProjectWorkspaceSurface::EmptyNoRepos
        }
        None => ProjectWorkspaceSurface::CombinedDiff,
    };

    insert_view(
        map,
        "workspace_rail",
        build_rail(
            snap.as_ref(),
            ui,
            &project,
            &loading_repos,
            surface,
            can_launch,
        ),
    );
    insert_view(
        map,
        "workspace_extract",
        build_extract(state, snap.as_ref(), ui, &project),
    );

    match surface {
        ProjectWorkspaceSurface::CombinedDiff => {
            insert_view(
                map,
                "workspace_diff",
                build_diff(snap.as_ref(), ui, &project, &loading_repos),
            );
        }
        ProjectWorkspaceSurface::Conflicts => {
            if let Some(s) = snap.as_ref() {
                insert_view(
                    map,
                    "workspace_conflicts",
                    build_conflicts(state, s, ui, &project, can_launch),
                );
            }
        }
        ProjectWorkspaceSurface::YourChanges => {
            if let Some(s) = snap.as_ref() {
                insert_view(
                    map,
                    "workspace_move",
                    build_move(state, s, ui, &project, can_launch),
                );
                insert_view(
                    map,
                    "workspace_discard",
                    build_discard(s, ui, &project),
                );
            }
        }
        ProjectWorkspaceSurface::EmptyNoRepos => {}
    }
}

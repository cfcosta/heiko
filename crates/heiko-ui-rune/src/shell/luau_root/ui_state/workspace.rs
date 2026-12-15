//! Captures workspace and diff screen state for `window.state`.

use std::collections::BTreeSet;

use heiko_ui_data::diff::ChangeKind;
use heiko_ui_state::project_workspace::{
    CombinedDiffLoadState,
    ConflictResolutionState,
    ProjectWorkspaceSurface,
    ProjectWorkspaceViewModel,
    WorkspaceDiscardScope,
    WorkspaceExtractOutcome,
    WorkspaceMoveFeedback,
    WorkspacePrimaryAction,
    WorkspaceRunStatus,
};
use serde::Serialize;
use serde_json::{Map, Value};

use super::super::{
    display_capped as display,
    native_diff,
    plugin_helpers::{
        CapturedWorkspace,
        capture_workspace_vm,
        discard_confirm_prompt,
        map_model_ref,
        map_provider_model_ref,
        run_title_for,
    },
};
use crate::{RuneShellState, state::resolve_workspace_project_id};

const MAX_DIFF_PREVIEW_LINES: usize = 24;
const MAX_DIFF_PREVIEW_CHARS: usize = 1200;

fn change_kind_str(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "added",
        ChangeKind::Modified => "modified",
        ChangeKind::Removed => "removed",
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

#[derive(Serialize)]
struct OriginSync {
    up_to_date: bool,
    behind_commits: usize,
}

#[derive(Serialize)]
struct RepoError {
    repo: String,
    message: String,
}

#[derive(Serialize)]
struct OmittedFile {
    repo: String,
    path: String,
    size: u64,
    max_size: u64,
}

#[derive(Serialize)]
struct QueuedRoute {
    target_run: String,
    commit_title: String,
    file_count: usize,
}

#[derive(Serialize)]
struct RailRunRow {
    id: String,
    title: String,
    status: &'static str,
    running: bool,
    excluded: bool,
    optimistic_pending: bool,
    touched_repos: Vec<String>,
    conflicted: bool,
    needs_rebase: bool,
    main_conflict_paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queued_route: Option<QueuedRoute>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum MoveFeedback {
    Pending {
        target_run: String,
        target_title: String,
    },
    Queued {
        target_run: String,
        target_title: String,
        file_count: usize,
    },
    Applied {
        target_run: String,
        target_title: String,
    },
    Failed {
        target_run: String,
        target_title: String,
        message: String,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RailExtractOutcome {
    Pending {},
    Created {
        run: String,
        title: String,
        file_count: usize,
    },
    Failed {
        message: String,
    },
}

#[derive(Serialize)]
struct WorkspaceRailState {
    project: String,
    snapshot_revision: u64,
    snapshot_loaded: bool,
    surface: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    primary_action: Option<&'static str>,
    can_open_terminal: bool,
    can_open_editor: bool,
    resolving_with_agent: bool,
    terminal_picker_open: bool,
    has_dirty: bool,
    dirty_added: usize,
    dirty_removed: usize,
    user_commits_above_megamerge: usize,
    repo_names: Vec<String>,
    included_run_count: usize,
    runs: Vec<RailRunRow>,
    origin_sync: OriginSync,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_notice: Option<String>,
    repo_errors: Vec<RepoError>,
    omitted_large_files: Vec<OmittedFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    move_feedback: Option<MoveFeedback>,
    #[serde(skip_serializing_if = "Option::is_none")]
    extract_outcome: Option<RailExtractOutcome>,
    has_surface: bool,
}

#[derive(Serialize)]
struct FilterRun {
    id: String,
    title: String,
}

#[derive(Serialize)]
struct DiffFileRow {
    repo: String,
    path: String,
    kind: &'static str,
    added: usize,
    removed: usize,
    touched_by: Vec<String>,
    selected: bool,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DiffLoadState {
    Loading {},
    Loaded {
        slot: &'static str,
    },
    Unavailable {
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Failed {
        message: String,
    },
}

#[derive(Serialize)]
struct WorkspaceDiffState {
    project: String,
    snapshot_revision: u64,
    snapshot_loaded: bool,
    repo_names: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repo_filter: Option<String>,
    runs: Vec<FilterRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    run_filter: Option<String>,
    total_file_count: usize,
    has_repo_errors: bool,
    has_omitted_files: bool,
    files: Vec<DiffFileRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_state: Option<DiffLoadState>,
}

#[derive(Serialize)]
struct ConflictsModelRef {
    provider: String,
    model: String,
    effort: String,
    speed: String,
}

#[derive(Serialize)]
struct CollidingRun {
    id: String,
    title: String,
}

#[derive(Serialize)]
struct ConflictItem {
    repo: String,
    path: String,
    colliding_runs: Vec<String>,
    resolution_state: &'static str,
    added: usize,
    removed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff_preview: Option<String>,
    can_open_editor: bool,
}

#[derive(Serialize)]
struct WorkspaceConflictsState {
    project: String,
    snapshot_revision: u64,
    multi_repo: bool,
    resolving_with_agent: bool,
    selected_model: ConflictsModelRef,
    colliding_runs: Vec<CollidingRun>,
    conflicts: Vec<ConflictItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_error: Option<String>,
}

#[derive(Serialize)]
struct MoveModelRef {
    model: String,
    effort: String,
    speed: String,
}

#[derive(Serialize)]
struct TargetRun {
    id: String,
    title: String,
    selected: bool,
}

#[derive(Serialize)]
struct DependencyPrompt {
    blocking_runs: Vec<String>,
    first_run_id: String,
    first_run_title: String,
    paths: Vec<String>,
    selected_model: MoveModelRef,
}

#[derive(Serialize)]
struct QueuedSlip {
    target_title: String,
    file_count: usize,
}

#[derive(Serialize)]
struct DirtyFile {
    repo: String,
    path: String,
    kind: &'static str,
    added: usize,
    removed: usize,
    selected: bool,
    can_open_editor: bool,
}

#[derive(Serialize)]
struct WorkspaceMoveState {
    project: String,
    snapshot_revision: u64,
    multi_repo: bool,
    dirty_file_count: usize,
    dirty_repo_count: usize,
    dirty_added: usize,
    dirty_removed: usize,
    user_commits_above_megamerge: usize,
    target_runs: Vec<TargetRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_run: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_title: Option<String>,
    can_move_to_run: bool,
    can_start_new_run: bool,
    can_discard: bool,
    confirming_discard: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    discard_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    move_pending_title: Option<String>,
    extract_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    dependency: Option<DependencyPrompt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queued_slip: Option<QueuedSlip>,
    dirty_files: Vec<DirtyFile>,
}

#[derive(Serialize)]
struct WorkspaceExtractState {
    project: String,
    snapshot_revision: u64,
    can_start: bool,
    phase: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<MoveModelRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_run: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_title: Option<String>,
    file_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
struct DiscardRepoIdentity {
    repo: String,
    megamerge_commit_id: String,
    wc_commit_id: String,
    user_commits_above_megamerge: usize,
}

#[derive(Serialize)]
struct DiscardReviewedFile {
    repo: String,
    path: String,
    kind: &'static str,
    added: usize,
    removed: usize,
}

#[derive(Serialize)]
struct WorkspaceDiscardState {
    project: String,
    snapshot_revision: u64,
    phase: &'static str,
    can_offer: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notice: Option<String>,
    repos: Vec<DiscardRepoIdentity>,
    files: Vec<DiscardReviewedFile>,
    user_commits_above_megamerge: usize,
}

fn build_rail(
    state: &RuneShellState,
    vm: &ProjectWorkspaceViewModel,
    project: &str,
    snapshot_revision: u64,
    compact: bool,
) -> WorkspaceRailState {
    let surface = match vm.surface {
        ProjectWorkspaceSurface::EmptyNoRepos => "empty_no_repos",
        ProjectWorkspaceSurface::Conflicts => "conflicts",
        ProjectWorkspaceSurface::YourChanges => "your_changes",
        ProjectWorkspaceSurface::CombinedDiff => "combined_diff",
    };
    let primary_action = vm.primary_action.map(|action| match action {
        WorkspacePrimaryAction::ResolveConflicts => "resolve_conflicts",
        WorkspacePrimaryAction::MoveToRun => "move_to_run",
        WorkspacePrimaryAction::OpenTerminal => "open_terminal",
    });
    let can_launch = state.supports_client_workspace_terminal() && !compact;
    let has_dirty =
        !vm.dirty_files.is_empty() || vm.user_commits_above_megamerge > 0;
    let has_surface = vm.surface != ProjectWorkspaceSurface::EmptyNoRepos;

    let last_notice = vm
        .last_notice
        .as_deref()
        .filter(|n| !n.is_empty())
        .map(|n| display(n, 320));
    let repo_errors = vm
        .repo_errors
        .iter()
        .map(|(repo, message)| RepoError {
            repo: display(repo, 120),
            message: display(message, 240),
        })
        .collect();
    let omitted_large_files = vm
        .omitted_large_files
        .iter()
        .map(|file| OmittedFile {
            repo: file.repo.clone(),
            path: file.path.clone(),
            size: file.size,
            max_size: file.max_size,
        })
        .collect();
    let move_feedback =
        vm.move_feedback.as_ref().map(|feedback| match feedback {
            WorkspaceMoveFeedback::Pending { target_run } => {
                MoveFeedback::Pending {
                    target_run: target_run.0.to_string(),
                    target_title: run_title_for(&vm.runs, target_run),
                }
            }
            WorkspaceMoveFeedback::Queued {
                target_run,
                file_count,
            } => MoveFeedback::Queued {
                target_run: target_run.0.to_string(),
                target_title: run_title_for(&vm.runs, target_run),
                file_count: *file_count,
            },
            WorkspaceMoveFeedback::Applied { target_run } => {
                MoveFeedback::Applied {
                    target_run: target_run.0.to_string(),
                    target_title: run_title_for(&vm.runs, target_run),
                }
            }
            WorkspaceMoveFeedback::Failed {
                target_run,
                message,
            } => MoveFeedback::Failed {
                target_run: target_run.0.to_string(),
                target_title: run_title_for(&vm.runs, target_run),
                message: display(message, 240),
            },
        });
    let extract_outcome =
        vm.extract_outcome.as_ref().map(|outcome| match outcome {
            WorkspaceExtractOutcome::Pending => RailExtractOutcome::Pending {},
            WorkspaceExtractOutcome::Created {
                run,
                title,
                file_count,
            } => RailExtractOutcome::Created {
                run: run.0.to_string(),
                title: display(title, 180),
                file_count: *file_count,
            },
            WorkspaceExtractOutcome::Failed { message } => {
                RailExtractOutcome::Failed {
                    message: display(message, 240),
                }
            }
        });
    let runs = vm
        .runs
        .iter()
        .map(|row| {
            let status = match row.status {
                WorkspaceRunStatus::InProgress => "in_progress",
                WorkspaceRunStatus::InReview => "in_review",
            };
            let queued_route =
                row.queued_route.as_ref().map(|queued| QueuedRoute {
                    target_run: queued.target_run.0.to_string(),
                    commit_title: display(&queued.commit_title, 180),
                    file_count: queued.file_count,
                });
            RailRunRow {
                id: row.run.0.to_string(),
                title: display(&row.title, 180),
                status,
                running: row.running,
                excluded: row.effective_excluded,
                optimistic_pending: row.optimistic_pending,
                touched_repos: row.touched_repos.clone(),
                conflicted: row.conflicted,
                needs_rebase: row.needs_rebase,
                main_conflict_paths: row.main_conflict_paths.clone(),
                queued_route,
            }
        })
        .collect();

    WorkspaceRailState {
        project: project.to_owned(),
        snapshot_revision,
        snapshot_loaded: vm.snapshot_loaded,
        surface,
        primary_action,
        can_open_terminal: can_launch,
        can_open_editor: can_launch,
        resolving_with_agent: vm.resolving_with_agent,
        terminal_picker_open: vm.terminal_picker_open,
        has_dirty,
        dirty_added: vm.dirty_added,
        dirty_removed: vm.dirty_removed,
        user_commits_above_megamerge: vm.user_commits_above_megamerge,
        repo_names: vm.repo_names.clone(),
        included_run_count: vm.included_run_count,
        runs,
        origin_sync: OriginSync {
            up_to_date: vm.origin_sync.up_to_date,
            behind_commits: vm.origin_sync.behind_commits,
        },
        last_notice,
        repo_errors,
        omitted_large_files,
        move_feedback,
        extract_outcome,
        has_surface,
    }
}

fn build_diff(
    vm: &ProjectWorkspaceViewModel,
    project: &str,
    snapshot_revision: u64,
) -> WorkspaceDiffState {
    let runs = vm
        .runs
        .iter()
        .filter(|row| !row.effective_excluded)
        .map(|row| FilterRun {
            id: row.run.0.to_string(),
            title: display(&row.title, 180),
        })
        .collect();
    let run_filter = vm.run_filter.as_ref().map(|id| id.0.to_string());
    let files: Vec<DiffFileRow> = vm
        .visible_combined_files
        .iter()
        .map(|file| {
            let selected = vm
                .selected_file
                .as_ref()
                .is_some_and(|(r, p)| r == &file.repo && p == &file.path);
            let touched_by = file
                .touched_by
                .iter()
                .map(|id| run_title_for(&vm.runs, id))
                .collect();
            DiffFileRow {
                repo: file.repo.clone(),
                path: file.path.clone(),
                kind: change_kind_str(file.kind),
                added: file.added,
                removed: file.removed,
                touched_by,
                selected,
            }
        })
        .collect();
    let selected_state = files.iter().find(|file| file.selected).map(|_| {
        match vm.selected_diff_state.as_ref() {
            Some(CombinedDiffLoadState::Loaded(_)) => DiffLoadState::Loaded {
                slot: native_diff::SLOT,
            },
            Some(CombinedDiffLoadState::Unavailable { reason }) => {
                DiffLoadState::Unavailable {
                    reason: reason
                        .as_deref()
                        .filter(|r| !r.is_empty())
                        .map(|r| display(r, 240)),
                }
            }
            Some(CombinedDiffLoadState::Failed { message }) => {
                DiffLoadState::Failed {
                    message: display(message, 240),
                }
            }
            None | Some(CombinedDiffLoadState::Loading) => {
                DiffLoadState::Loading {}
            }
        }
    });

    WorkspaceDiffState {
        project: project.to_owned(),
        snapshot_revision,
        snapshot_loaded: vm.snapshot_loaded,
        repo_names: vm.repo_names.clone(),
        repo_filter: vm.repo_filter.clone(),
        runs,
        run_filter,
        total_file_count: vm.total_combined_file_count,
        has_repo_errors: !vm.repo_errors.is_empty(),
        has_omitted_files: !vm.omitted_large_files.is_empty(),
        files,
        selected_state,
    }
}

fn build_conflicts(
    state: &RuneShellState,
    vm: &ProjectWorkspaceViewModel,
    project: &str,
    snapshot_revision: u64,
    compact: bool,
) -> WorkspaceConflictsState {
    let multi_repo = vm.repo_names.len() > 1;
    let can_open_editor =
        state.supports_client_workspace_terminal() && !compact;
    let model_choice = state.active_model_choice();
    let (provider, model) =
        map_provider_model_ref(&model_choice, |provider, model| {
            (provider, model)
        });
    let (_, effort, speed) =
        map_model_ref(&model_choice, |m, effort, speed| (m, effort, speed));
    let selected_model = ConflictsModelRef {
        provider,
        model,
        effort,
        speed,
    };

    let mut seen_runs = BTreeSet::new();
    let mut colliding_runs = Vec::new();
    for conflict in &vm.conflicts {
        for run_id in &conflict.colliding_runs {
            if seen_runs.insert(run_id.clone()) {
                colliding_runs.push(CollidingRun {
                    id: run_id.0.to_string(),
                    title: run_title_for(&vm.runs, run_id),
                });
            }
        }
    }

    let conflicts = vm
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
            let item_runs = conflict
                .colliding_runs
                .iter()
                .map(|id| run_title_for(&vm.runs, id))
                .collect();
            let (added, removed, diff_preview) =
                if let Some(diff) = &conflict.diff {
                    let unified = diff.unified();
                    (diff.added, diff.removed, bounded_diff_preview(&unified))
                } else {
                    (0, 0, None)
                };
            ConflictItem {
                repo: conflict.repo.clone(),
                path: conflict.path.clone(),
                colliding_runs: item_runs,
                resolution_state,
                added,
                removed,
                diff_preview,
                can_open_editor,
            }
        })
        .collect();

    let local_error = vm
        .last_notice
        .as_deref()
        .filter(|notice| !notice.is_empty())
        .map(|notice| display(notice, 320));

    WorkspaceConflictsState {
        project: project.to_owned(),
        snapshot_revision,
        multi_repo,
        resolving_with_agent: vm.resolving_with_agent,
        selected_model,
        colliding_runs,
        conflicts,
        local_error,
    }
}

fn build_move(
    state: &RuneShellState,
    vm: &ProjectWorkspaceViewModel,
    project: &str,
    snapshot_revision: u64,
    compact: bool,
) -> WorkspaceMoveState {
    let multi_repo = vm.repo_names.len() > 1;
    let can_open_editor =
        state.supports_client_workspace_terminal() && !compact;

    let target_runs: Vec<TargetRun> = vm
        .runs
        .iter()
        .filter(|row| !row.effective_excluded)
        .map(|row| TargetRun {
            id: row.run.0.to_string(),
            title: display(&row.title, 180),
            selected: vm.target_run.as_ref() == Some(&row.run),
        })
        .collect();
    let target_run = vm
        .target_run
        .as_ref()
        .filter(|run| target_runs.iter().any(|row| row.id == run.0.as_ref()))
        .map(|run| run.0.to_string());
    let target_title = vm
        .target_run
        .as_ref()
        .filter(|run| target_runs.iter().any(|row| row.id == run.0.as_ref()))
        .map(|run| run_title_for(&vm.runs, run));

    let move_pending_title = match &vm.move_feedback {
        Some(WorkspaceMoveFeedback::Pending { target_run }) => {
            Some(run_title_for(&vm.runs, target_run))
        }
        _ => None,
    };
    let extract_pending =
        matches!(vm.extract_outcome, Some(WorkspaceExtractOutcome::Pending));
    let discard_prompt =
        vm.confirming_discard.then(|| discard_confirm_prompt(vm));

    let active_model =
        map_model_ref(&state.active_model_choice(), |model, effort, speed| {
            MoveModelRef {
                model,
                effort,
                speed,
            }
        });
    let dependency = vm.dependency_block.as_ref().and_then(|block| {
        let first_run = block.blocking_runs.first()?;
        Some(DependencyPrompt {
            blocking_runs: block
                .blocking_runs
                .iter()
                .map(|id| run_title_for(&vm.runs, id))
                .collect(),
            first_run_id: first_run.0.to_string(),
            first_run_title: run_title_for(&vm.runs, first_run),
            paths: block.paths.iter().map(|p| display(p, 240)).collect(),
            selected_model: active_model,
        })
    });

    let queued_slip = vm.queued_route.as_ref().map(|queued| QueuedSlip {
        target_title: run_title_for(&vm.runs, &queued.target_run),
        file_count: queued.file_count,
    });

    let dirty_files = vm
        .dirty_files
        .iter()
        .map(|dirty| {
            let selected = vm
                .selected_file
                .as_ref()
                .is_some_and(|(r, p)| r == &dirty.repo && p == &dirty.path);
            DirtyFile {
                repo: dirty.repo.clone(),
                path: dirty.path.clone(),
                kind: change_kind_str(dirty.kind),
                added: dirty.added,
                removed: dirty.removed,
                selected,
                can_open_editor,
            }
        })
        .collect();

    WorkspaceMoveState {
        project: project.to_owned(),
        snapshot_revision,
        multi_repo,
        dirty_file_count: vm.dirty_file_count,
        dirty_repo_count: vm.dirty_repo_count,
        dirty_added: vm.dirty_added,
        dirty_removed: vm.dirty_removed,
        user_commits_above_megamerge: vm.user_commits_above_megamerge,
        target_runs,
        target_run,
        target_title,
        can_move_to_run: vm.can_move_to_run,
        can_start_new_run: vm.can_start_new_run,
        can_discard: vm.can_discard,
        confirming_discard: vm.confirming_discard,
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
    vm: &ProjectWorkspaceViewModel,
    project: &str,
    snapshot_revision: u64,
) -> WorkspaceExtractState {
    let pending_extract = state.with_workspace(|ws| {
        resolve_workspace_project_id(ws)
            .and_then(|id| ws.project_workspace_view(&id))
            .and_then(|view| view.pending_extract.clone())
    });
    let choice = state.active_model_choice();
    let model = (!choice.model.is_empty()).then(|| {
        map_model_ref(&choice, |model, effort, speed| MoveModelRef {
            model,
            effort,
            speed,
        })
    });

    let (phase, created_run, created_title, file_count, error) =
        if let Some(pending) = pending_extract {
            ("pending", None, None, pending.file_count, None)
        } else {
            match &vm.extract_outcome {
                Some(WorkspaceExtractOutcome::Pending) => {
                    ("pending", None, None, vm.dirty_file_count, None)
                }
                Some(WorkspaceExtractOutcome::Created {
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
                Some(WorkspaceExtractOutcome::Failed { message }) => (
                    "failed",
                    None,
                    None,
                    vm.dirty_file_count,
                    Some(display(message, 240)),
                ),
                None => ("idle", None, None, vm.dirty_file_count, None),
            }
        };

    let can_start =
        vm.can_start_new_run && phase != "pending" && !project.is_empty();

    WorkspaceExtractState {
        project: project.to_owned(),
        snapshot_revision,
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
    vm: &ProjectWorkspaceViewModel,
    project: &str,
    snapshot_revision: u64,
    discard_scope: Option<&WorkspaceDiscardScope>,
) -> WorkspaceDiscardState {
    let confirming = vm.confirming_discard && discard_scope.is_some();
    let phase = if confirming { "confirming" } else { "idle" };
    let can_offer = vm.can_discard && !confirming;
    let prompt = confirming.then(|| discard_confirm_prompt(vm));
    let notice = vm
        .last_notice
        .as_deref()
        .filter(|n| !n.is_empty())
        .map(|n| display(n, 320));

    let repos = discard_scope
        .map(|scope| {
            scope
                .repo_identities
                .iter()
                .map(|(repo, id)| DiscardRepoIdentity {
                    repo: repo.clone(),
                    megamerge_commit_id: id.megamerge_commit_id.clone(),
                    wc_commit_id: id.wc_commit_id.clone(),
                    user_commits_above_megamerge: id
                        .user_commits_above_megamerge,
                })
                .collect()
        })
        .unwrap_or_default();

    let files = discard_scope
        .map(|scope| {
            scope
                .dirty_files
                .iter()
                .map(|(repo, path, kind, added, removed)| DiscardReviewedFile {
                    repo: repo.clone(),
                    path: path.clone(),
                    kind: change_kind_str(*kind),
                    added: *added,
                    removed: *removed,
                })
                .collect()
        })
        .unwrap_or_default();

    let user_commits_above_megamerge = discard_scope
        .map(|scope| scope.user_commits_above_megamerge)
        .unwrap_or(vm.user_commits_above_megamerge);

    WorkspaceDiscardState {
        project: project.to_owned(),
        snapshot_revision,
        phase,
        can_offer,
        prompt,
        notice,
        repos,
        files,
        user_commits_above_megamerge,
    }
}

/// Inserts workspace & diff screen states into `window.state` when on
/// `Route::Workspace`.
pub(super) fn insert(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    compact: bool,
) {
    let Some(CapturedWorkspace {
        vm,
        project,
        snapshot_revision,
        discard_scope,
        ..
    }) = capture_workspace_vm(state, None)
    else {
        return;
    };

    map.insert(
        "workspace_rail".into(),
        serde_json::to_value(build_rail(
            state,
            &vm,
            &project,
            snapshot_revision,
            compact,
        ))
        .expect("ui_state workspace_rail"),
    );
    map.insert(
        "workspace_extract".into(),
        serde_json::to_value(build_extract(
            state,
            &vm,
            &project,
            snapshot_revision,
        ))
        .expect("ui_state workspace_extract"),
    );

    match vm.surface {
        ProjectWorkspaceSurface::CombinedDiff => {
            map.insert(
                "workspace_diff".into(),
                serde_json::to_value(build_diff(
                    &vm,
                    &project,
                    snapshot_revision,
                ))
                .expect("ui_state workspace_diff"),
            );
        }
        ProjectWorkspaceSurface::Conflicts => {
            map.insert(
                "workspace_conflicts".into(),
                serde_json::to_value(build_conflicts(
                    state,
                    &vm,
                    &project,
                    snapshot_revision,
                    compact,
                ))
                .expect("ui_state workspace_conflicts"),
            );
        }
        ProjectWorkspaceSurface::YourChanges => {
            map.insert(
                "workspace_move".into(),
                serde_json::to_value(build_move(
                    state,
                    &vm,
                    &project,
                    snapshot_revision,
                    compact,
                ))
                .expect("ui_state workspace_move"),
            );
            map.insert(
                "workspace_discard".into(),
                serde_json::to_value(build_discard(
                    &vm,
                    &project,
                    snapshot_revision,
                    discard_scope.as_ref(),
                ))
                .expect("ui_state workspace_discard"),
            );
        }
        ProjectWorkspaceSurface::EmptyNoRepos => {}
    }
}

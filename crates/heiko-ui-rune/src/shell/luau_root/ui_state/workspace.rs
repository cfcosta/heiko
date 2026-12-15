//! Projects `ProjectWorkspaceSnapshot` + ephemeral `WorkspaceUiState` directly
//! into `window.state` for `client/default/src/workspace-*.luau`.

use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_ui_data::diff::ChangeKind;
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
use serde_json::{Map, Value, json};

use super::super::{
    display_capped as display,
    native_diff,
    plugin_helpers::{map_model_ref, map_provider_model_ref},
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

fn change_kind_str(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "added",
        ChangeKind::Modified => "modified",
        ChangeKind::Removed => "removed",
    }
}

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

fn put_opt(obj: &mut Map<String, Value>, key: &str, val: Option<Value>) {
    if let Some(v) = val {
        obj.insert(key.into(), v);
    }
}

fn build_rail(
    state: &RuneShellState,
    snap: Option<&ProjectWorkspaceSnapshot>,
    ui: &WorkspaceUiState,
    project: &str,
    loading_repos: &[String],
    compact: bool,
) -> Value {
    let snapshot_loaded = snap.is_some();
    let surface = match snap {
        Some(s) => s.surface(),
        None if loading_repos.is_empty() => {
            ProjectWorkspaceSurface::EmptyNoRepos
        }
        None => ProjectWorkspaceSurface::CombinedDiff,
    };
    let can_launch = state.supports_client_workspace_terminal() && !compact;
    let repo_names: Vec<String> = snap
        .map(|s| s.repo_names.clone())
        .unwrap_or_else(|| loading_repos.to_vec());
    let queued_route = snap.and_then(|s| ui.effective_queued_route(s));

    let mut included_run_count = 0usize;
    let runs: Vec<Value> = snap
        .map(|s| {
            s.runs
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
                    let needs_rebase =
                        s.origin_sync.un_rebased_runs.contains(&row.run);
                    let main_conflict_paths: Vec<String> = s
                        .origin_sync
                        .main_conflicted_runs
                        .iter()
                        .find(|(r, _)| r == &row.run)
                        .map(|(_, paths)| paths.clone())
                        .unwrap_or_default();
                    let mut entry = json!({
                        "id": row.run.0.as_ref(),
                        "title": display(&row.title, 180),
                        "status": status,
                        "running": row.running,
                        "excluded": excluded,
                        "optimistic_pending": optimistic_pending,
                        "touched_repos": row.touched_repos,
                        "conflicted": row.conflicted,
                        "needs_rebase": needs_rebase,
                        "main_conflict_paths": main_conflict_paths,
                    });
                    if let Some(q) =
                        queued_route.filter(|q| q.target_run == row.run)
                    {
                        entry["queued_route"] = json!({
                            "target_run": q.target_run.0.as_ref(),
                            "commit_title": display(&q.commit_title, 180),
                            "file_count": q.file_count,
                        });
                    }
                    entry
                })
                .collect()
        })
        .unwrap_or_default();

    let (
        snapshot_revision,
        has_dirty,
        dirty_added,
        dirty_removed,
        user_commits,
        resolving_with_agent,
        up_to_date,
        behind_commits,
        repo_errors,
        omitted_large_files,
        last_notice,
        move_feedback,
        extract_outcome,
        terminal_picker_open,
    ) = if let Some(s) = snap {
        let errors: Vec<Value> = s
            .repo_errors
            .iter()
            .map(|(repo, msg)| {
                json!({ "repo": display(repo, 120), "message": display(msg, 240) })
            })
            .collect();
        let omitted: Vec<Value> = s
            .omitted_large_files
            .iter()
            .map(|f| {
                json!({
                    "repo": f.repo,
                    "path": f.path,
                    "size": f.size,
                    "max_size": f.max_size,
                })
            })
            .collect();
        let mf = ui.move_feedback.as_ref().map(|fb| match fb {
            MoveFeedback::Pending { target_run } => json!({
                "kind": "pending",
                "target_run": target_run.0.as_ref(),
                "target_title": run_title_for(&s.runs, target_run),
            }),
            MoveFeedback::Queued {
                target_run,
                file_count,
            } => json!({
                "kind": "queued",
                "target_run": target_run.0.as_ref(),
                "target_title": run_title_for(&s.runs, target_run),
                "file_count": file_count,
            }),
            MoveFeedback::Applied { target_run } => json!({
                "kind": "applied",
                "target_run": target_run.0.as_ref(),
                "target_title": run_title_for(&s.runs, target_run),
            }),
            MoveFeedback::Failed {
                target_run,
                message,
            } => json!({
                "kind": "failed",
                "target_run": target_run.0.as_ref(),
                "target_title": run_title_for(&s.runs, target_run),
                "message": display(message, 240),
            }),
        });
        let eo = ui.extract_outcome.as_ref().map(|out| match out {
            ExtractOutcome::Pending => json!({ "kind": "pending" }),
            ExtractOutcome::Created {
                run,
                title,
                file_count,
            } => json!({
                "kind": "created",
                "run": run.0.as_ref(),
                "title": display(title, 180),
                "file_count": file_count,
            }),
            ExtractOutcome::Failed { message } => json!({
                "kind": "failed",
                "message": display(message, 240),
            }),
        });
        (
            s.revision,
            s.is_dirty(),
            s.dirty_added,
            s.dirty_removed,
            s.user_commits_above_megamerge,
            s.resolving_with_agent,
            s.origin_sync.up_to_date,
            s.origin_sync.behind_commits,
            errors,
            omitted,
            notice_for(s, ui),
            mf,
            eo,
            ui.terminal_picker_open && s.repo_names.len() > 1,
        )
    } else {
        (
            0,
            false,
            0,
            0,
            0,
            false,
            true,
            0,
            Vec::new(),
            Vec::new(),
            None,
            None,
            None,
            false,
        )
    };

    let mut obj = Map::new();
    obj.insert("project".into(), json!(project));
    obj.insert("snapshot_revision".into(), json!(snapshot_revision));
    obj.insert("snapshot_loaded".into(), json!(snapshot_loaded));
    obj.insert("surface".into(), json!(surface_str(surface)));
    put_opt(
        &mut obj,
        "primary_action",
        primary_action_str(surface, snapshot_loaded).map(Value::from),
    );
    obj.insert("can_open_terminal".into(), json!(can_launch));
    obj.insert("can_open_editor".into(), json!(can_launch));
    obj.insert("resolving_with_agent".into(), json!(resolving_with_agent));
    obj.insert("terminal_picker_open".into(), json!(terminal_picker_open));
    obj.insert("has_dirty".into(), json!(has_dirty));
    obj.insert("dirty_added".into(), json!(dirty_added));
    obj.insert("dirty_removed".into(), json!(dirty_removed));
    obj.insert("user_commits_above_megamerge".into(), json!(user_commits));
    obj.insert("repo_names".into(), json!(repo_names));
    obj.insert("included_run_count".into(), json!(included_run_count));
    obj.insert("runs".into(), json!(runs));
    obj.insert(
        "origin_sync".into(),
        json!({ "up_to_date": up_to_date, "behind_commits": behind_commits }),
    );
    put_opt(&mut obj, "last_notice", last_notice.map(Value::from));
    obj.insert("repo_errors".into(), json!(repo_errors));
    obj.insert("omitted_large_files".into(), json!(omitted_large_files));
    put_opt(&mut obj, "move_feedback", move_feedback);
    put_opt(&mut obj, "extract_outcome", extract_outcome);
    obj.insert(
        "has_surface".into(),
        json!(surface != ProjectWorkspaceSurface::EmptyNoRepos),
    );
    Value::Object(obj)
}

fn build_diff(
    snap: Option<&ProjectWorkspaceSnapshot>,
    ui: &WorkspaceUiState,
    project: &str,
    loading_repos: &[String],
) -> Value {
    let Some(s) = snap else {
        return json!({
            "project": project,
            "snapshot_revision": 0,
            "snapshot_loaded": false,
            "repo_names": loading_repos,
            "runs": [],
            "total_file_count": 0,
            "has_repo_errors": false,
            "has_omitted_files": false,
            "files": [],
        });
    };

    let repo_filter = ui.sanitized_repo_filter(s);
    let run_filter = ui.sanitized_run_filter(s);
    let selected_file = ui.sanitized_selected_file(
        s,
        repo_filter.as_deref(),
        run_filter.as_ref(),
    );
    let runs: Vec<Value> = s
        .runs
        .iter()
        .filter(|row| !ui.effective_excluded(s, &row.run))
        .map(|row| {
            json!({
                "id": row.run.0.as_ref(),
                "title": display(&row.title, 180),
            })
        })
        .collect();
    let visible =
        visible_combined_files(s, repo_filter.as_deref(), run_filter.as_ref());
    let files: Vec<Value> = visible
        .iter()
        .map(|file| {
            let selected = selected_file
                .as_ref()
                .is_some_and(|(r, p)| r == &file.repo && p == &file.path);
            let touched_by: Vec<String> = file
                .touched_by
                .iter()
                .map(|id| run_title_for(&s.runs, id))
                .collect();
            json!({
                "repo": file.repo,
                "path": file.path,
                "kind": change_kind_str(file.kind),
                "added": file.added,
                "removed": file.removed,
                "touched_by": touched_by,
                "selected": selected,
            })
        })
        .collect();

    let selected_state = selected_file.as_ref().map(|(repo, path)| {
        if ui.loaded_diff_for(s, repo, path).is_some() {
            json!({ "kind": "loaded", "slot": native_diff::SLOT })
        } else if let Some(outcome) = ui.diff_outcome_for(s, repo, path) {
            match outcome {
                DiffOutcome::Unavailable { reason } => {
                    let mut m = Map::new();
                    m.insert("kind".into(), json!("unavailable"));
                    put_opt(
                        &mut m,
                        "reason",
                        reason
                            .as_deref()
                            .filter(|r| !r.is_empty())
                            .map(|r| Value::from(display(r, 240))),
                    );
                    Value::Object(m)
                }
                DiffOutcome::Failed { message } => json!({
                    "kind": "failed",
                    "message": display(message, 240),
                }),
            }
        } else {
            json!({ "kind": "loading" })
        }
    });

    let mut obj = Map::new();
    obj.insert("project".into(), json!(project));
    obj.insert("snapshot_revision".into(), json!(s.revision));
    obj.insert("snapshot_loaded".into(), json!(true));
    obj.insert("repo_names".into(), json!(s.repo_names));
    put_opt(&mut obj, "repo_filter", repo_filter.map(Value::from));
    obj.insert("runs".into(), json!(runs));
    put_opt(
        &mut obj,
        "run_filter",
        run_filter.map(|id| Value::from(id.0.as_ref())),
    );
    obj.insert("total_file_count".into(), json!(s.combined_files.len()));
    obj.insert("has_repo_errors".into(), json!(!s.repo_errors.is_empty()));
    obj.insert(
        "has_omitted_files".into(),
        json!(!s.omitted_large_files.is_empty()),
    );
    obj.insert("files".into(), json!(files));
    put_opt(&mut obj, "selected_state", selected_state);
    Value::Object(obj)
}

fn build_conflicts(
    state: &RuneShellState,
    snap: &ProjectWorkspaceSnapshot,
    ui: &WorkspaceUiState,
    project: &str,
    compact: bool,
) -> Value {
    let can_open_editor =
        state.supports_client_workspace_terminal() && !compact;
    let model_choice = state.active_model_choice();
    let (provider, model) =
        map_provider_model_ref(&model_choice, |p, m| (p, m));
    let (_, effort, speed) = map_model_ref(&model_choice, |m, e, s| (m, e, s));

    let mut seen = BTreeSet::new();
    let mut colliding_runs = Vec::new();
    for conflict in &snap.conflicts {
        for run_id in &conflict.colliding_runs {
            if seen.insert(run_id.clone()) {
                colliding_runs.push(json!({
                    "id": run_id.0.as_ref(),
                    "title": run_title_for(&snap.runs, run_id),
                }));
            }
        }
    }

    let conflicts: Vec<Value> = snap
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
            let item_runs: Vec<String> = conflict
                .colliding_runs
                .iter()
                .map(|id| run_title_for(&snap.runs, id))
                .collect();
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
            let mut item = json!({
                "repo": conflict.repo,
                "path": conflict.path,
                "colliding_runs": item_runs,
                "resolution_state": resolution_state,
                "added": added,
                "removed": removed,
                "can_open_editor": can_open_editor,
            });
            if let Some(preview) = diff_preview {
                item["diff_preview"] = Value::from(preview);
            }
            item
        })
        .collect();

    let mut obj = Map::new();
    obj.insert("project".into(), json!(project));
    obj.insert("snapshot_revision".into(), json!(snap.revision));
    obj.insert("multi_repo".into(), json!(snap.repo_names.len() > 1));
    obj.insert(
        "resolving_with_agent".into(),
        json!(snap.resolving_with_agent),
    );
    obj.insert(
        "selected_model".into(),
        json!({
            "provider": provider,
            "model": model,
            "effort": effort,
            "speed": speed,
        }),
    );
    obj.insert("colliding_runs".into(), json!(colliding_runs));
    obj.insert("conflicts".into(), json!(conflicts));
    put_opt(
        &mut obj,
        "local_error",
        notice_for(snap, ui).map(Value::from),
    );
    Value::Object(obj)
}

fn build_move(
    state: &RuneShellState,
    snap: &ProjectWorkspaceSnapshot,
    ui: &WorkspaceUiState,
    project: &str,
    compact: bool,
) -> Value {
    let can_open_editor =
        state.supports_client_workspace_terminal() && !compact;
    let target_run_id = ui.sanitized_target_run(snap);
    let selected_file = ui.sanitized_selected_file(snap, None, None);
    let target_runs: Vec<Value> = snap
        .runs
        .iter()
        .filter(|row| !ui.effective_excluded(snap, &row.run))
        .map(|row| {
            json!({
                "id": row.run.0.as_ref(),
                "title": display(&row.title, 180),
                "selected": target_run_id.as_ref() == Some(&row.run),
            })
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

    let active_model = map_model_ref(
        &state.active_model_choice(),
        |model, effort, speed| json!({ "model": model, "effort": effort, "speed": speed }),
    );
    let dependency = ui.effective_dependency_block(snap).and_then(|block| {
        let first_run = block.blocking_runs.first()?;
        let blocking_runs: Vec<String> = block
            .blocking_runs
            .iter()
            .map(|id| run_title_for(&snap.runs, id))
            .collect();
        let paths: Vec<String> =
            block.paths.iter().map(|p| display(p, 240)).collect();
        Some(json!({
            "blocking_runs": blocking_runs,
            "first_run_id": first_run.0.as_ref(),
            "first_run_title": run_title_for(&snap.runs, first_run),
            "paths": paths,
            "selected_model": active_model,
        }))
    });
    let queued_slip = ui.effective_queued_route(snap).map(|queued| {
        json!({
            "target_title": run_title_for(&snap.runs, &queued.target_run),
            "file_count": queued.file_count,
        })
    });
    let dirty_files: Vec<Value> = snap
        .dirty_files
        .iter()
        .map(|dirty| {
            let selected = selected_file
                .as_ref()
                .is_some_and(|(r, p)| r == &dirty.repo && p == &dirty.path);
            json!({
                "repo": dirty.repo,
                "path": dirty.path,
                "kind": change_kind_str(dirty.kind),
                "added": dirty.added,
                "removed": dirty.removed,
                "selected": selected,
                "can_open_editor": can_open_editor,
            })
        })
        .collect();

    let mut obj = Map::new();
    obj.insert("project".into(), json!(project));
    obj.insert("snapshot_revision".into(), json!(snap.revision));
    obj.insert("multi_repo".into(), json!(snap.repo_names.len() > 1));
    obj.insert("dirty_file_count".into(), json!(snap.dirty_files.len()));
    obj.insert("dirty_repo_count".into(), json!(dirty_repo_count(snap)));
    obj.insert("dirty_added".into(), json!(snap.dirty_added));
    obj.insert("dirty_removed".into(), json!(snap.dirty_removed));
    obj.insert(
        "user_commits_above_megamerge".into(),
        json!(snap.user_commits_above_megamerge),
    );
    obj.insert("target_runs".into(), json!(target_runs));
    put_opt(&mut obj, "target_run", target_run.map(Value::from));
    put_opt(&mut obj, "target_title", target_title.map(Value::from));
    obj.insert("can_move_to_run".into(), json!(can_move_to_run));
    obj.insert("can_start_new_run".into(), json!(can_act));
    obj.insert("can_discard".into(), json!(can_act));
    obj.insert("confirming_discard".into(), json!(confirming_discard));
    put_opt(&mut obj, "discard_prompt", discard_prompt.map(Value::from));
    put_opt(
        &mut obj,
        "move_pending_title",
        move_pending_title.map(Value::from),
    );
    obj.insert("extract_pending".into(), json!(extract_pending));
    put_opt(&mut obj, "dependency", dependency);
    put_opt(&mut obj, "queued_slip", queued_slip);
    obj.insert("dirty_files".into(), json!(dirty_files));
    Value::Object(obj)
}

fn build_extract(
    state: &RuneShellState,
    snap: Option<&ProjectWorkspaceSnapshot>,
    ui: &WorkspaceUiState,
    project: &str,
) -> Value {
    let choice = state.active_model_choice();
    let model = (!choice.model.is_empty()).then(|| {
        map_model_ref(&choice, |model, effort, speed| {
            json!({ "model": model, "effort": effort, "speed": speed })
        })
    });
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

    let mut obj = Map::new();
    obj.insert("project".into(), json!(project));
    obj.insert(
        "snapshot_revision".into(),
        json!(snap.map(|s| s.revision).unwrap_or(0)),
    );
    obj.insert("can_start".into(), json!(can_start));
    obj.insert("phase".into(), json!(phase));
    put_opt(&mut obj, "model", model);
    put_opt(&mut obj, "created_run", created_run.map(Value::from));
    put_opt(&mut obj, "created_title", created_title.map(Value::from));
    obj.insert("file_count".into(), json!(file_count));
    put_opt(&mut obj, "error", error.map(Value::from));
    Value::Object(obj)
}

fn build_discard(
    snap: &ProjectWorkspaceSnapshot,
    ui: &WorkspaceUiState,
    project: &str,
) -> Value {
    let scope = snap.discard_scope();
    let confirming = ui.confirming_discard_valid(snap);
    let can_offer = ui.can_act_on_dirty(snap) && !confirming;
    let prompt = confirming.then(|| discard_confirm_prompt(snap));
    let repos: Vec<Value> = scope
        .repo_identities
        .iter()
        .map(|(repo, id)| {
            json!({
                "repo": repo,
                "megamerge_commit_id": id.megamerge_commit_id,
                "wc_commit_id": id.wc_commit_id,
                "user_commits_above_megamerge": id.user_commits_above_megamerge,
            })
        })
        .collect();
    let files: Vec<Value> = scope
        .dirty_files
        .iter()
        .map(|(repo, path, kind, added, removed)| {
            json!({
                "repo": repo,
                "path": path,
                "kind": change_kind_str(*kind),
                "added": added,
                "removed": removed,
            })
        })
        .collect();

    let mut obj = Map::new();
    obj.insert("project".into(), json!(project));
    obj.insert("snapshot_revision".into(), json!(snap.revision));
    obj.insert(
        "phase".into(),
        json!(if confirming { "confirming" } else { "idle" }),
    );
    obj.insert("can_offer".into(), json!(can_offer));
    put_opt(&mut obj, "prompt", prompt.map(Value::from));
    put_opt(&mut obj, "notice", notice_for(snap, ui).map(Value::from));
    obj.insert("repos".into(), json!(repos));
    obj.insert("files".into(), json!(files));
    obj.insert(
        "user_commits_above_megamerge".into(),
        json!(scope.user_commits_above_megamerge),
    );
    Value::Object(obj)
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

    map.insert(
        "workspace_rail".into(),
        build_rail(state, snap.as_ref(), ui, &project, &loading_repos, compact),
    );
    map.insert(
        "workspace_extract".into(),
        build_extract(state, snap.as_ref(), ui, &project),
    );

    let surface = match &snap {
        Some(s) => s.surface(),
        None if loading_repos.is_empty() => {
            ProjectWorkspaceSurface::EmptyNoRepos
        }
        None => ProjectWorkspaceSurface::CombinedDiff,
    };
    match surface {
        ProjectWorkspaceSurface::CombinedDiff => {
            map.insert(
                "workspace_diff".into(),
                build_diff(snap.as_ref(), ui, &project, &loading_repos),
            );
        }
        ProjectWorkspaceSurface::Conflicts => {
            if let Some(s) = snap.as_ref() {
                map.insert(
                    "workspace_conflicts".into(),
                    build_conflicts(state, s, ui, &project, compact),
                );
            }
        }
        ProjectWorkspaceSurface::YourChanges => {
            if let Some(s) = snap.as_ref() {
                map.insert(
                    "workspace_move".into(),
                    build_move(state, s, ui, &project, compact),
                );
                map.insert(
                    "workspace_discard".into(),
                    build_discard(s, ui, &project),
                );
            }
        }
        ProjectWorkspaceSurface::EmptyNoRepos => {}
    }
}

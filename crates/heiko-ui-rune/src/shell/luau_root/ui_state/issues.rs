//! Direct-bridge `window.state` projections for the Issues screens:
//! `issues_board`, `issue_detail`, and `issue_triage`.

use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::event::StopReason;
use heiko_ui_plugin::{
    client_surface::{bool_field, display_multiline_capped, str_field},
    points::{self, AtProject, IssueBook, IssueHead},
};
use heiko_ui_state::{
    attention::Attention,
    launch::LaunchState,
    route::{IssuesView, PROJECT_PARAM, Route},
    view::{RunStatus as ViewRunStatus, RunView},
    workspace::headless::run_attention,
};
use serde_json::{Map, Value, json};

use super::super::{
    canonical_digest as digest,
    display_capped as display,
    plugin_helpers::local_ui_get_raw,
};
use crate::{RuneShellState, plugins::contributions_by};

const TRIAGE_UI_NAMESPACE: &str = "heiko-issue-triage";
const PRIORITIES: &[&str] = &["P0", "P1", "P2", "P3"];

/// Populates `window.state` with Issues projections for the active route.
pub(super) fn insert(state: &RuneShellState, map: &mut Map<String, Value>) {
    if let Some(board) = capture_issues_board(state) {
        map.insert("issues_board".into(), board);
        return;
    }
    let Some((issue_id, project, launch_state_raw)) =
        state.with_workspace(|workspace| {
            let Route::Issue { issue } = workspace.route() else {
                return None;
            };
            Some((
                issue.clone(),
                workspace
                    .active_project_id()
                    .map(|id| id.0)
                    .unwrap_or_default(),
                workspace
                    .issue_launch(issue)
                    .map(|launch| launch.state.clone()),
            ))
        })
    else {
        return;
    };
    let found = (!project.is_empty())
        .then(|| {
            let at = AtProject::new(project.clone());
            contributions_by(state, points::ISSUES, &at)
                .into_iter()
                .find_map(|(_, book)| {
                    let issue = book.issue(&issue_id)?.clone();
                    Some((book, issue))
                })
        })
        .flatten();
    map.insert(
        "issue_detail".into(),
        capture_issue_detail(
            state,
            &issue_id,
            &project,
            launch_state_raw,
            found.as_ref(),
        ),
    );
    if let Some((book, issue)) = &found {
        map.insert(
            "issue_triage".into(),
            capture_issue_triage(state, &issue_id, &project, book, issue),
        );
    }
}

fn label_or(primary: &str, fallback: &str, limit: usize) -> String {
    if primary.is_empty() {
        fallback.to_owned()
    } else {
        display(primary, limit)
    }
}

fn run_view_status_mark(run: &RunView) -> &'static str {
    match run_attention(run) {
        Attention::Working { .. } => "working",
        Attention::Asks { .. }
        | Attention::WouldConflict { .. }
        | Attention::ConflictsOnMain { .. }
        | Attention::Queued(_) => "asks",
        Attention::ReadyToLand { .. } => "ready_to_land",
        Attention::Failed => "failed",
        Attention::Landed => "done",
        Attention::Interrupted | Attention::Dropped => "stopped",
        Attention::Idle => match &run.status {
            ViewRunStatus::Planning | ViewRunStatus::Running => "working",
            ViewRunStatus::Finished(StopReason::Stop) => "done",
            ViewRunStatus::Finished(StopReason::Error(_)) => "failed",
            ViewRunStatus::Interrupted
            | ViewRunStatus::Finished(
                StopReason::Cancelled | StopReason::Limit(_),
            ) => "stopped",
        },
    }
}

fn capture_issues_board(state: &RuneShellState) -> Option<Value> {
    let (route_view, route_column, route_filters, project, ws_runs) = state
        .with_workspace(|workspace| {
            let Route::Issues {
                view,
                column,
                filters,
            } = workspace.route()
            else {
                return None;
            };
            let ws_runs: BTreeMap<String, (String, &'static str)> = workspace
                .synced
                .runs
                .iter()
                .map(|run| {
                    let id = run.id.0.to_string();
                    let title = label_or(&run.title, &id, 180);
                    let status = run_view_status_mark(run);
                    (id, (title, status))
                })
                .collect();
            Some((
                *view,
                column.clone(),
                filters.clone(),
                workspace
                    .active_project_id()
                    .map(|id| id.0)
                    .unwrap_or_default(),
                ws_runs,
            ))
        })?;

    let mode = match route_view {
        IssuesView::List => "list",
        IssuesView::Board | IssuesView::Page(_) => "board",
    };

    let book_entry = if project.is_empty() {
        None
    } else {
        let at = AtProject::new(project.clone());
        contributions_by(state, points::ISSUES, &at)
            .into_iter()
            .next()
    };

    let Some((book_plugin, book)) = book_entry else {
        let controls_revision =
            digest(("empty", &project, mode, &route_column, &route_filters));
        return Some(json!({
            "revision": controls_revision,
            "controls_revision": controls_revision,
            "project": project,
            "mode": mode,
            "has_book": false,
            "has_moves": false,
            "can_create_issue": false,
            "total_count": 0,
            "filtered_count": 0,
            "selected_column": Value::Null,
            "columns": [],
            "filters": [],
            "views": [],
            "issues": [],
        }));
    };

    let known_filters: BTreeSet<&str> =
        book.filters.iter().map(|f| f.id.as_str()).collect();
    let effective_filters: Vec<&str> = route_filters
        .iter()
        .map(String::as_str)
        .filter(|id| known_filters.contains(id))
        .collect();

    let known_columns: BTreeSet<&str> =
        book.columns.iter().map(|c| c.id.as_str()).collect();
    let other_column_id = if known_columns.contains("other") {
        "__other__"
    } else {
        "other"
    };

    let mut seen_issues = BTreeSet::new();
    let visible_issues: Vec<&IssueHead> = book
        .issues
        .iter()
        .filter(|issue| {
            if !seen_issues.insert(issue.id.as_str()) {
                return false;
            }
            if let Some(required) = &issue.shown_by
                && !route_filters.contains(required)
            {
                return false;
            }
            effective_filters.iter().all(|active| {
                issue.tags.iter().any(|tag| tag == active)
                    || issue.shown_by.as_deref() == Some(*active)
            })
        })
        .collect();

    let mut col_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut ungrouped_count = 0usize;
    for issue in &visible_issues {
        if known_columns.contains(issue.column.as_str()) {
            *col_counts.entry(issue.column.as_str()).or_default() += 1;
        } else {
            ungrouped_count += 1;
        }
    }

    let mut col_titles: BTreeMap<&str, String> = BTreeMap::new();
    let mut raw_columns: Vec<(String, String, usize)> =
        Vec::with_capacity(book.columns.len() + 1);
    for column in &book.columns {
        let title = label_or(&column.title, &column.id, 80);
        col_titles.insert(column.id.as_str(), title.clone());
        let count = col_counts.get(column.id.as_str()).copied().unwrap_or(0);
        raw_columns.push((column.id.clone(), title, count));
    }
    if !book.columns.is_empty() && ungrouped_count > 0 {
        col_titles.insert(other_column_id, "Other".to_owned());
        raw_columns.push((
            other_column_id.to_owned(),
            "Other".to_owned(),
            ungrouped_count,
        ));
    }

    let selected_column = route_column
        .as_ref()
        .filter(|id| raw_columns.iter().any(|(col_id, _, _)| col_id == *id))
        .cloned()
        .or_else(|| raw_columns.first().map(|(col_id, _, _)| col_id.clone()));

    let columns: Vec<Value> = raw_columns
        .iter()
        .map(|(id, title, count)| {
            let selected = selected_column.as_deref() == Some(id.as_str());
            json!({
                "id": id,
                "title": title,
                "count": count,
                "selected": selected,
            })
        })
        .collect();

    let filters: Vec<Value> = book
        .filters
        .iter()
        .map(|filter| {
            json!({
                "id": filter.id,
                "label": label_or(&filter.label, &filter.id, 80),
                "active": route_filters.contains(&filter.id),
            })
        })
        .collect();

    let mut seen_view_ids = BTreeSet::new();
    let mut views = Vec::with_capacity(book.views.len());
    for (index, entry) in book.views.iter().enumerate() {
        let target_plugin = entry
            .link
            .plugin
            .clone()
            .unwrap_or_else(|| book_plugin.to_owned());
        let mut params = entry.link.params.clone();
        if !project.is_empty() {
            params
                .entry(PROJECT_PARAM.to_owned())
                .or_insert_with(|| project.clone());
        }
        let base_id =
            digest((&target_plugin, &entry.link.page, &params, &entry.label));
        let id = if seen_view_ids.contains(&base_id) {
            digest((&base_id, index))
        } else {
            base_id
        };
        seen_view_ids.insert(id.clone());
        views.push(json!({
            "id": id,
            "label": label_or(&entry.label, &entry.link.page, 80),
            "selected": matches!(
                route_view,
                IssuesView::Page(selected_index) if selected_index == index
            ),
        }));
    }

    let can_create_issue = book.save.is_some() && !project.is_empty();
    let controls_revision = digest((
        &project,
        mode,
        &selected_column,
        &route_filters,
        raw_columns
            .iter()
            .map(|(id, _, _)| id.as_str())
            .collect::<Vec<_>>(),
        book.filters
            .iter()
            .map(|f| f.id.as_str())
            .collect::<Vec<_>>(),
        &views,
        can_create_issue,
    ));

    let pending_issue_launches: BTreeSet<String> = state.with_workspace(|ws| {
        visible_issues
            .iter()
            .filter(|issue| {
                matches!(
                    ws.issue_launch(&issue.id).map(|launch| &launch.state),
                    Some(LaunchState::Pending)
                )
            })
            .map(|issue| issue.id.clone())
            .collect()
    });

    let issues: Vec<Value> = visible_issues
        .iter()
        .map(|issue| {
            let column = if known_columns.contains(issue.column.as_str()) {
                issue.column.as_str()
            } else if !book.columns.is_empty() {
                other_column_id
            } else {
                issue.column.as_str()
            };
            let column_title = col_titles
                .get(column)
                .map(String::as_str)
                .unwrap_or(issue.column.as_str());
            let (run_title, run_status) = match issue.runs.last() {
                Some(last_run) => {
                    let rid = last_run.0.as_ref();
                    match ws_runs.get(rid) {
                        Some((r_title, r_status)) => {
                            (Some(r_title.clone()), Some((*r_status).to_owned()))
                        }
                        None => (Some(display(rid, 180)), None),
                    }
                }
                None => (None, None),
            };
            let blocked_by = issue
                .waits_on
                .first()
                .map(|dep| display(&dep.id, 64))
                .filter(|id| !id.is_empty());
            let can_start_run = !project.is_empty()
                && !pending_issue_launches.contains(&issue.id)
                && issue.runs.is_empty()
                && issue.waits_on.is_empty()
                && column == "ready";

            json!({
                "id": issue.id,
                "revision": digest((&controls_revision, &issue.id, column, can_start_run)),
                "title": label_or(&issue.title, &issue.id, 180),
                "column": column,
                "column_title": column_title,
                "priority": display(&issue.priority, 32),
                "runs": issue.runs.len(),
                "run_title": run_title,
                "run_status": run_status,
                "blocked_by": blocked_by,
                "can_start_run": can_start_run,
            })
        })
        .collect();

    Some(json!({
        "revision": digest((&controls_revision, &issues)),
        "controls_revision": controls_revision,
        "project": project,
        "mode": mode,
        "has_book": true,
        "has_moves": !book.moves.is_empty(),
        "can_create_issue": can_create_issue,
        "total_count": book.issues.len(),
        "filtered_count": issues.len(),
        "selected_column": selected_column,
        "columns": columns,
        "filters": filters,
        "views": views,
        "issues": issues,
    }))
}

fn capture_issue_detail(
    state: &RuneShellState,
    issue_id: &str,
    project: &str,
    launch_state_raw: Option<LaunchState>,
    found: Option<&(IssueBook, IssueHead)>,
) -> Value {
    let found_issue = found.map(|(_, issue)| issue);
    let found_book = found.map(|(book, _)| book);
    let found_column = found
        .map(|(book, issue)| {
            book.columns
                .iter()
                .find(|c| c.id == issue.column)
                .map(|c| {
                    if c.title.is_empty() {
                        c.id.as_str()
                    } else {
                        c.title.as_str()
                    }
                })
                .unwrap_or(issue.column.as_str())
        })
        .unwrap_or_default();
    let has_matching_moves = found_book
        .is_some_and(|book| book.moves.iter().any(|p| p.issue == issue_id));

    let title = display(
        found_issue
            .map(|i| i.title.as_str())
            .filter(|t| !t.is_empty())
            .unwrap_or(issue_id),
        240,
    );
    let description = found_issue
        .map(|i| display_multiline_capped(&i.description, 16_384))
        .unwrap_or_default();
    let column = display(found_column, 80);
    let priority = found_issue
        .map(|i| display(&i.priority, 32))
        .unwrap_or_default();
    let show_priority_pill = !priority.is_empty() && found_book.is_none();
    let tags: Vec<String> = found_issue
        .map(|i| i.tags.iter().map(|tag| display(tag, 64)).collect())
        .unwrap_or_default();

    let mut run_ids = Vec::new();
    let mut runs = Vec::new();
    if let Some(issue) = found_issue {
        let mut raw_runs: Vec<(String, &'static str)> = issue
            .runs
            .iter()
            .map(|rid| (rid.0.to_string(), "working"))
            .collect();
        if let Some(made_in) = &issue.made_in {
            let id_str = made_in.0.to_string();
            if !raw_runs.iter().any(|(r, _)| r == &id_str) {
                raw_runs.push((id_str, "created in"));
            }
        }
        state.with_workspace(|ws| {
            for (rid, kind) in raw_runs {
                let run_title = ws
                    .synced
                    .runs
                    .iter()
                    .find(|r| r.id.0.as_ref() == rid)
                    .map(|r| display(&r.title, 180))
                    .unwrap_or_else(|| rid.clone());
                run_ids.push(rid.clone());
                runs.push(json!({
                    "id": rid,
                    "title": run_title,
                    "kind": kind,
                }));
            }
        });
    }

    fn map_deps(
        deps: &[heiko_ui_plugin::points::IssueRef],
    ) -> (Vec<&str>, Vec<Value>) {
        let ids = deps.iter().map(|d| d.id.as_str()).collect();
        let values = deps
            .iter()
            .map(|dep| {
                json!({
                    "id": dep.id,
                    "title": label_or(&dep.title, &dep.id, 180),
                })
            })
            .collect();
        (ids, values)
    }
    let (waits_ids, waits_on) = found_issue
        .map(|issue| map_deps(&issue.waits_on))
        .unwrap_or_default();
    let (blocks_ids, blocks) = found_issue
        .map(|issue| map_deps(&issue.blocks))
        .unwrap_or_default();

    let prs: Vec<Value> = found_issue
        .map(|issue| {
            issue
                .prs
                .iter()
                .map(|pr| {
                    json!({
                        "repo": display(&pr.repo, 120),
                        "number": pr.number,
                        "state": display(&pr.state, 32),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let (launch_state, launch_error) = match launch_state_raw {
        Some(LaunchState::Pending) => ("pending", None),
        Some(LaunchState::Failed(error)) => {
            ("failed", Some(display(&error, 240)))
        }
        None => ("idle", None),
    };

    let is_found = found_issue.is_some();
    let can_launch =
        is_found && !project.is_empty() && launch_state != "pending";
    let can_edit = is_found
        && !project.is_empty()
        && found_book.is_some_and(|book| book.edit.is_some());
    let has_triage = is_found && !project.is_empty() && found_book.is_some();
    let has_moves = has_matching_moves && !project.is_empty();

    let revision = digest((
        project,
        issue_id,
        is_found,
        &title,
        &column,
        launch_state,
        can_launch,
        can_edit,
        &waits_ids,
        &blocks_ids,
        &run_ids,
    ));

    json!({
        "revision": revision,
        "project": project,
        "issue": issue_id,
        "found": is_found,
        "title": title,
        "description": description,
        "column": column,
        "priority": priority,
        "show_priority_pill": show_priority_pill,
        "tags": tags,
        "runs": runs,
        "waits_on": waits_on,
        "blocks": blocks,
        "prs": prs,
        "launch_state": launch_state,
        "launch_error": launch_error,
        "can_launch": can_launch,
        "can_edit": can_edit,
        "has_triage": has_triage,
        "has_moves": has_moves,
    })
}

fn capture_issue_triage(
    state: &RuneShellState,
    issue_id: &str,
    project: &str,
    book: &IssueBook,
    issue: &IssueHead,
) -> Value {
    let current_column = &issue.column;
    let priority = display(&issue.priority, 32);
    let can_edit_priority = book.edit.as_deref().is_some_and(|a| !a.is_empty());

    let mut moves = Vec::new();
    let mut has_reason_slot = false;
    for answer in &issue.triage {
        let to = str_field(&answer.args, "to").unwrap_or_default();
        if to.is_empty() || answer.action.is_empty() {
            continue;
        }
        let label = label_or(&answer.label, &display(to, 64), 64);
        let needs_reason =
            to == "blocked" || bool_field(&answer.args, "needs_reason");
        has_reason_slot |= needs_reason;
        let move_rev = digest((
            project,
            issue_id,
            current_column,
            to,
            &label,
            needs_reason,
            &answer.action,
            &answer.args,
        ));
        moves.push(json!({
            "to": to,
            "label": label,
            "needs_reason": needs_reason,
            "revision": move_rev,
        }));
    }

    let proposals: Vec<Value> = book
        .moves_of(issue_id)
        .filter(|proposed| !proposed.id.is_empty())
        .map(|proposed| {
            let confirm_label =
                label_or(&proposed.confirm.label, "Confirm", 80);
            let refuse_label = label_or(&proposed.refuse.label, "Refuse", 80);
            let title = display(&proposed.title, 180);
            let line = display(&proposed.line, 320);
            let prop_rev = digest((
                project,
                issue_id,
                &proposed.id,
                current_column,
                &proposed.to,
                &title,
                &line,
                &confirm_label,
                &refuse_label,
                &proposed.confirm.action,
                &proposed.confirm.args,
                &proposed.refuse.action,
                &proposed.refuse.args,
            ));
            json!({
                "id": proposed.id,
                "project": project,
                "issue": issue_id,
                "base_column": current_column,
                "to": proposed.to,
                "title": title,
                "line": line,
                "confirm_label": confirm_label,
                "refuse_label": refuse_label,
                "revision": prop_rev,
            })
        })
        .collect();

    let feedback = local_ui_get_raw(
        state,
        TRIAGE_UI_NAMESPACE,
        &format!("feedback:{project}:{issue_id}"),
    )
    .and_then(|v| v.get("feedback").cloned());

    let revision = digest((
        project,
        issue_id,
        current_column,
        &priority,
        can_edit_priority,
        &moves,
        &proposals,
        &feedback,
    ));

    json!({
        "project": project,
        "issue": issue_id,
        "revision": revision,
        "current_column": current_column,
        "priority": priority,
        "can_edit_priority": can_edit_priority,
        "priorities": PRIORITIES,
        "moves": moves,
        "proposals": proposals,
        "has_reason_slot": has_reason_slot,
        "feedback": feedback,
    })
}

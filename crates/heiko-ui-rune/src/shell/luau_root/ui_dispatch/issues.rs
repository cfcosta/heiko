//! Direct-bridge action dispatch for the Issues screens:
//! `issues_board`, `issue_detail`, and `issue_triage`.

use std::collections::BTreeSet;

use heiko_ui_client::operation::OperationId;
use heiko_ui_plugin::points::{self, AtProject, IssueHead};
use heiko_ui_state::{
    launch::LaunchState,
    plugins::Origin,
    route::{IssuesView, PROJECT_PARAM, Route},
};
use rune::Tx;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::super::{
    canonical_digest as digest,
    display_capped as display,
    plugin_helpers::{local_ui_get, local_ui_set, plugin_input_text},
};
use crate::{
    RuneShellState,
    plugins::{
        ActionRefusal,
        contributions_by,
        dispatch_tracked_plugin_action,
    },
};

const TRIAGE_UI_NAMESPACE: &str = "heiko-issue-triage";
const PRIORITIES: &[&str] = &["P0", "P1", "P2", "P3"];

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum IssuesDispatchEvent {
    // Issues board
    IssuesBoardMode {
        mode: String,
    },
    IssuesBoardColumn {
        column: String,
    },
    IssuesBoardFilter {
        filter: String,
    },
    IssuesBoardOpenView {
        view: String,
    },
    IssuesBoardOpenIssue {
        issue: String,
    },
    IssuesBoardStartRun {
        id: String,
    },
    IssuesBoardNewIssue,

    // Issue detail
    IssueDetailBack,
    IssueDetailStartRun {
        project: String,
        issue: String,
    },
    IssueDetailOpenDep {
        project: String,
        issue: String,
    },
    IssueDetailOpenRun {
        run: String,
    },
    IssueDetailOpenEdit {
        project: String,
        issue: String,
    },

    // Issue triage
    IssueTriageSetPriority {
        project: String,
        issue: String,
        priority: String,
    },
    IssueTriageMove {
        project: String,
        issue: String,
        to: String,
        #[serde(default)]
        reason: Option<String>,
    },
    IssueTriageConfirmProposal {
        project: String,
        issue: String,
        move_id: String,
        base: String,
        #[serde(default)]
        to: Option<String>,
    },
    IssueTriageRefuseProposal {
        project: String,
        issue: String,
        move_id: String,
        base: String,
        #[serde(default)]
        to: Option<String>,
    },
}

/// Attempts to handle an Issues dispatch payload against live shell state.
pub(super) fn try_apply(
    state: &mut RuneShellState,
    _tx: Option<&mut Tx>,
    value: &Value,
) -> bool {
    let Ok(event) =
        serde_json::from_value::<IssuesDispatchEvent>(value.clone())
    else {
        return false;
    };
    match event {
        IssuesDispatchEvent::IssuesBoardMode { mode } => {
            apply_board_mode(state, &mode);
        }
        IssuesDispatchEvent::IssuesBoardColumn { column } => {
            apply_board_column(state, &column);
        }
        IssuesDispatchEvent::IssuesBoardFilter { filter } => {
            apply_board_filter(state, &filter);
        }
        IssuesDispatchEvent::IssuesBoardOpenView { view } => {
            apply_board_open_view(state, &view);
        }
        IssuesDispatchEvent::IssuesBoardOpenIssue { issue } => {
            apply_board_open_issue(state, &issue);
        }
        IssuesDispatchEvent::IssuesBoardStartRun { id } => {
            apply_board_start_run(state, &id);
        }
        IssuesDispatchEvent::IssuesBoardNewIssue => {
            apply_board_new_issue(state);
        }
        IssuesDispatchEvent::IssueDetailBack => {
            apply_detail_back(state);
        }
        IssuesDispatchEvent::IssueDetailStartRun { project, issue } => {
            apply_detail_start_run(state, &project, &issue);
        }
        IssuesDispatchEvent::IssueDetailOpenDep { project, issue } => {
            apply_detail_open_dep(state, &project, &issue);
        }
        IssuesDispatchEvent::IssueDetailOpenRun { run } => {
            apply_detail_open_run(state, &run);
        }
        IssuesDispatchEvent::IssueDetailOpenEdit { project, issue } => {
            apply_detail_open_edit(state, &project, &issue);
        }
        IssuesDispatchEvent::IssueTriageSetPriority {
            project,
            issue,
            priority,
        } => {
            apply_triage_set_priority(state, &project, &issue, &priority);
        }
        IssuesDispatchEvent::IssueTriageMove {
            project,
            issue,
            to,
            reason,
        } => {
            apply_triage_move(state, &project, &issue, &to, reason.as_deref());
        }
        IssuesDispatchEvent::IssueTriageConfirmProposal {
            project,
            issue,
            move_id,
            base,
            to,
        } => {
            apply_triage_proposal(
                state,
                &project,
                &issue,
                &move_id,
                &base,
                to.as_deref(),
                true,
            );
        }
        IssuesDispatchEvent::IssueTriageRefuseProposal {
            project,
            issue,
            move_id,
            base,
            to,
        } => {
            apply_triage_proposal(
                state,
                &project,
                &issue,
                &move_id,
                &base,
                to.as_deref(),
                false,
            );
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Issues Board
// ---------------------------------------------------------------------------

fn board_route_state(
    state: &RuneShellState,
) -> Option<(IssuesView, Option<String>, BTreeSet<String>, String)> {
    state.with_workspace(|workspace| {
        let Route::Issues {
            view,
            column,
            filters,
        } = workspace.route()
        else {
            return None;
        };
        Some((
            *view,
            column.clone(),
            filters.clone(),
            workspace
                .active_project_id()
                .map(|id| id.0)
                .unwrap_or_default(),
        ))
    })
}

fn live_issue_book(
    state: &RuneShellState,
    project: &str,
) -> Option<(&'static str, heiko_ui_plugin::points::IssueBook)> {
    if project.is_empty() {
        return None;
    }
    let at = AtProject::new(project.to_owned());
    contributions_by(state, points::ISSUES, &at)
        .into_iter()
        .next()
}

fn visible_issues_in<'a>(
    book: &'a heiko_ui_plugin::points::IssueBook,
    route_filters: &BTreeSet<String>,
) -> Vec<&'a IssueHead> {
    let known_filters: BTreeSet<&str> =
        book.filters.iter().map(|f| f.id.as_str()).collect();
    let effective_filters: Vec<&str> = route_filters
        .iter()
        .map(String::as_str)
        .filter(|id| known_filters.contains(id))
        .collect();
    let mut seen = BTreeSet::new();
    book.issues
        .iter()
        .filter(|issue| {
            if !seen.insert(issue.id.as_str()) {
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
        .collect()
}

fn apply_board_mode(state: &mut RuneShellState, mode: &str) {
    let Some((_, route_column, route_filters, _)) = board_route_state(state)
    else {
        return;
    };
    let view = match mode {
        "board" => IssuesView::Board,
        "list" => IssuesView::List,
        _ => return,
    };
    state.navigate_workspace(Route::Issues {
        view,
        column: route_column,
        filters: route_filters,
    });
}

fn apply_board_column(state: &mut RuneShellState, column: &str) {
    let Some((route_view, _, route_filters, project)) =
        board_route_state(state)
    else {
        return;
    };
    let Some((_, book)) = live_issue_book(state, &project) else {
        return;
    };
    let known_columns: BTreeSet<&str> =
        book.columns.iter().map(|c| c.id.as_str()).collect();
    let other_column_id = if known_columns.contains("other") {
        "__other__"
    } else {
        "other"
    };
    let visible = visible_issues_in(&book, &route_filters);
    let has_ungrouped = !book.columns.is_empty()
        && visible
            .iter()
            .any(|issue| !known_columns.contains(issue.column.as_str()));
    let valid = known_columns.contains(column)
        || (has_ungrouped && column == other_column_id);
    if !valid {
        return;
    }
    state.navigate_workspace(Route::Issues {
        view: route_view,
        column: Some(column.to_owned()),
        filters: route_filters,
    });
}

fn apply_board_filter(state: &mut RuneShellState, filter: &str) {
    let Some((route_view, route_column, mut route_filters, project)) =
        board_route_state(state)
    else {
        return;
    };
    let Some((_, book)) = live_issue_book(state, &project) else {
        return;
    };
    if !book.filters.iter().any(|f| f.id == filter) {
        return;
    }
    if !route_filters.remove(filter) {
        route_filters.insert(filter.to_owned());
    }
    state.navigate_workspace(Route::Issues {
        view: route_view,
        column: route_column,
        filters: route_filters,
    });
}

fn apply_board_open_view(state: &mut RuneShellState, view_id: &str) {
    let Some((_, _, _, project)) = board_route_state(state) else {
        return;
    };
    let Some((book_plugin, book)) = live_issue_book(state, &project) else {
        return;
    };
    let mut seen_ids = BTreeSet::new();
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
        let id = if seen_ids.contains(&base_id) {
            digest((&base_id, index))
        } else {
            base_id
        };
        seen_ids.insert(id.clone());
        if id == view_id {
            state.navigate_workspace(Route::Plugin {
                plugin: target_plugin,
                page: entry.link.page.clone(),
                params,
            });
            return;
        }
    }
}

fn apply_board_open_issue(state: &mut RuneShellState, issue_id: &str) {
    let Some((_, _, route_filters, project)) = board_route_state(state) else {
        return;
    };
    let Some((_, book)) = live_issue_book(state, &project) else {
        return;
    };
    let visible = visible_issues_in(&book, &route_filters);
    if !visible.iter().any(|issue| issue.id == issue_id) {
        return;
    }
    state.navigate_workspace(Route::issue(issue_id.to_owned()));
}

fn default_launch_model(
    state: &RuneShellState,
) -> heiko_ui_state::models::ModelChoice {
    let mut model = state.with_workspace(|ws| {
        let agent = if ws.synced.catalog.agent.is_empty() {
            "coder"
        } else {
            ws.synced.catalog.agent.as_str()
        };
        let mut choice = ws.synced.catalog.models.default_for(agent);
        if choice.model.is_empty()
            && let Some(first) = ws.synced.catalog.models.options.first()
        {
            choice.model = first.id.clone();
        }
        choice
    });
    model.effort = state.selected_effort;
    model.speed = state.selected_speed;
    model
}

fn apply_board_start_run(state: &mut RuneShellState, issue_id: &str) {
    let Some((_, _, route_filters, project)) = board_route_state(state) else {
        return;
    };
    if project.is_empty() {
        return;
    }
    let Some((_, book)) = live_issue_book(state, &project) else {
        return;
    };
    let known_columns: BTreeSet<&str> =
        book.columns.iter().map(|c| c.id.as_str()).collect();
    let other_column_id = if known_columns.contains("other") {
        "__other__"
    } else {
        "other"
    };
    let visible = visible_issues_in(&book, &route_filters);
    let Some(issue) = visible.iter().find(|i| i.id == issue_id) else {
        return;
    };
    let column = if known_columns.contains(issue.column.as_str()) {
        issue.column.as_str()
    } else if !book.columns.is_empty() {
        other_column_id
    } else {
        issue.column.as_str()
    };
    let is_pending = state.with_workspace(|ws| {
        matches!(
            ws.issue_launch(issue_id).map(|l| &l.state),
            Some(LaunchState::Pending)
        )
    });
    if is_pending
        || !issue.runs.is_empty()
        || !issue.waits_on.is_empty()
        || column != "ready"
    {
        return;
    }
    let title = if issue.title.is_empty() {
        issue.id.clone()
    } else {
        issue.title.clone()
    };
    let model = default_launch_model(state);
    let now = heiko_ui_state::class_a::now_nanos();
    let start_issue_id = issue_id.to_owned();
    state.update_workspace(|ws| {
        ((), ws.launch_issue(start_issue_id, title, model, now))
    });
}

fn apply_board_new_issue(state: &mut RuneShellState) {
    let Some((_, _, _, project)) = board_route_state(state) else {
        return;
    };
    if project.is_empty() {
        return;
    }
    let Some((_, book)) = live_issue_book(state, &project) else {
        return;
    };
    if book.save.is_none() {
        return;
    }
    state.navigate_workspace(Route::NewRun);
}

// ---------------------------------------------------------------------------
// Issue Detail
// ---------------------------------------------------------------------------

fn live_issue_route(
    state: &RuneShellState,
) -> Option<(String, String, Option<LaunchState>)> {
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
}

fn find_live_issue(
    state: &RuneShellState,
    project: &str,
    issue_id: &str,
) -> Option<(&'static str, heiko_ui_plugin::points::IssueBook, IssueHead)> {
    if project.is_empty() {
        return None;
    }
    let at = AtProject::new(project.to_owned());
    for (plugin, book) in contributions_by(state, points::ISSUES, &at) {
        if let Some(issue) = book.issue(issue_id) {
            return Some((plugin, book.clone(), issue.clone()));
        }
    }
    None
}

fn apply_detail_back(state: &mut RuneShellState) {
    if live_issue_route(state).is_none() {
        return;
    }
    state.update_workspace(|ws| ((), ws.return_to_issues()));
}

fn apply_detail_start_run(
    state: &mut RuneShellState,
    project: &str,
    issue_id: &str,
) {
    let Some((live_issue_id, live_project, launch_state)) =
        live_issue_route(state)
    else {
        return;
    };
    if project.is_empty()
        || project != live_project
        || issue_id != live_issue_id
        || matches!(launch_state, Some(LaunchState::Pending))
    {
        return;
    }
    let Some((_, _, head)) =
        find_live_issue(state, &live_project, &live_issue_id)
    else {
        return;
    };
    let found_title = if head.title.is_empty() {
        live_issue_id.clone()
    } else {
        head.title
    };
    let model = default_launch_model(state);
    let now = heiko_ui_state::class_a::now_nanos();
    state.update_workspace(|ws| {
        ((), ws.launch_issue(live_issue_id, found_title, model, now))
    });
}

fn apply_detail_open_dep(
    state: &mut RuneShellState,
    project: &str,
    dep_issue_id: &str,
) {
    let Some((live_issue_id, live_project, _)) = live_issue_route(state) else {
        return;
    };
    if project.is_empty() || project != live_project {
        return;
    }
    let Some((_, _, head)) =
        find_live_issue(state, &live_project, &live_issue_id)
    else {
        return;
    };
    let valid_dep = head.waits_on.iter().any(|d| d.id == dep_issue_id)
        || head.blocks.iter().any(|d| d.id == dep_issue_id);
    if !valid_dep {
        return;
    }
    state.navigate_workspace(Route::issue(dep_issue_id.to_owned()));
}

fn apply_detail_open_run(state: &mut RuneShellState, run_id: &str) {
    let Some((live_issue_id, live_project, _)) = live_issue_route(state) else {
        return;
    };
    let Some((_, _, head)) =
        find_live_issue(state, &live_project, &live_issue_id)
    else {
        return;
    };
    let valid_run = head.runs.iter().any(|r| r.0.as_ref() == run_id)
        || head
            .made_in
            .as_ref()
            .is_some_and(|r| r.0.as_ref() == run_id);
    if !valid_run {
        return;
    }
    state.apply(crate::ShellAction::Navigate(crate::ShellRoute::Run(
        run_id.to_owned(),
    )));
}

fn apply_detail_open_edit(
    state: &mut RuneShellState,
    project: &str,
    issue_id: &str,
) {
    let Some((live_issue_id, live_project, _)) = live_issue_route(state) else {
        return;
    };
    if project.is_empty()
        || project != live_project
        || issue_id != live_issue_id
    {
        return;
    }
    let Some((plugin, book, head)) =
        find_live_issue(state, &live_project, &live_issue_id)
    else {
        return;
    };
    if book.edit.is_none() {
        return;
    }
    crate::issue_controls::open_issue_edit(state, plugin, &head);
}

// ---------------------------------------------------------------------------
// Issue Triage
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PendingTriage {
    project: String,
    issue: String,
    label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredFeedback {
    request: Option<String>,
    feedback: Value,
}

fn triage_reason_input_key(project: &str, issue: &str) -> String {
    format!("{TRIAGE_UI_NAMESPACE}:reason:{project}:{issue}")
}

fn triage_pending_key(plugin: &str, request: &str) -> String {
    format!("pending:{plugin}:{request}")
}

fn triage_feedback_key(project: &str, issue: &str) -> String {
    format!("feedback:{project}:{issue}")
}

fn write_triage_feedback(
    state: &mut RuneShellState,
    project: &str,
    issue: &str,
    request: Option<String>,
    tone: &str,
    message: String,
) {
    let stored = StoredFeedback {
        request,
        feedback: json!({
            "tone": tone,
            "message": message,
        }),
    };
    local_ui_set(
        state,
        TRIAGE_UI_NAMESPACE,
        triage_feedback_key(project, issue),
        &stored,
    );
}

fn dispatch_triage_action(
    state: &mut RuneShellState,
    plugin: &'static str,
    project: &str,
    issue: &str,
    action: &str,
    args: &Value,
    label: String,
) {
    if action.is_empty() {
        return;
    }
    let mut origin = Origin::default();
    origin
        .params
        .insert("project".to_owned(), project.to_owned());
    let op_id = OperationId::new();
    match dispatch_tracked_plugin_action(
        state, plugin, action, args, &origin, op_id,
    ) {
        Ok(id) => {
            let request = id.to_string();
            let pending = PendingTriage {
                project: project.to_owned(),
                issue: issue.to_owned(),
                label: label.clone(),
            };
            local_ui_set(
                state,
                TRIAGE_UI_NAMESPACE,
                triage_pending_key(plugin, &request),
                &pending,
            );
            write_triage_feedback(
                state,
                project,
                issue,
                Some(request),
                "info",
                format!("{label}…"),
            );
        }
        Err(ActionRefusal::NoPrimaryAction) => {}
        Err(ActionRefusal::Unavailable | ActionRefusal::Ambiguous) => {
            write_triage_feedback(
                state,
                project,
                issue,
                None,
                "bad",
                "The triage request could not be sent.".to_owned(),
            );
        }
    }
}

fn apply_triage_set_priority(
    state: &mut RuneShellState,
    project: &str,
    issue_id: &str,
    priority: &str,
) {
    let Some((live_issue_id, live_project, _)) = live_issue_route(state) else {
        return;
    };
    if project.is_empty()
        || project != live_project
        || issue_id != live_issue_id
        || !PRIORITIES.contains(&priority)
    {
        return;
    }
    let Some((plugin, book, head)) =
        find_live_issue(state, &live_project, &live_issue_id)
    else {
        return;
    };
    let current_priority = display(&head.priority, 32);
    if current_priority == priority {
        return;
    }
    let Some(edit_action) = book.edit.as_deref().filter(|a| !a.is_empty())
    else {
        return;
    };
    dispatch_triage_action(
        state,
        plugin,
        project,
        issue_id,
        edit_action,
        &json!({ "issue": issue_id, "priority": priority }),
        format!("Priority {priority}"),
    );
}

fn apply_triage_move(
    state: &mut RuneShellState,
    project: &str,
    issue_id: &str,
    to: &str,
    reason: Option<&str>,
) {
    let Some((live_issue_id, live_project, _)) = live_issue_route(state) else {
        return;
    };
    if project.is_empty()
        || project != live_project
        || issue_id != live_issue_id
    {
        return;
    }
    let Some((plugin, _book, head)) =
        find_live_issue(state, &live_project, &live_issue_id)
    else {
        return;
    };
    let Some(offered) = head.triage.iter().find(|answer| {
        !answer.action.is_empty()
            && answer.args.get("to").and_then(Value::as_str) == Some(to)
    }) else {
        return;
    };
    let label = if offered.label.is_empty() {
        display(to, 64)
    } else {
        display(&offered.label, 64)
    };
    let needs_reason = to == "blocked"
        || offered
            .args
            .get("needs_reason")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let mut args = offered.args.clone();
    let effective_reason = reason
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            needs_reason.then(|| {
                plugin_input_text(
                    state,
                    &triage_reason_input_key(project, issue_id),
                )
                .trim()
                .to_owned()
            })
        })
        .filter(|text| !text.is_empty());
    if let Some(reason_text) = effective_reason
        && let Some(obj) = args.as_object_mut()
    {
        obj.insert("reason".to_owned(), Value::String(reason_text));
    }
    dispatch_triage_action(
        state,
        plugin,
        project,
        issue_id,
        &offered.action,
        &args,
        label,
    );
}

fn apply_triage_proposal(
    state: &mut RuneShellState,
    project: &str,
    issue_id: &str,
    move_id: &str,
    base: &str,
    to: Option<&str>,
    confirm: bool,
) {
    let Some((live_issue_id, live_project, _)) = live_issue_route(state) else {
        return;
    };
    if project.is_empty()
        || project != live_project
        || issue_id != live_issue_id
    {
        return;
    }
    let Some((plugin, book, head)) =
        find_live_issue(state, &live_project, &live_issue_id)
    else {
        return;
    };
    if head.column != base {
        return;
    }
    let Some(proposed) = book.moves_of(&live_issue_id).find(|p| {
        !p.id.is_empty()
            && p.id == move_id
            && to.is_none_or(|expected| p.to == expected)
    }) else {
        return;
    };
    let (action, args, label) = if confirm {
        let label = if proposed.confirm.label.is_empty() {
            "Confirm".to_owned()
        } else {
            display(&proposed.confirm.label, 80)
        };
        (&proposed.confirm.action, &proposed.confirm.args, label)
    } else {
        let label = if proposed.refuse.label.is_empty() {
            "Refuse".to_owned()
        } else {
            display(&proposed.refuse.label, 80)
        };
        (&proposed.refuse.action, &proposed.refuse.args, label)
    };
    dispatch_triage_action(
        state, plugin, project, issue_id, action, args, label,
    );
}

/// Records the host's completion or rejection for a tracked triage action.
pub(crate) fn finish_issue_triage(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) {
    let key = triage_pending_key(plugin, request);
    let pending: Option<PendingTriage> = state
        .local_plugin_ui
        .get_mut(TRIAGE_UI_NAMESPACE)
        .and_then(|map| map.remove(&key))
        .and_then(|value| serde_json::from_value(value).ok());
    let Some(pending) = pending else {
        return;
    };

    let current: Option<StoredFeedback> = local_ui_get(
        state,
        TRIAGE_UI_NAMESPACE,
        &triage_feedback_key(&pending.project, &pending.issue),
    );
    if let Some(current) = &current
        && current.request.as_deref() != Some(request)
    {
        return;
    }

    match error {
        Some(message) => {
            write_triage_feedback(
                state,
                &pending.project,
                &pending.issue,
                None,
                "bad",
                display(message, 240),
            );
        }
        None => {
            state.plugin_inputs.remove(&triage_reason_input_key(
                &pending.project,
                &pending.issue,
            ));
            write_triage_feedback(
                state,
                &pending.project,
                &pending.issue,
                None,
                "good",
                format!("{} applied.", pending.label),
            );
        }
    }
}

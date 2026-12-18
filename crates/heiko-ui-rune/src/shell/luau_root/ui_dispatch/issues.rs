//! Direct-bridge action dispatch for the Issues screens:
//! `issues_board`, `issue_detail`, and `issue_triage`.

use std::collections::BTreeSet;

use heiko_ui_client::operation::OperationId;
use heiko_ui_plugin::points::{self, AtProject, IssueBook, IssueHead};
use heiko_ui_state::{
    launch::LaunchState,
    plugins::Origin,
    route::{IssuesView, PROJECT_PARAM, Route},
};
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

use heiko_ui_client::bridge::IssuesCommand as IssuesDispatchEvent;

/// Applies an Issues command against live shell state.
pub(super) fn apply(state: &mut RuneShellState, event: IssuesDispatchEvent) {
    match event {
        IssuesDispatchEvent::IssuesBoardMode { mode } => {
            let next_view = match mode.as_str() {
                "board" => IssuesView::Board,
                "list" => IssuesView::List,
                _ => return,
            };
            update_board_route(state, |view, _, _| *view = next_view);
        }
        IssuesDispatchEvent::IssuesBoardColumn { column } => {
            update_board_route(state, |_, col, _| *col = Some(column));
        }
        IssuesDispatchEvent::IssuesBoardFilter { filter } => {
            update_board_route(state, |_, _, filters| {
                if !filters.remove(&filter) {
                    filters.insert(filter);
                }
            });
        }
        IssuesDispatchEvent::IssuesBoardOpenView { view } => {
            apply_board_open_view(state, &view);
        }
        IssuesDispatchEvent::IssuesBoardOpenIssue { issue }
        | IssuesDispatchEvent::IssueDetailOpenDep { issue } => {
            if !issue.is_empty() {
                state.navigate_workspace(Route::issue(issue));
            }
        }
        IssuesDispatchEvent::IssuesBoardStartRun { id } => {
            apply_board_start_run(state, &id);
        }
        IssuesDispatchEvent::IssuesBoardNewIssue => {
            state.navigate_workspace(Route::NewRun);
        }
        IssuesDispatchEvent::IssueDetailBack => {
            state.update_workspace(|ws| ((), ws.return_to_issues()));
        }
        IssuesDispatchEvent::IssueDetailStartRun { project, issue } => {
            apply_detail_start_run(state, &project, &issue);
        }
        IssuesDispatchEvent::IssueDetailOpenRun { run } => {
            if !run.is_empty() {
                state.apply(crate::ShellAction::Navigate(Route::run_id(run)));
            }
        }
        IssuesDispatchEvent::IssueDetailOpenEdit { project, issue } => {
            if let Some((plugin, book, head)) =
                resolve_live_issue(state, &project, &issue)
                && book.edit.is_some()
            {
                open_issue_edit(state, plugin, &head);
            }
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
}

// ---------------------------------------------------------------------------
// Issues Board & Detail Helpers
// ---------------------------------------------------------------------------

fn update_board_route(
    state: &mut RuneShellState,
    mutate: impl FnOnce(&mut IssuesView, &mut Option<String>, &mut BTreeSet<String>),
) {
    let next = state.with_workspace(|ws| {
        let Route::Issues {
            mut view,
            column,
            filters,
        } = ws.route().clone()
        else {
            return None;
        };
        let mut column = column;
        let mut filters = filters;
        mutate(&mut view, &mut column, &mut filters);
        Some(Route::Issues {
            view,
            column,
            filters,
        })
    });
    if let Some(route) = next {
        state.navigate_workspace(route);
    }
}

fn active_board_project(state: &RuneShellState) -> Option<String> {
    state.with_workspace(|ws| {
        matches!(ws.route(), Route::Issues { .. })
            .then(|| ws.active_project_id().map(|id| id.0))
            .flatten()
            .filter(|id| !id.is_empty())
    })
}

fn live_issue_book(
    state: &RuneShellState,
    project: &str,
) -> Option<(&'static str, IssueBook)> {
    if project.is_empty() {
        return None;
    }
    let at = AtProject::new(project.to_owned());
    contributions_by(state, points::ISSUES, &at)
        .into_iter()
        .next()
}

fn find_live_issue(
    state: &RuneShellState,
    project: &str,
    issue_id: &str,
) -> Option<(&'static str, IssueBook, IssueHead)> {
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

fn resolve_live_issue(
    state: &RuneShellState,
    project: &str,
    issue_id: &str,
) -> Option<(&'static str, IssueBook, IssueHead)> {
    let on_route = state.with_workspace(|ws| {
        matches!(ws.route(), Route::Issue { issue } if issue == issue_id)
            && ws.active_project_id().is_some_and(|id| id.0 == project)
    });
    if !on_route || project.is_empty() {
        return None;
    }
    find_live_issue(state, project, issue_id)
}

fn launch_issue_run(state: &mut RuneShellState, issue_id: String, title: &str) {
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
    let launch_title = if title.is_empty() {
        issue_id.clone()
    } else {
        title.to_owned()
    };
    let now = heiko_ui_state::class_a::now_nanos();
    state.update_workspace(|ws| {
        ((), ws.launch_issue(issue_id, launch_title, model, now))
    });
}

fn apply_board_open_view(state: &mut RuneShellState, view_id: &str) {
    let Some(project) = active_board_project(state) else {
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
        params
            .entry(PROJECT_PARAM.to_owned())
            .or_insert_with(|| project.clone());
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

fn apply_board_start_run(state: &mut RuneShellState, issue_id: &str) {
    let Some(project) = active_board_project(state) else {
        return;
    };
    let Some((_, book)) = live_issue_book(state, &project) else {
        return;
    };
    let Some(issue) = book.issue(issue_id) else {
        return;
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
        || issue.column != "ready"
    {
        return;
    }
    launch_issue_run(state, issue_id.to_owned(), &issue.title);
}

fn apply_detail_start_run(
    state: &mut RuneShellState,
    project: &str,
    issue_id: &str,
) {
    let is_pending = state.with_workspace(|ws| {
        matches!(
            ws.issue_launch(issue_id).map(|l| &l.state),
            Some(LaunchState::Pending)
        )
    });
    if is_pending {
        return;
    }
    let Some((_, _, head)) = resolve_live_issue(state, project, issue_id)
    else {
        return;
    };
    launch_issue_run(state, issue_id.to_owned(), &head.title);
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
    if !PRIORITIES.contains(&priority) {
        return;
    }
    let Some((plugin, book, head)) =
        resolve_live_issue(state, project, issue_id)
    else {
        return;
    };
    if display(&head.priority, 32) == priority {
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
    let Some((plugin, _book, head)) =
        resolve_live_issue(state, project, issue_id)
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
    let Some((plugin, book, head)) =
        resolve_live_issue(state, project, issue_id)
    else {
        return;
    };
    if head.column != base {
        return;
    }
    let Some(proposed) = book.moves_of(issue_id).find(|p| {
        !p.id.is_empty()
            && p.id == move_id
            && to.is_none_or(|expected| p.to == expected)
    }) else {
        return;
    };
    let (choice, default_label) = if confirm {
        (&proposed.confirm, "Confirm")
    } else {
        (&proposed.refuse, "Refuse")
    };
    let label = if choice.label.is_empty() {
        default_label.to_owned()
    } else {
        display(&choice.label, 80)
    };
    dispatch_triage_action(
        state,
        plugin,
        project,
        issue_id,
        &choice.action,
        &choice.args,
        label,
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

#[derive(Clone)]
pub(crate) struct PendingIssueEdit {
    request: Option<String>,
    title: String,
    description: String,
    error: Option<String>,
}

fn editing_key(issue: &str) -> String {
    format!("issue-edit.{issue}")
}

fn draft_key(issue: &str, field: &str) -> String {
    format!("issue-edit.{issue}.{field}.draft")
}

fn draft_text(
    s: &RuneShellState,
    plugin: &str,
    issue: &str,
    field: &str,
    fallback: &str,
) -> String {
    let key = draft_key(issue, field);
    if let Some(edit) = s.plugin_inputs.get(&format!("{plugin}:{key}")) {
        return edit.text.clone();
    }
    s.with_workspace(|ws| {
        ws.synced
            .ui_state
            .get(plugin, &key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    })
    .unwrap_or_else(|| fallback.to_owned())
}

/// Opens `issue`'s edit form, its fields seeded from the issue as it is.
pub(crate) fn open_issue_edit(
    state: &mut RuneShellState,
    plugin: &'static str,
    issue: &heiko_ui_plugin::points::IssueHead,
) {
    for (field, value) in
        [("title", &issue.title), ("description", &issue.description)]
    {
        let key = draft_key(&issue.id, field);
        let input = format!("{plugin}:{key}");
        state
            .plugin_inputs
            .insert(input.clone(), rune::TextEdit::new(value.clone()));
        state
            .synced_plugin_inputs
            .insert(input, (plugin.to_owned(), key.clone()));
        state.sync_plugin_input_to_workspace(plugin, &key);
    }
    crate::plugins::apply_plugin_request(
        state,
        plugin,
        heiko_ui_plugin::Request::Ui {
            key: editing_key(&issue.id),
            value: Some(serde_json::Value::Bool(true)),
        },
    );
}

/// Closes `issue`'s edit form and forgets its drafts.
fn close_issue_edit(
    state: &mut RuneShellState,
    plugin: &'static str,
    issue: &str,
) {
    for field in ["title", "description"] {
        let key = draft_key(issue, field);
        let input = format!("{plugin}:{key}");
        state.plugin_inputs.remove(&input);
        state.synced_plugin_inputs.remove(&input);
        state.clear_plugin_input_draft_in_workspace(plugin, &key);
    }
    crate::plugins::apply_plugin_request(
        state,
        plugin,
        heiko_ui_plugin::Request::Ui {
            key: editing_key(issue),
            value: None,
        },
    );
}

pub(crate) fn finish_issue_edit(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) {
    let Some(key) = state.issue_edits.iter().find_map(|(key, edit)| {
        (key.0 == plugin && edit.request.as_deref() == Some(request))
            .then(|| key.clone())
    }) else {
        return;
    };
    if let Some(error) = error {
        let edit = state
            .issue_edits
            .get_mut(&key)
            .expect("matching issue edit");
        edit.request = None;
        edit.error = Some(error.to_owned());
        return;
    }
    let edit = state.issue_edits.remove(&key).expect("matching issue edit");
    let (plugin, _, issue) = key;
    if draft_text(state, plugin, &issue, "title", "") == edit.title
        && draft_text(state, plugin, &issue, "description", "")
            == edit.description
    {
        close_issue_edit(state, plugin, &issue);
    }
}

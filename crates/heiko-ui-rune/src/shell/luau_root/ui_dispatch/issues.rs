//! Direct-bridge action dispatch for the Issues screens:
//! `issues_board`, `issue_detail`, and `issue_triage`.

use std::collections::BTreeSet;

use heiko_ui_client::{
    bridge::{
        IssuesCommand as IssuesDispatchEvent,
        command::{IssueTarget, MoveChoice},
        state::issues::IssueFeedback,
    },
    operation::OperationId,
};
use heiko_ui_plugin::points::{IssueBook, IssueHead};
use heiko_ui_state::{
    launch::LaunchState,
    plugins::Origin,
    route::{IssuesView, PROJECT_PARAM, Route},
};
use serde_json::{Value, json};

use super::super::{
    canonical_digest as digest,
    display_capped as display,
    plugin_helpers::plugin_input_text,
    tracker::{PRIORITIES, linked_runs, moves, proposals, reason_key, tracker},
};
use crate::{RuneShellState, plugins::dispatch_tracked_plugin_action};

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
        IssuesDispatchEvent::IssuesBoardOpenIssue { target } => {
            if resolve_board_issue(state, &target).is_some() {
                state.navigate_workspace(Route::issue(target.id));
            }
        }
        IssuesDispatchEvent::IssueDetailOpenDep { target, dependency } => {
            if let Some((_, _, head)) = resolve_live_issue(state, &target)
                && head
                    .waits_on
                    .iter()
                    .chain(&head.blocks)
                    .any(|link| link.id == dependency)
            {
                state.navigate_workspace(Route::issue(dependency));
            }
        }
        IssuesDispatchEvent::IssuesBoardStartRun { target } => {
            apply_board_start_run(state, &target)
        }
        IssuesDispatchEvent::IssuesBoardNewIssue => {
            state.navigate_workspace(Route::NewRun);
        }
        IssuesDispatchEvent::IssueDetailBack => {
            state.update_workspace(|ws| ((), ws.return_to_issues()));
        }
        IssuesDispatchEvent::IssueDetailStartRun { target } => {
            apply_detail_start_run(state, &target);
        }
        IssuesDispatchEvent::IssueDetailOpenRun { target, run } => {
            if let Some((_, _, head)) = resolve_live_issue(state, &target)
                && let Some((id, _)) =
                    linked_runs(&head).find(|(id, _)| id.0.as_ref() == run)
                && state.with_workspace(|ws| ws.owned_run(id).is_some())
            {
                state.navigate_workspace(Route::Run(id.clone()));
            }
        }
        IssuesDispatchEvent::IssueDetailOpenEdit { target } => {
            if let Some((plugin, book, head)) =
                resolve_live_issue(state, &target)
                && book.edit.is_some()
            {
                open_issue_edit(state, plugin, &head);
            }
        }
        IssuesDispatchEvent::IssueTriageSetPriority { target, priority } => {
            apply_triage_set_priority(state, &target, &priority);
        }
        IssuesDispatchEvent::IssueTriageMove { target, revision } => {
            apply_triage_move(state, &target, &revision);
        }
        IssuesDispatchEvent::IssueTriageAnswer { revision, choice } => {
            apply_triage_proposal(state, &revision, choice)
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

fn active_board_owner(
    state: &RuneShellState,
) -> Option<heiko_ui_plugin::OwnerId> {
    state.with_workspace(|ws| {
        matches!(ws.route(), Route::Issues { .. }).then_some(ws.project)
    })
}

fn resolve_live_issue(
    state: &RuneShellState,
    target: &IssueTarget,
) -> Option<(&'static str, IssueBook, IssueHead)> {
    if !state.with_workspace(|ws| {
        ws.project == target.owner
            && matches!(ws.route(),Route::Issue{issue} if issue==&target.id)
    }) {
        return None;
    }
    let (plugin, book) = tracker(state, target.owner)?;
    let head = book.issue(&target.id)?.clone();
    Some((plugin, book, head))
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
    let Some(project) = active_board_owner(state) else {
        return;
    };
    let Some((book_plugin, book)) = tracker(state, project) else {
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
            .or_insert_with(|| project.to_string());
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

fn resolve_board_issue(
    state: &RuneShellState,
    target: &IssueTarget,
) -> Option<IssueHead> {
    if active_board_owner(state)? != target.owner {
        return None;
    }
    let (_, book) = tracker(state, target.owner)?;
    book.issues.into_iter().find(|head| head.id == target.id)
}
fn apply_board_start_run(state: &mut RuneShellState, target: &IssueTarget) {
    let Some(issue) = resolve_board_issue(state, target) else {
        return;
    };
    let issue_id = target.id.as_str();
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

fn apply_detail_start_run(state: &mut RuneShellState, target: &IssueTarget) {
    let issue_id = target.id.as_str();
    let is_pending = state.with_workspace(|ws| {
        matches!(
            ws.issue_launch(issue_id).map(|l| &l.state),
            Some(LaunchState::Pending)
        )
    });
    if is_pending {
        return;
    }
    let Some((_, _, head)) = resolve_live_issue(state, target) else {
        return;
    };
    launch_issue_run(state, issue_id.to_owned(), &head.title);
}

// ---------------------------------------------------------------------------
// Issue Triage
// ---------------------------------------------------------------------------

/// At most one result per issue is visible. A newer action replaces the
/// previous request and a delayed receipt can no longer match it.
#[derive(Clone)]
pub(crate) enum Triage {
    Pending {
        request: OperationId,
        label: String,
        reason: Option<String>,
    },
    Applied(String),
    Failed(String),
}

impl Triage {
    pub(crate) fn feedback(&self) -> IssueFeedback {
        let (tone, message) = match self {
            Self::Pending { label, .. } => ("info", format!("{label}…")),
            Self::Applied(label) => ("good", format!("{label} applied.")),
            Self::Failed(message) => ("bad", message.clone()),
        };
        IssueFeedback { tone, message }
    }
}

fn dispatch_triage_action(
    state: &mut RuneShellState,
    plugin: &'static str,
    target: &IssueTarget,
    action: &str,
    mut args: Value,
    label: String,
    needs_reason: bool,
) {
    if action.is_empty() {
        return;
    }
    let reason = needs_reason
        .then(|| plugin_input_text(state, &reason_key(plugin, target)))
        .filter(|s| !s.trim().is_empty());
    if let Some(text) = &reason {
        args["reason"] = Value::String(text.trim().to_owned());
    }
    let mut origin = Origin::default();
    origin
        .params
        .insert(PROJECT_PARAM.to_owned(), target.owner.to_string());
    let status = match dispatch_tracked_plugin_action(
        state,
        plugin,
        action,
        &args,
        &origin,
        OperationId::new(),
    ) {
        Ok(request) => Triage::Pending {
            request,
            label,
            reason,
        },
        Err(_) => {
            Triage::Failed("The triage request could not be sent.".to_owned())
        }
    };
    state.triage.insert((plugin, target.clone()), status);
}

fn apply_triage_set_priority(
    state: &mut RuneShellState,
    target: &IssueTarget,
    priority: &str,
) {
    if !PRIORITIES.contains(&priority) {
        return;
    }
    let Some((plugin, book, head)) = resolve_live_issue(state, target) else {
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
        target,
        edit_action,
        json!({ "issue": target.id, "priority": priority }),
        format!("Priority {priority}"),
        false,
    );
}

fn apply_triage_move(
    state: &mut RuneShellState,
    target: &IssueTarget,
    revision: &str,
) {
    let Some((plugin, _, head)) = resolve_live_issue(state, target) else {
        return;
    };
    if let Some((view, answer)) = moves(plugin, target.owner, &head)
        .find(|(view, _)| view.revision == revision)
    {
        dispatch_triage_action(
            state,
            plugin,
            target,
            &answer.action,
            answer.args.clone(),
            view.label,
            view.needs_reason,
        );
    }
}

fn apply_triage_proposal(
    state: &mut RuneShellState,
    revision: &str,
    choice: MoveChoice,
) {
    let Some((owner, issue)) = state.with_workspace(|ws| match ws.route() {
        Route::Issues { .. } => Some((ws.project, None)),
        Route::Issue { issue } => Some((ws.project, Some(issue.clone()))),
        _ => None,
    }) else {
        return;
    };
    let Some((plugin, book)) = tracker(state, owner) else {
        return;
    };
    let Some((_, proposed)) = proposals(plugin, owner, &book, issue.as_deref())
        .find(|(id, _)| id == revision)
    else {
        return;
    };
    let (answer, fallback) = match choice {
        MoveChoice::Confirm => (&proposed.confirm, "Confirm"),
        MoveChoice::Refuse => (&proposed.refuse, "Refuse"),
    };
    let label = if answer.label.is_empty() {
        fallback.to_owned()
    } else {
        display(&answer.label, 80)
    };
    dispatch_triage_action(
        state,
        plugin,
        &IssueTarget {
            owner,
            id: proposed.issue.clone(),
        },
        &answer.action,
        answer.args.clone(),
        label,
        false,
    );
}

pub(crate) fn finish_issue_triage(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) {
    let Ok(request) = request.parse::<OperationId>() else {
        return;
    };
    for ((provider, target), status) in &mut state.triage {
        let Triage::Pending {
            request: pending,
            label,
            reason,
        } = status
        else {
            continue;
        };
        if *provider != plugin || *pending != request {
            continue;
        }
        *status = if let Some(message) = error {
            Triage::Failed(display(message, 240))
        } else {
            if let Some(sent) = reason {
                let key = reason_key(plugin, target);
                if state
                    .plugin_inputs
                    .get(&key)
                    .is_some_and(|draft| draft.text == *sent)
                {
                    state.plugin_inputs.remove(&key);
                }
            }
            Triage::Applied(std::mem::take(label))
        };
        return;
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

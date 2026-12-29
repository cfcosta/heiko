//! Direct-bridge action dispatch for the Issues screens:
//! `issues_board`, `issue_detail`, and `issue_triage`.

use std::collections::BTreeSet;

use heiko_ui_client::bridge::{
    IssuesCommand as IssuesDispatchEvent,
    command::{IssueTarget, MoveChoice},
    state::issues::IssueFeedback,
};
use heiko_ui_plugin::points::{IssueBook, IssueHead};
use heiko_ui_state::{
    launch::LaunchState,
    route::{IssuesView, OWNER_PARAM, Route},
};
use serde_json::{Value, json};

use super::super::{
    canonical_digest as digest,
    display_capped as display,
    issue_editor,
    plugin_helpers::plugin_input_text,
    tracker::{
        linked_runs,
        moves,
        proposals,
        ready_to_start,
        reason_key,
        tracker,
    },
};
use crate::{RuneShellState, state::submission};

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
            if matches!(state.route(), Route::Issues { .. } | Route::NewRun)
                && resolve_listed_issue(state, &target).is_some()
            {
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
            if matches!(state.route(), Route::Issues { .. })
                && let Some(issue) = resolve_listed_issue(state, &target)
                && ready_to_start(&issue)
            {
                launch_issue_run(state, target, issue);
            }
        }
        IssuesDispatchEvent::IssuesBoardNewIssue { owner } => {
            if active_board_owner(state) == Some(owner)
                && let Some((plugin, book)) = tracker(state, owner)
                && book.save.is_some()
            {
                issue_editor::open(state, plugin, String::new(), String::new());
            }
        }
        IssuesDispatchEvent::IssueEditorSave { id } => {
            issue_editor::submit(state, id)
        }
        IssuesDispatchEvent::IssueEditorCancel { id } => {
            issue_editor::cancel(state, id)
        }
        IssuesDispatchEvent::IssueDetailBack => {
            state.update_workspace(|ws| ((), ws.return_to_issues()));
        }
        IssuesDispatchEvent::IssueDetailStartRun { target } => {
            if let Some((_, _, issue)) = resolve_live_issue(state, &target)
                && (target.owner.agent().is_none() || ready_to_start(&issue))
            {
                launch_issue_run(state, target, issue);
            }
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
                issue_editor::open(state, plugin, head.title, head.description);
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
        matches!(ws.route(), Route::Issues { .. }).then_some(ws.owner)
    })
}

fn resolve_live_issue(
    state: &RuneShellState,
    target: &IssueTarget,
) -> Option<(&'static str, IssueBook, IssueHead)> {
    if !state.with_workspace(|ws| {
        ws.owner == target.owner
            && matches!(ws.route(),Route::Issue{issue} if issue==&target.id)
    }) {
        return None;
    }
    let (plugin, book) = tracker(state, target.owner)?;
    let head = book.issue(&target.id)?.clone();
    Some((plugin, book, head))
}

fn launch_issue_run(
    state: &mut RuneShellState,
    target: IssueTarget,
    issue: IssueHead,
) {
    if state.with_workspace(|ws| {
        matches!(
            ws.issue_launch(&target.id).map(|l| &l.state),
            Some(LaunchState::Pending)
        )
    }) {
        return;
    }
    let title = if issue.title.is_empty() {
        target.id.clone()
    } else {
        issue.title
    };
    if target.owner.agent().is_some() {
        // Load this owner's New run draft before deciding whether it needs a prompt.
        state.navigate_workspace(Route::NewRun);
        state.update_workspace(|ws| {
            ws.select_new_run_checkout(None);
            ws.select_new_run_issue(Some(target.id));
            ((), Vec::new())
        });
        if state.composer_text().is_empty()
            && !state.has_active_composer_images()
        {
            state.set_composer_text(format!("Work on {title}"));
        }
        return;
    }
    let model = state.active_model_choice();
    state.update_workspace(|ws| ((), ws.launch_issue(target.id, title, model)));
}

fn apply_board_open_view(state: &mut RuneShellState, view_id: &str) {
    let Some(owner) = active_board_owner(state) else {
        return;
    };
    let Some((book_plugin, book)) = tracker(state, owner) else {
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
            .entry(OWNER_PARAM.to_owned())
            .or_insert_with(|| owner.to_string());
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

fn resolve_listed_issue(
    state: &RuneShellState,
    target: &IssueTarget,
) -> Option<IssueHead> {
    if state.active_owner() != target.owner {
        return None;
    }
    let (_, book) = tracker(state, target.owner)?;
    book.issues.into_iter().find(|head| head.id == target.id)
}

// ---------------------------------------------------------------------------
// Issue Triage
// ---------------------------------------------------------------------------

type TriageKey = (&'static str, IssueTarget);

#[derive(Clone)]
pub(crate) struct TriageDraft {
    label: String,
    reason: Option<String>,
}

/// At most one result per issue is visible. A newer action replaces the
/// previous request and a delayed receipt can no longer match it.
#[derive(Clone, Default)]
pub(crate) struct TriageByIssue {
    saves: submission::PendingSaves<TriageKey, TriageDraft>,
    applied: std::collections::HashMap<TriageKey, String>,
}

impl TriageByIssue {
    fn record(&mut self, key: TriageKey, save: submission::Save<TriageDraft>) {
        self.applied.remove(&key);
        self.saves.insert(key, save);
    }

    pub(crate) fn feedback(&self, key: &TriageKey) -> Option<IssueFeedback> {
        let (tone, message) = match self.saves.get(key) {
            Some(submission::Save {
                draft,
                status: submission::Status::Pending { .. },
            }) => ("info", format!("{}…", draft.label)),
            Some(submission::Save {
                status: submission::Status::Failed(message),
                ..
            }) => ("bad", message.clone()),
            None => ("good", format!("{} applied.", self.applied.get(key)?)),
        };
        Some(IssueFeedback { tone, message })
    }

    fn finish(
        &mut self,
        receipt: &heiko_ui_plugin::client_surface::PluginActionFinished,
    ) -> Option<(TriageKey, TriageDraft)> {
        let (key, draft) = self
            .saves
            .finish_with_error(receipt, |message| display(message, 240))?;
        self.applied.insert(key.clone(), draft.label.clone());
        Some((key, draft))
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
    let save = submission::Save::send_with_error(
        state,
        target.owner,
        plugin,
        action,
        &args,
        TriageDraft { label, reason },
        "The triage request could not be sent.",
    );
    state.triage.record((plugin, target.clone()), save);
}

fn apply_triage_set_priority(
    state: &mut RuneShellState,
    target: &IssueTarget,
    priority: &str,
) {
    let Some((plugin, book, head)) = resolve_live_issue(state, target) else {
        return;
    };
    if head.priority == priority
        || !book.priorities.iter().any(|value| value == priority)
    {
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
        Route::Issues { .. } => Some((ws.owner, None)),
        Route::Issue { issue } => Some((ws.owner, Some(issue.clone()))),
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
    receipt: &heiko_ui_plugin::client_surface::PluginActionFinished,
) {
    let Some(((plugin, target), draft)) = state.triage.finish(receipt) else {
        return;
    };
    if let Some(sent) = draft.reason {
        let key = reason_key(plugin, &target);
        if state
            .plugin_inputs
            .get(&key)
            .is_some_and(|input| input.text == sent)
        {
            state.plugin_inputs.remove(&key);
        }
    }
}

#[cfg(test)]
mod triage_tests {
    use heiko_ui_client::operation::OperationId;
    use heiko_ui_plugin::{OwnerId, client_surface::PluginActionFinished};

    use super::*;

    fn target(id: &str) -> IssueTarget {
        IssueTarget {
            owner: OwnerId::Personal,
            id: id.to_owned(),
        }
    }

    fn receipt(
        plugin: &str,
        request: OperationId,
        error: Option<&str>,
    ) -> PluginActionFinished {
        PluginActionFinished {
            plugin: plugin.to_owned(),
            request,
            error: error.map(str::to_owned),
        }
    }

    #[test]
    fn triage_tracker_transitions_pending_applied_failed_and_drops_stale() {
        let mut tracker = TriageByIssue::default();
        let key = ("linear", target("ISS-1"));
        let req1 = OperationId::new();
        tracker.record(
            key.clone(),
            submission::Save::pending_with(
                "linear",
                req1,
                TriageDraft {
                    label: "Accept".to_owned(),
                    reason: Some("looks good".to_owned()),
                },
            ),
        );
        assert_eq!(
            tracker.feedback(&key).map(|f| (f.tone, f.message)),
            Some(("info", "Accept…".to_owned()))
        );

        // Newer action replaces previous pending request.
        let req2 = OperationId::new();
        tracker.record(
            key.clone(),
            submission::Save::pending_with(
                "linear",
                req2,
                TriageDraft {
                    label: "Priority P1".to_owned(),
                    reason: None,
                },
            ),
        );
        // Delayed receipt for req1 is ignored.
        assert!(tracker.finish(&receipt("linear", req1, None)).is_none());
        assert_eq!(
            tracker.feedback(&key).map(|f| (f.tone, f.message)),
            Some(("info", "Priority P1…".to_owned()))
        );

        // Matching success transitions to Applied.
        assert!(tracker.finish(&receipt("linear", req2, None)).is_some());
        assert_eq!(
            tracker.feedback(&key).map(|f| (f.tone, f.message)),
            Some(("good", "Priority P1 applied.".to_owned()))
        );

        // New dispatch clears prior Applied and failure transitions to Failed.
        let req3 = OperationId::new();
        tracker.record(
            key.clone(),
            submission::Save::pending_with(
                "linear",
                req3,
                TriageDraft {
                    label: "Close".to_owned(),
                    reason: None,
                },
            ),
        );
        assert!(
            tracker
                .finish(&receipt("linear", req3, Some("permission denied")))
                .is_none()
        );
        assert_eq!(
            tracker.feedback(&key).map(|f| (f.tone, f.message)),
            Some(("bad", "permission denied".to_owned()))
        );
    }
}

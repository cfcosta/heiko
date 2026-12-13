//! Issue triage and proposed-move decisions adapter (issue #332).
//!
//! Projects provider-owned manual triage offers (`IssueHead.triage`) and
//! matching `ProposedMove`s for the active issue, mounts the trusted native
//! reason input slot when a move accepts a reason, rechecks the live provider
//! state and exact `(project, issue, id, base)` before dispatching, and tracks
//! per-issue action feedback without letting stale results from other issues
//! overwrite the focused issue.

use heiko_ui_client::{
    issue_triage::{
        Action,
        Binding,
        Feedback,
        FeedbackTone,
        OfferedMove,
        PRIORITIES,
        ProposalCard,
        View,
    },
    operation::OperationId,
};
use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};
use heiko_ui_plugin::points::{self, AtProject};
use heiko_ui_state::{plugins::Origin, route::Route};
use rune::{El, TextEdit, col, edit_access, text_input};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{canonical_digest as digest, display_capped as display};
use crate::{
    RuneShellState,
    plugins::{
        ActionRefusal,
        contributions_by,
        dispatch_tracked_plugin_action,
    },
};

pub(super) const REASON_SLOT: &str = heiko_ui_client::issue_triage::REASON_SLOT;

const UI_NAMESPACE: &str = "heiko-issue-triage";
const PENDING_KEY_PREFIX: &str = "pending:";
const FEEDBACK_KEY_PREFIX: &str = "feedback:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PendingTriage {
    project: String,
    issue: String,
    label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredFeedback {
    request: Option<String>,
    feedback: Feedback,
}

#[derive(Clone, Debug, PartialEq)]
struct ResolvedMove {
    to: String,
    label: String,
    needs_reason: bool,
    action: String,
    args: Value,
}

#[derive(Clone, Debug, PartialEq)]
struct ResolvedProposal {
    id: String,
    base_column: String,
    confirm_label: String,
    confirm_action: String,
    confirm_args: Value,
    refuse_label: String,
    refuse_action: String,
    refuse_args: Value,
}

pub(crate) fn reason_input_key(project: &str, issue: &str) -> String {
    format!("{UI_NAMESPACE}:reason:{project}:{issue}")
}

fn pending_key(plugin: &str, request: &str) -> String {
    format!("{PENDING_KEY_PREFIX}{plugin}:{request}")
}

fn feedback_key(project: &str, issue: &str) -> String {
    format!("{FEEDBACK_KEY_PREFIX}{project}:{issue}")
}

fn read_stored_feedback(
    state: &RuneShellState,
    project: &str,
    issue: &str,
) -> Option<StoredFeedback> {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(&feedback_key(project, issue)))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

fn write_stored_feedback(
    state: &mut RuneShellState,
    project: &str,
    issue: &str,
    stored: &StoredFeedback,
) {
    if let Ok(value) = serde_json::to_value(stored) {
        state
            .local_plugin_ui
            .entry(UI_NAMESPACE)
            .or_default()
            .insert(feedback_key(project, issue), value);
    }
}

/// Records the host's completion or rejection for a tracked triage action.
///
/// Updates feedback strictly for the originating `(project, issue)` and only
/// when `request` is still the active tracked operation for that issue, so a
/// stale success for another issue (or an earlier superseded request) never
/// marks a failed move complete.
pub(crate) fn finish_action(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) {
    let key = pending_key(plugin, request);
    let pending: Option<PendingTriage> = state
        .local_plugin_ui
        .get_mut(UI_NAMESPACE)
        .and_then(|map| map.remove(&key))
        .and_then(|value| serde_json::from_value(value).ok());
    let Some(pending) = pending else {
        return;
    };

    let current = read_stored_feedback(state, &pending.project, &pending.issue);
    if let Some(current) = &current
        && current.request.as_deref() != Some(request)
    {
        return;
    }

    let stored = match error {
        Some(message) => StoredFeedback {
            request: None,
            feedback: Feedback {
                tone: FeedbackTone::Bad,
                message: display(message, 240),
            },
        },
        None => {
            state
                .plugin_inputs
                .remove(&reason_input_key(&pending.project, &pending.issue));
            StoredFeedback {
                request: None,
                feedback: Feedback {
                    tone: FeedbackTone::Good,
                    message: format!("{} applied.", pending.label),
                },
            }
        }
    };
    write_stored_feedback(state, &pending.project, &pending.issue, &stored);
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
            if let Ok(value) = serde_json::to_value(&pending) {
                state
                    .local_plugin_ui
                    .entry(UI_NAMESPACE)
                    .or_default()
                    .insert(pending_key(plugin, &request), value);
            }
            write_stored_feedback(
                state,
                project,
                issue,
                &StoredFeedback {
                    request: Some(request),
                    feedback: Feedback {
                        tone: FeedbackTone::Info,
                        message: format!("{label}…"),
                    },
                },
            );
        }
        Err(ActionRefusal::NoPrimaryAction) => {}
        Err(ActionRefusal::Unavailable | ActionRefusal::Ambiguous) => {
            write_stored_feedback(
                state,
                project,
                issue,
                &StoredFeedback {
                    request: None,
                    feedback: Feedback {
                        tone: FeedbackTone::Bad,
                        message: "The triage request could not be sent."
                            .to_owned(),
                    },
                },
            );
        }
    }
}

#[derive(PartialEq)]
pub(super) struct IssueTriage {
    pub(super) view: View,
    project: String,
    issue_id: String,
    plugin: &'static str,
    edit_action: Option<String>,
    offered_moves: Vec<ResolvedMove>,
    resolved_proposals: Vec<ResolvedProposal>,
}

impl IssueTriage {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let (issue_id, project) = state.with_workspace(|workspace| {
            let Route::Issue { issue } = workspace.route() else {
                return None;
            };
            let project = workspace.active_project_id()?.0;
            (!project.is_empty()).then(|| (issue.clone(), project))
        })?;

        let at = AtProject::new(project.clone());
        let mut found = None;
        for (plugin, book) in contributions_by(state, points::ISSUES, &at) {
            if let Some(issue) = book.issue(&issue_id) {
                found = Some((plugin, book.clone(), issue.clone()));
                break;
            }
        }
        let (plugin, book, issue) = found?;

        let current_column = issue.column.clone();
        let priority = display(&issue.priority, 32);
        let edit_action = book.edit.clone().filter(|action| !action.is_empty());
        let can_edit_priority = edit_action.is_some();
        let priorities: Vec<String> =
            PRIORITIES.iter().map(|level| (*level).to_owned()).collect();

        let mut moves = Vec::new();
        let mut offered_moves = Vec::new();
        for answer in &issue.triage {
            let to = answer
                .args
                .get("to")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if to.is_empty() || answer.action.is_empty() {
                continue;
            }
            let label = if answer.label.is_empty() {
                display(&to, 64)
            } else {
                display(&answer.label, 64)
            };
            let needs_reason = to == "blocked"
                || answer
                    .args
                    .get("needs_reason")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            let move_rev = digest((
                &project,
                &issue_id,
                &current_column,
                &to,
                &label,
                needs_reason,
                &answer.action,
                &answer.args,
            ));
            moves.push(OfferedMove {
                to: to.clone(),
                label: label.clone(),
                needs_reason,
                revision: move_rev,
            });
            offered_moves.push(ResolvedMove {
                to,
                label,
                needs_reason,
                action: answer.action.clone(),
                args: answer.args.clone(),
            });
        }

        let mut proposals = Vec::new();
        let mut resolved_proposals = Vec::new();
        for proposed in book.moves_of(&issue_id) {
            if proposed.id.is_empty() {
                continue;
            }
            let confirm_label = if proposed.confirm.label.is_empty() {
                "Confirm".to_owned()
            } else {
                display(&proposed.confirm.label, 80)
            };
            let refuse_label = if proposed.refuse.label.is_empty() {
                "Refuse".to_owned()
            } else {
                display(&proposed.refuse.label, 80)
            };
            let title = display(&proposed.title, 180);
            let line = display(&proposed.line, 320);
            let base_column = current_column.clone();
            let prop_rev = digest((
                &project,
                &issue_id,
                &proposed.id,
                &base_column,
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
            proposals.push(ProposalCard {
                id: proposed.id.clone(),
                project: project.clone(),
                issue: issue_id.clone(),
                base_column: base_column.clone(),
                to: proposed.to.clone(),
                title,
                line,
                confirm_label: confirm_label.clone(),
                refuse_label: refuse_label.clone(),
                revision: prop_rev,
            });
            resolved_proposals.push(ResolvedProposal {
                id: proposed.id.clone(),
                base_column,
                confirm_label,
                confirm_action: proposed.confirm.action.clone(),
                confirm_args: proposed.confirm.args.clone(),
                refuse_label,
                refuse_action: proposed.refuse.action.clone(),
                refuse_args: proposed.refuse.args.clone(),
            });
        }

        let has_reason_slot = moves.iter().any(|mv| mv.needs_reason);
        let feedback = read_stored_feedback(state, &project, &issue_id)
            .map(|stored| stored.feedback);

        let revision = digest((
            &project,
            &issue_id,
            &current_column,
            &priority,
            can_edit_priority,
            &moves,
            &proposals,
            &feedback,
        ));

        Some(Self {
            view: View {
                project: project.clone(),
                issue: issue_id.clone(),
                revision,
                current_column,
                priority,
                can_edit_priority,
                priorities,
                moves,
                proposals,
                has_reason_slot,
                feedback,
            },
            project,
            issue_id,
            plugin,
            edit_action,
            offered_moves,
            resolved_proposals,
        })
    }

    pub(super) fn draw_reason_input(
        &self,
        state: &RuneShellState,
        theme: &Theme,
    ) -> Option<El> {
        if !self.view.has_reason_slot {
            return None;
        }
        let field_key = reason_input_key(&self.project, &self.issue_id);
        let fallback = TextEdit::new("");
        let edit_ref = state.plugin_inputs.get(&field_key).unwrap_or(&fallback);
        let edit_key = field_key.clone();
        let expected_project = self.project.clone();
        let expected_issue = self.issue_id.clone();

        Some(
            col()
                .w_full()
                .min_w(0.0)
                .px(sp(3.0))
                .py(sp(1.5))
                .fill(theme.card)
                .border(size::LINE, theme.border)
                .radius(radius::CONTROL)
                .child(
                    text_input(edit_ref, text_style(Type::BODY))
                        .key("issue-triage-reason-input")
                        .label("Block reason")
                        .single_line()
                        .w_full()
                        .min_w(0.0)
                        .color(theme.text)
                        .placeholder(
                            "Reason for blocking (optional)",
                            theme.dim,
                        )
                        .on_edit(edit_access(move |s: &mut RuneShellState| {
                            let active_matches = s.with_workspace(|ws| {
                                ws.active_project_id()
                                    .is_some_and(|id| id.0 == expected_project)
                                    && matches!(
                                        ws.route(),
                                        Route::Issue { issue } if *issue == expected_issue
                                    )
                            });
                            if !active_matches {
                                return s.client_editors.ignore();
                            }
                            s.plugin_inputs
                                .entry(edit_key.clone())
                                .or_default()
                        })),
                ),
        )
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = Self::capture(state) else {
            return;
        };
        if live.project != self.project
            || live.issue_id != self.issue_id
            || !live.admits(binding)
        {
            return;
        }

        match &binding.action {
            Action::SetPriority {
                project,
                issue,
                priority,
            } => {
                let Some(action) = live.edit_action.as_deref() else {
                    return;
                };
                dispatch_triage_action(
                    state,
                    live.plugin,
                    project,
                    issue,
                    action,
                    &json!({ "issue": issue, "priority": priority }),
                    format!("Priority {priority}"),
                );
            }
            Action::Move {
                project,
                issue,
                to,
                reason,
            } => {
                let Some(offered) =
                    live.offered_moves.iter().find(|mv| mv.to == *to)
                else {
                    return;
                };
                let mut args = offered.args.clone();
                let effective_reason = reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        offered.needs_reason.then(|| {
                            state
                                .plugin_inputs
                                .get(&reason_input_key(project, issue))
                                .map(|edit| edit.text.trim().to_owned())
                                .unwrap_or_default()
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
                    live.plugin,
                    project,
                    issue,
                    &offered.action,
                    &args,
                    offered.label.clone(),
                );
            }
            Action::ConfirmProposal {
                project,
                issue,
                move_id,
                base,
            } => {
                let Some(proposal) =
                    live.resolved_proposals.iter().find(|card| {
                        card.id == *move_id && card.base_column == *base
                    })
                else {
                    return;
                };
                dispatch_triage_action(
                    state,
                    live.plugin,
                    project,
                    issue,
                    &proposal.confirm_action,
                    &proposal.confirm_args,
                    proposal.confirm_label.clone(),
                );
            }
            Action::RefuseProposal {
                project,
                issue,
                move_id,
                base,
            } => {
                let Some(proposal) =
                    live.resolved_proposals.iter().find(|card| {
                        card.id == *move_id && card.base_column == *base
                    })
                else {
                    return;
                };
                dispatch_triage_action(
                    state,
                    live.plugin,
                    project,
                    issue,
                    &proposal.refuse_action,
                    &proposal.refuse_args,
                    proposal.refuse_label.clone(),
                );
            }
        }
    }
}

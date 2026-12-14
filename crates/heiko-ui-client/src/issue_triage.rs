//! Bounded Issue triage and proposed-move decision contract for one issue.

use serde::{Deserialize, Serialize};

/// Trusted native child slot mounted when an offered move accepts a reason.
pub const REASON_SLOT: &str = "native/issue-triage-reason";

/// Canonical priority levels offered in the triage bar.
pub const PRIORITIES: [&str; 5] = ["P0", "P1", "P2", "P3", "P4"];

/// Maximum accepted byte length for an explicit move reason string.
pub const MAX_REASON_BYTES: usize = 512;

pub const LUAU_TYPES: &str = concat!(
    "export type IssueTriageFeedbackTone = \"info\" | \"good\" | \"bad\"\n",
    "export type IssueTriageFeedback = {\n",
    "    read tone: IssueTriageFeedbackTone,\n",
    "    read message: string,\n",
    "}\n",
    "export type IssueTriageMove = {\n",
    "    read to: string,\n",
    "    read label: string,\n",
    "    read needs_reason: boolean,\n",
    "    read revision: string,\n",
    "}\n",
    "export type IssueTriageProposal = {\n",
    "    read id: string,\n",
    "    read project: string,\n",
    "    read issue: string,\n",
    "    read base_column: string,\n",
    "    read to: string,\n",
    "    read title: string,\n",
    "    read line: string,\n",
    "    read confirm_label: string,\n",
    "    read refuse_label: string,\n",
    "    read revision: string,\n",
    "}\n",
    "export type IssueTriage = {\n",
    "    read project: string,\n",
    "    read issue: string,\n",
    "    read revision: string,\n",
    "    read current_column: string,\n",
    "    read priority: string,\n",
    "    read can_edit_priority: boolean,\n",
    "    read priorities: { read [number]: string },\n",
    "    read moves: { read [number]: IssueTriageMove },\n",
    "    read proposals: { read [number]: IssueTriageProposal },\n",
    "    read has_reason_slot: boolean,\n",
    "    read feedback: IssueTriageFeedback?,\n",
    "}\n",
    "export type IssueTriageAction =\n",
    "    | { read kind: \"set_priority\", read project: string, read issue: string, read priority: string }\n",
    "    | { read kind: \"move\", read project: string, read issue: string, read to: string, read reason: string? }\n",
    "    | { read kind: \"confirm_proposal\", read project: string, read issue: string, read move_id: string, read base: string }\n",
    "    | { read kind: \"refuse_proposal\", read project: string, read issue: string, read move_id: string, read base: string }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackTone {
    Info,
    Good,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feedback {
    pub tone: FeedbackTone,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferedMove {
    pub to: String,
    pub label: String,
    pub needs_reason: bool,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalCard {
    pub id: String,
    pub project: String,
    pub issue: String,
    pub base_column: String,
    pub to: String,
    pub title: String,
    pub line: String,
    pub confirm_label: String,
    pub refuse_label: String,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub project: String,
    pub issue: String,
    pub revision: String,
    pub current_column: String,
    pub priority: String,
    pub can_edit_priority: bool,
    pub priorities: Vec<String>,
    pub moves: Vec<OfferedMove>,
    pub proposals: Vec<ProposalCard>,
    pub has_reason_slot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<Feedback>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SetPriority {
        project: String,
        issue: String,
        priority: String,
    },
    Move {
        project: String,
        issue: String,
        to: String,
        #[serde(default)]
        reason: Option<String>,
    },
    ConfirmProposal {
        project: String,
        issue: String,
        move_id: String,
        base: String,
    },
    RefuseProposal {
        project: String,
        issue: String,
        move_id: String,
        base: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.project.is_empty() || self.issue.is_empty() {
            return None;
        }
        let revision = match &action {
            Action::SetPriority {
                project,
                issue,
                priority,
            } => {
                if !self.can_edit_priority
                    || *project != self.project
                    || *issue != self.issue
                    || *priority == self.priority
                    || !self.priorities.iter().any(|level| level == priority)
                {
                    return None;
                }
                self.revision.clone()
            }
            Action::Move {
                project,
                issue,
                to,
                reason,
            } => {
                if *project != self.project
                    || *issue != self.issue
                    || reason
                        .as_deref()
                        .is_some_and(|text| text.len() > MAX_REASON_BYTES)
                {
                    return None;
                }
                let offered = self.moves.iter().find(|mv| mv.to == *to)?;
                offered.revision.clone()
            }
            Action::ConfirmProposal {
                project,
                issue,
                move_id,
                base,
            }
            | Action::RefuseProposal {
                project,
                issue,
                move_id,
                base,
            } => {
                if *project != self.project || *issue != self.issue {
                    return None;
                }
                let proposal = self.proposals.iter().find(|card| {
                    card.id == *move_id
                        && card.project == *project
                        && card.issue == *issue
                        && card.base_column == *base
                })?;
                proposal.revision.clone()
            }
        };
        Some(Binding { action, revision })
    }
}

crate::common::impl_revision_view!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::assert_bind_admits_and_rejects_stale;

    fn sample_view() -> View {
        View {
            project: "alpha".into(),
            issue: "B".into(),
            revision: "view-rev-1".into(),
            current_column: "in_progress".into(),
            priority: "P1".into(),
            can_edit_priority: true,
            priorities: PRIORITIES.iter().map(|p| (*p).to_owned()).collect(),
            moves: vec![
                OfferedMove {
                    to: "ready".into(),
                    label: "Back to Ready".into(),
                    needs_reason: false,
                    revision: "mv-ready-1".into(),
                },
                OfferedMove {
                    to: "blocked".into(),
                    label: "Block".into(),
                    needs_reason: true,
                    revision: "mv-blocked-1".into(),
                },
                OfferedMove {
                    to: "done".into(),
                    label: "Close".into(),
                    needs_reason: false,
                    revision: "mv-done-1".into(),
                },
            ],
            proposals: vec![ProposalCard {
                id: "prop-1".into(),
                project: "alpha".into(),
                issue: "B".into(),
                base_column: "in_progress".into(),
                to: "done".into(),
                title: "Landed in alpha".into(),
                line: "Move B to Done?".into(),
                confirm_label: "Move to Done".into(),
                refuse_label: "Leave in In progress".into(),
                revision: "prop-rev-1".into(),
            }],
            has_reason_slot: true,
            feedback: None,
        }
    }

    #[test]
    fn issue_triage_binds_valid_actions_and_rejects_stale_or_mismatched_targets()
     {
        let view = sample_view();

        assert_bind_admits_and_rejects_stale(
            &view,
            Action::SetPriority {
                project: "alpha".into(),
                issue: "B".into(),
                priority: "P0".into(),
            },
            "view-rev-1",
        );
        let block = assert_bind_admits_and_rejects_stale(
            &view,
            Action::Move {
                project: "alpha".into(),
                issue: "B".into(),
                to: "blocked".into(),
                reason: Some("Waiting on API".into()),
            },
            "mv-blocked-1",
        );
        let confirm = assert_bind_admits_and_rejects_stale(
            &view,
            Action::ConfirmProposal {
                project: "alpha".into(),
                issue: "B".into(),
                move_id: "prop-1".into(),
                base: "in_progress".into(),
            },
            "prop-rev-1",
        );
        let refuse = assert_bind_admits_and_rejects_stale(
            &view,
            Action::RefuseProposal {
                project: "alpha".into(),
                issue: "B".into(),
                move_id: "prop-1".into(),
                base: "in_progress".into(),
            },
            "prop-rev-1",
        );

        // Active priority, unknown priority, cross-project, and unoffered moves are rejected.
        assert!(
            view.bind(Action::SetPriority {
                project: "alpha".into(),
                issue: "B".into(),
                priority: "P1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::SetPriority {
                project: "alpha".into(),
                issue: "B".into(),
                priority: "P9".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Move {
                project: "beta".into(),
                issue: "B".into(),
                to: "done".into(),
                reason: None,
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Move {
                project: "alpha".into(),
                issue: "B".into(),
                to: "in_review".into(),
                reason: None,
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ConfirmProposal {
                project: "alpha".into(),
                issue: "B".into(),
                move_id: "prop-1".into(),
                base: "ready".into(),
            })
            .is_none()
        );

        // Replacing the proposal (even with the same id) invalidates the old binding.
        let mut replaced = view.clone();
        replaced.proposals[0].to = "blocked".into();
        replaced.proposals[0].revision = "prop-rev-2".into();
        assert!(!replaced.admits(&confirm));
        assert!(!replaced.admits(&refuse));

        // Moving the issue to another column invalidates the old move binding.
        let mut moved = view;
        moved.current_column = "done".into();
        moved.moves[1].revision = "mv-blocked-2".into();
        assert!(!moved.admits(&block));
    }
}

//! Bounded Agents overview contract and exact row actions (issue #360).

use serde::{Deserialize, Serialize};

use crate::common::impl_revision_view;

/// Trusted native child slot for agent "Needs you" notices and questions.
pub const NEEDS_YOU_SLOT: &str = "native/agents-needs-you";

/// Number of bars drawn for an agent's daily allowance meter.
pub const ALLOWANCE_BARS: u32 = 25;

/// Upper bound on agents projected into one overview snapshot.
pub const MAX_AGENTS: usize = 256;

pub const LUAU_TYPES: &str = concat!(
    "export type AgentsOverviewStatus = \"working\" | \"waiting\" | \"paused\" | \"at_cap\" | \"broken\"\n",
    "export type AgentsOverviewWake = {\n",
    "\tread kind: string,\n",
    "\tread label: string,\n",
    "\tread error: boolean,\n",
    "}\n",
    "export type AgentsOverviewRow = {\n",
    "\tread id: string,\n",
    "\tread revision: string,\n",
    "\tread name: string,\n",
    "\tread purpose: string,\n",
    "\tread status: AgentsOverviewStatus,\n",
    "\tread status_label: string,\n",
    "\tread caption: string?,\n",
    "\tread sandbox_warning: string?,\n",
    "\tread wakes: { AgentsOverviewWake },\n",
    "\tread last_line: string?,\n",
    "\tread last_at_ms: number?,\n",
    "\tread allowance_percent: string,\n",
    "\tread allowance_lit: number,\n",
    "\tread allowance_total: number,\n",
    "\tread allowance_hot: boolean,\n",
    "\tread project_id: string?,\n",
    "\tread chat_run_id: string?,\n",
    "\tread has_chat: boolean,\n",
    "\tread can_allow_more: boolean,\n",
    "}\n",
    "export type AgentsOverview = {\n",
    "\tread revision: string,\n",
    "\tread total: number,\n",
    "\tread waits: number,\n",
    "\tread can_create: boolean,\n",
    "\tread has_needs_you: boolean,\n",
    "\tread rows: { AgentsOverviewRow },\n",
    "}\n",
    "export type AgentsOverviewAction =\n",
    "\t| { kind: \"open_chat\", id: string }\n",
    "\t| { kind: \"open_project\", id: string }\n",
    "\t| { kind: \"new_agent\" }\n",
    "\t| { kind: \"allow_more\", id: string }\n",
);

/// Coarse status of an agent on the overview page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusKind {
    Working,
    Waiting,
    Paused,
    AtCap,
    Broken,
}

/// One trigger or wake source shown on an agent row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeItem {
    pub kind: String,
    pub label: String,
    pub error: bool,
}

/// One projected agent row. Secret values are never projected here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentRow {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub purpose: String,
    pub status: StatusKind,
    pub status_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_warning: Option<String>,
    pub wakes: Vec<WakeItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_line: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at_ms: Option<i64>,
    pub allowance_percent: String,
    pub allowance_lit: u32,
    pub allowance_total: u32,
    pub allowance_hot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_run_id: Option<String>,
    pub has_chat: bool,
    pub can_allow_more: bool,
}

/// Bounded projection of the Agents overview screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub total: usize,
    pub waits: usize,
    pub can_create: bool,
    pub has_needs_you: bool,
    pub rows: Vec<AgentRow>,
}

/// Actions offered by the Agents overview screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    OpenChat { id: String },
    OpenProject { id: String },
    NewAgent {},
    AllowMore { id: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::OpenChat { id } => {
                let row = self.rows.iter().find(|entry| {
                    &entry.id == id
                        && entry.has_chat
                        && entry.project_id.is_some()
                        && entry.chat_run_id.is_some()
                })?;
                &row.revision
            }
            Action::OpenProject { id } => {
                let row = self.rows.iter().find(|entry| {
                    &entry.id == id && entry.project_id.is_some()
                })?;
                &row.revision
            }
            Action::AllowMore { id } => {
                let row = self
                    .rows
                    .iter()
                    .find(|entry| &entry.id == id && entry.can_allow_more)?;
                &row.revision
            }
            Action::NewAgent {} => {
                if !self.can_create {
                    return None;
                }
                &self.revision
            }
        };
        Some(Binding {
            action,
            revision: revision.clone(),
        })
    }
}

impl_revision_view!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::{
        assert_bind_admits_and_rejects_stale,
        assert_rejects_unknown_action_field,
    };

    fn sample_row(
        id: &str,
        revision: &str,
        has_chat: bool,
        project_id: Option<&str>,
        can_allow_more: bool,
    ) -> AgentRow {
        AgentRow {
            id: id.into(),
            revision: revision.into(),
            name: "pr-triage".into(),
            purpose: "Watch open pull requests".into(),
            status: if can_allow_more {
                StatusKind::AtCap
            } else {
                StatusKind::Waiting
            },
            status_label: if can_allow_more {
                "at its cap".into()
            } else {
                "waiting".into()
            },
            caption: None,
            sandbox_warning: None,
            wakes: vec![WakeItem {
                kind: "schedule".into(),
                label: "every 15m".into(),
                error: false,
            }],
            last_line: Some("Reviewed #412".into()),
            last_at_ms: Some(1_700_000_000_000),
            allowance_percent: "40%".into(),
            allowance_lit: 10,
            allowance_total: ALLOWANCE_BARS,
            allowance_hot: can_allow_more,
            project_id: project_id.map(str::to_owned),
            chat_run_id: has_chat.then(|| format!("run-{id}")),
            has_chat,
            can_allow_more,
        }
    }

    fn sample_view() -> View {
        View {
            revision: "view-rev-1".into(),
            total: 2,
            waits: 1,
            can_create: true,
            has_needs_you: true,
            rows: vec![
                sample_row("agent-a", "rev-a", true, Some("proj-a"), false),
                sample_row("agent-b", "rev-b", false, Some("proj-b"), true),
            ],
        }
    }

    #[test]
    fn binds_valid_actions_and_rejects_unavailable_targets() {
        let view = sample_view();

        assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenChat {
                id: "agent-a".into(),
            },
            "rev-a",
        );

        assert!(
            view.bind(Action::OpenChat {
                id: "agent-b".into(),
            })
            .is_none(),
            "missing chat must not bind"
        );

        assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenProject {
                id: "agent-b".into(),
            },
            "rev-b",
        );

        assert_bind_admits_and_rejects_stale(
            &view,
            Action::AllowMore {
                id: "agent-b".into(),
            },
            "rev-b",
        );

        assert!(
            view.bind(Action::AllowMore {
                id: "agent-a".into(),
            })
            .is_none(),
            "waiting agent must not bind allow_more"
        );

        assert_bind_admits_and_rejects_stale(
            &view,
            Action::NewAgent {},
            "view-rev-1",
        );
    }

    #[test]
    fn rejects_stale_revision_and_unknown_action_fields() {
        let view = sample_view();
        assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenChat {
                id: "agent-a".into(),
            },
            "rev-a",
        );
        assert_rejects_unknown_action_field::<Action>(
            r#"{"kind":"open_chat","id":"agent-a","extra":true}"#,
        );
    }
}

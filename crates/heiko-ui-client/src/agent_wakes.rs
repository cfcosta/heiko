//! Bounded read model and identity-bound actions for agent wake triggers and
//! scheduled items across the inspector preview and full wakes page (issue #363).

use serde::{Deserialize, Serialize};

/// Upper bound on trigger rows projected into one snapshot.
pub const MAX_TRIGGERS: usize = 64;

/// Upper bound on scheduled rows projected into one snapshot.
pub const MAX_SCHEDULED: usize = 64;

/// Default maximum wake rows shown in the compact inspector preview.
pub const DEFAULT_PREVIEW_LIMIT: usize = 6;

/// Reserved native child slot in `agent-panel.luau` for the inspector preview.
pub const WAKES_SLOT: &str = "native/agent-wakes-preview";

pub const LUAU_TYPES: &str = concat!(
    "export type AgentWakesPlacement = \"inspector_preview\" | \"full_page\"\n",
    "export type AgentWakeKind = \"trigger\" | \"scheduled\"\n",
    "export type AgentWakeTriggerRow = {\n",
    "    read name: string,\n",
    "    read kind_label: string,\n",
    "    read label: string,\n",
    "    read connection: string?,\n",
    "    read live: boolean?,\n",
    "    read next_ms: number?,\n",
    "    read last_ms: number?,\n",
    "    read error: string?,\n",
    "}\n",
    "export type AgentWakeScheduledRow = {\n",
    "    read agent: string,\n",
    "    read name: string,\n",
    "    read revision: string,\n",
    "    read repeats: boolean,\n",
    "    read next_ms: number,\n",
    "    read note: string?,\n",
    "    read pending: boolean,\n",
    "}\n",
    "export type AgentWakes = {\n",
    "    read revision: string,\n",
    "    read placement: AgentWakesPlacement,\n",
    "    read agent: string,\n",
    "    read project_id: string,\n",
    "    read total_count: number,\n",
    "    read preview_limit: number,\n",
    "    read triggers: { read [number]: AgentWakeTriggerRow },\n",
    "    read scheduled: { read [number]: AgentWakeScheduledRow },\n",
    "    read confirming: string?,\n",
    "    read can_open_full: boolean,\n",
    "    read can_go_back: boolean,\n",
    "}\n",
    "export type AgentWakesAction =\n",
    "    | { read kind: \"open_full\", read project_id: string }\n",
    "    | { read kind: \"back\" }\n",
    "    | { read kind: \"request_unschedule\", read agent: string, read name: string }\n",
    "    | { read kind: \"confirm_unschedule\", read agent: string, read name: string }\n",
    "    | { read kind: \"cancel_confirm\" }\n",
);

/// Where the wake schedule list is being rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    InspectorPreview,
    FullPage,
}

/// Distinguishes declared triggers (non-cancellable) from agent-created schedules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeKind {
    Trigger,
    Scheduled,
}

/// One declared wake trigger from `src/agent.luau` (never cancellable).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerRow {
    pub name: String,
    pub kind_label: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One agent-created scheduled wake, uniquely identified by `(agent, name, revision)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduledRow {
    pub agent: String,
    pub name: String,
    pub revision: String,
    pub repeats: bool,
    pub next_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub pending: bool,
}

/// Bounded projection of an agent's wake triggers and scheduled items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub placement: Placement,
    pub agent: String,
    pub project_id: String,
    pub total_count: usize,
    pub preview_limit: usize,
    pub triggers: Vec<TriggerRow>,
    pub scheduled: Vec<ScheduledRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirming: Option<String>,
    pub can_open_full: bool,
    pub can_go_back: bool,
}

/// Actions offered by the agent wakes slice.
///
/// `RequestUnschedule` and `ConfirmUnschedule` can ONLY bind to a live
/// [`ScheduledRow`] matching exact `(agent, name, row.revision)`; trigger rows
/// can never bind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    OpenFull { project_id: String },
    Back {},
    RequestUnschedule { agent: String, name: String },
    ConfirmUnschedule { agent: String, name: String },
    CancelConfirm {},
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    fn find_scheduled(&self, agent: &str, name: &str) -> Option<&ScheduledRow> {
        if agent.is_empty() || name.is_empty() || agent != self.agent {
            return None;
        }
        self.scheduled
            .iter()
            .find(|row| row.agent == agent && row.name == name)
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::OpenFull { project_id } => {
                if self.placement != Placement::InspectorPreview
                    || !self.can_open_full
                    || project_id.is_empty()
                    || *project_id != self.project_id
                {
                    return None;
                }
                &self.revision
            }
            Action::Back {} => {
                if self.placement != Placement::FullPage || !self.can_go_back {
                    return None;
                }
                &self.revision
            }
            Action::RequestUnschedule { agent, name } => {
                let row = self.find_scheduled(agent, name)?;
                if row.pending {
                    return None;
                }
                &row.revision
            }
            Action::ConfirmUnschedule { agent, name } => {
                let row = self.find_scheduled(agent, name)?;
                if row.pending
                    || self.confirming.as_deref() != Some(row.name.as_str())
                {
                    return None;
                }
                &row.revision
            }
            Action::CancelConfirm {} => {
                if self.confirming.is_none() {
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

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone())
            .is_some_and(|expected| expected == *binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view(placement: Placement) -> View {
        View {
            revision: "view-rev-1".into(),
            placement,
            agent: "beta".into(),
            project_id: "proj-beta".into(),
            total_count: 2,
            preview_limit: if placement == Placement::InspectorPreview {
                DEFAULT_PREVIEW_LIMIT
            } else {
                MAX_TRIGGERS + MAX_SCHEDULED
            },
            triggers: vec![TriggerRow {
                name: "pr-poll".into(),
                kind_label: "poll".into(),
                label: "github every 5m".into(),
                connection: None,
                live: None,
                next_ms: Some(1_700_000_300_000),
                last_ms: Some(1_700_000_000_000),
                error: None,
            }],
            scheduled: vec![ScheduledRow {
                agent: "beta".into(),
                name: "daily-digest".into(),
                revision: "sched-rev-1".into(),
                repeats: true,
                next_ms: 1_700_000_600_000,
                note: Some("09:00 · Send summary".into()),
                pending: false,
            }],
            confirming: None,
            can_open_full: placement == Placement::InspectorPreview,
            can_go_back: placement == Placement::FullPage,
        }
    }

    #[test]
    fn binds_scheduled_cancel_flow_and_refuses_triggers_and_wrong_agent() {
        let mut view = sample_view(Placement::FullPage);

        // Trigger row can NEVER bind RequestUnschedule or ConfirmUnschedule.
        assert!(
            view.bind(Action::RequestUnschedule {
                agent: "beta".into(),
                name: "pr-poll".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ConfirmUnschedule {
                agent: "beta".into(),
                name: "pr-poll".into(),
            })
            .is_none()
        );

        // Wrong agent with same schedule name is refused.
        assert!(
            view.bind(Action::RequestUnschedule {
                agent: "alpha".into(),
                name: "daily-digest".into(),
            })
            .is_none()
        );

        // ConfirmUnschedule before RequestUnschedule is refused.
        assert!(
            view.bind(Action::ConfirmUnschedule {
                agent: "beta".into(),
                name: "daily-digest".into(),
            })
            .is_none()
        );
        assert!(view.bind(Action::CancelConfirm {}).is_none());

        // RequestUnschedule binds with exact ScheduledRow revision.
        let req = view
            .bind(Action::RequestUnschedule {
                agent: "beta".into(),
                name: "daily-digest".into(),
            })
            .expect("scheduled row binds request_unschedule");
        assert_eq!(req.revision, "sched-rev-1");
        assert!(view.admits(&req));

        // Once confirming is open for that schedule, ConfirmUnschedule & CancelConfirm bind.
        view.confirming = Some("daily-digest".into());
        let confirm = view
            .bind(Action::ConfirmUnschedule {
                agent: "beta".into(),
                name: "daily-digest".into(),
            })
            .expect("confirming scheduled row binds confirm_unschedule");
        assert_eq!(confirm.revision, "sched-rev-1");
        assert!(view.admits(&confirm));
        assert!(view.bind(Action::CancelConfirm {}).is_some());

        // Replacing/renaming the schedule invalidates the stale confirm binding.
        view.scheduled[0].revision = "sched-rev-2".into();
        assert!(!view.admits(&confirm));

        // Pending row refuses both request and confirm.
        view.scheduled[0].revision = "sched-rev-1".into();
        view.scheduled[0].pending = true;
        assert!(!view.admits(&confirm));
        assert!(
            view.bind(Action::RequestUnschedule {
                agent: "beta".into(),
                name: "daily-digest".into(),
            })
            .is_none()
        );
    }

    #[test]
    fn enforces_placement_navigation_and_wire_roundtrip() {
        let preview = sample_view(Placement::InspectorPreview);
        let open = preview
            .bind(Action::OpenFull {
                project_id: "proj-beta".into(),
            })
            .expect("preview binds open_full");
        assert!(preview.admits(&open));
        assert!(
            preview
                .bind(Action::OpenFull {
                    project_id: "proj-alpha".into(),
                })
                .is_none()
        );
        assert!(preview.bind(Action::Back {}).is_none());

        let full = sample_view(Placement::FullPage);
        let back = full.bind(Action::Back {}).expect("full page binds back");
        assert!(full.admits(&back));
        assert!(
            full.bind(Action::OpenFull {
                project_id: "proj-beta".into(),
            })
            .is_none()
        );

        let encoded = serde_json::to_value(&full).expect("serialize view");
        let decoded: View =
            serde_json::from_value(encoded).expect("deserialize view");
        assert_eq!(decoded, full);

        let unknown =
            serde_json::from_str::<Action>(r#"{"kind":"back","extra":true}"#);
        assert!(unknown.is_err());
    }
}

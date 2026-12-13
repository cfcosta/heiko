//! Bounded read model and revision-bound actions for the agent run banner,
//! event cards, and inspector summary (issue #362).

use serde::{Deserialize, Serialize};

pub use crate::agents_overview::StatusKind;

/// Reserved native child slot for the agent wake schedules preview (#363).
pub const WAKES_SLOT: &str = "native/agent-wakes-preview";

/// Reserved native child slot for the agent keys preview (#364).
pub const KEYS_SLOT: &str = "native/agent-keys-preview";

/// Number of bars drawn for an agent's daily allowance meter.
pub const ALLOWANCE_BARS: u32 = 25;

/// Upper bound on versions projected into one agent panel snapshot.
pub const MAX_VERSIONS: usize = 32;

/// Upper bound on recent event cards projected into one agent panel snapshot.
pub const MAX_EVENT_CARDS: usize = 16;

/// Upper bound on event rows projected inside one event card.
pub const MAX_EVENTS_PER_CARD: usize = 32;

/// Upper bound in bytes on sanitized diagnostic strings (`sandbox_warning`,
/// `broken_error`).
pub const MAX_DIAGNOSTIC_BYTES: usize = 240;

/// Upper bound in bytes on an event row's `data_preview`.
pub const MAX_DATA_PREVIEW_BYTES: usize = 240;

pub const LUAU_TYPES: &str = concat!(
    "export type AgentPanelStatus = \"working\" | \"waiting\" | \"paused\" | \"at_cap\" | \"broken\"\n",
    "export type AgentVersionState = \"live\" | \"failed\" | \"earlier\"\n",
    "export type AgentVersionRow = {\n",
    "    read commit_short: string,\n",
    "    read summary: string,\n",
    "    read state: AgentVersionState,\n",
    "    read passed_tests: number,\n",
    "    read total_tests: number,\n",
    "}\n",
    "export type AgentEventRow = {\n",
    "    read kind: string,\n",
    "    read trigger: string,\n",
    "    read id: string,\n",
    "    read data_preview: string,\n",
    "    read time: string,\n",
    "}\n",
    "export type AgentEventCard = {\n",
    "    read count: number,\n",
    "    read span: string,\n",
    "    read events: { AgentEventRow },\n",
    "}\n",
    "export type AgentPanel = {\n",
    "    read revision: string,\n",
    "    read run_id: string,\n",
    "    read agent: string,\n",
    "    read status: AgentPanelStatus,\n",
    "    read status_label: string,\n",
    "    read model: string,\n",
    "    read effort: string,\n",
    "    read queued: number,\n",
    "    read waits: number,\n",
    "    read allowance_percent: string,\n",
    "    read allowance_lit: number,\n",
    "    read allowance_total: number,\n",
    "    read can_pause: boolean,\n",
    "    read can_resume: boolean,\n",
    "    read can_allow_more: boolean,\n",
    "    read can_open_details: boolean,\n",
    "    read versions: { AgentVersionRow },\n",
    "    read latest_events: { AgentEventCard },\n",
    "    read sandbox_warning: string?,\n",
    "    read broken_error: string?,\n",
    "    read has_wakes_slot: boolean,\n",
    "    read has_keys_slot: boolean,\n",
    "}\n",
    "export type AgentPanelAction =\n",
    "    | { read kind: \"pause\", read agent: string }\n",
    "    | { read kind: \"resume\", read agent: string }\n",
    "    | { read kind: \"allow_more\", read agent: string }\n",
    "    | { read kind: \"open_details\" }\n",
);

/// Deployment state of one version of an agent's `src/agent.luau`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionState {
    Live,
    Failed,
    Earlier,
}

/// One projected version row, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionRow {
    pub commit_short: String,
    pub summary: String,
    pub state: VersionState,
    pub passed_tests: usize,
    pub total_tests: usize,
}

/// One parsed event inside an agent event batch card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventRow {
    pub kind: String,
    pub trigger: String,
    pub id: String,
    pub data_preview: String,
    pub time: String,
}

/// One parsed `[events · N · span]` user message rendered as an event card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventCard {
    pub count: usize,
    pub span: String,
    pub events: Vec<EventRow>,
}

/// Bounded projection of an agent's run banner, event cards, and inspector
/// summary. Absent (`None`) for ordinary non-agent runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub run_id: String,
    pub agent: String,
    pub status: StatusKind,
    pub status_label: String,
    pub model: String,
    pub effort: String,
    pub queued: usize,
    pub waits: usize,
    pub allowance_percent: String,
    pub allowance_lit: u32,
    pub allowance_total: u32,
    pub can_pause: bool,
    pub can_resume: bool,
    pub can_allow_more: bool,
    pub can_open_details: bool,
    pub versions: Vec<VersionRow>,
    pub latest_events: Vec<EventCard>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_warning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken_error: Option<String>,
    pub has_wakes_slot: bool,
    pub has_keys_slot: bool,
}

/// Actions offered by the agent run banner and inspector summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Pause { agent: String },
    Resume { agent: String },
    AllowMore { agent: String },
    OpenDetails {},
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.revision.is_empty()
            || self.run_id.is_empty()
            || self.agent.is_empty()
        {
            return None;
        }
        let allowed = match &action {
            Action::Pause { agent } => {
                agent == &self.agent
                    && self.can_pause
                    && self.status != StatusKind::Paused
            }
            Action::Resume { agent } => {
                agent == &self.agent
                    && self.can_resume
                    && self.status == StatusKind::Paused
            }
            Action::AllowMore { agent } => {
                agent == &self.agent
                    && self.can_allow_more
                    && self.status == StatusKind::AtCap
            }
            Action::OpenDetails {} => self.can_open_details,
        };
        allowed.then(|| Binding {
            action,
            revision: self.revision.clone(),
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

    fn sample_view(status: StatusKind) -> View {
        let paused = status == StatusKind::Paused;
        let at_cap = status == StatusKind::AtCap;
        View {
            revision: "panel-rev-1".into(),
            run_id: "run-pr-triage".into(),
            agent: "pr-triage".into(),
            status,
            status_label: match status {
                StatusKind::Working => "working",
                StatusKind::Waiting => "waiting",
                StatusKind::Paused => "paused",
                StatusKind::AtCap => "at its cap",
                StatusKind::Broken => "broken",
            }
            .into(),
            model: "gpt-6-luna".into(),
            effort: "low".into(),
            queued: 2,
            waits: 1,
            allowance_percent: "40%".into(),
            allowance_lit: 10,
            allowance_total: ALLOWANCE_BARS,
            can_pause: !paused,
            can_resume: paused,
            can_allow_more: at_cap,
            can_open_details: true,
            versions: vec![
                VersionRow {
                    commit_short: "a1b2c3d4".into(),
                    summary: "Filter draft PRs".into(),
                    state: VersionState::Live,
                    passed_tests: 3,
                    total_tests: 3,
                },
                VersionRow {
                    commit_short: "9f8e7d6c".into(),
                    summary: "Initial watcher".into(),
                    state: VersionState::Earlier,
                    passed_tests: 1,
                    total_tests: 1,
                },
            ],
            latest_events: vec![EventCard {
                count: 1,
                span: "14:27:03".into(),
                events: vec![EventRow {
                    kind: "schedule".into(),
                    trigger: "morning".into(),
                    id: "morning:1791900000".into(),
                    data_preview: r#"{"due":1791900000}"#.into(),
                    time: "14:27:03".into(),
                }],
            }],
            sandbox_warning: None,
            broken_error: None,
            has_wakes_slot: true,
            has_keys_slot: true,
        }
    }

    #[test]
    fn guards_pause_resume_allow_more_and_open_details_by_status_and_agent() {
        let waiting = sample_view(StatusKind::Waiting);
        let pause = waiting
            .bind(Action::Pause {
                agent: "pr-triage".into(),
            })
            .expect("waiting agent can pause");
        assert_eq!(pause.revision, "panel-rev-1");
        assert!(waiting.admits(&pause));
        assert!(
            waiting
                .bind(Action::Resume {
                    agent: "pr-triage".into(),
                })
                .is_none(),
            "waiting agent cannot resume"
        );
        assert!(
            waiting
                .bind(Action::AllowMore {
                    agent: "pr-triage".into(),
                })
                .is_none(),
            "waiting agent cannot allow_more"
        );
        assert!(
            waiting
                .bind(Action::Pause {
                    agent: "other-agent".into(),
                })
                .is_none(),
            "cross-agent pause must be refused"
        );

        let open_details = waiting
            .bind(Action::OpenDetails {})
            .expect("open_details binds when allowed");
        assert!(waiting.admits(&open_details));

        let paused = sample_view(StatusKind::Paused);
        let resume = paused
            .bind(Action::Resume {
                agent: "pr-triage".into(),
            })
            .expect("paused agent can resume");
        assert!(paused.admits(&resume));
        assert!(
            paused
                .bind(Action::Pause {
                    agent: "pr-triage".into(),
                })
                .is_none(),
            "paused agent cannot pause again"
        );

        let at_cap = sample_view(StatusKind::AtCap);
        let allow_more = at_cap
            .bind(Action::AllowMore {
                agent: "pr-triage".into(),
            })
            .expect("at_cap agent can allow_more");
        assert!(at_cap.admits(&allow_more));
        assert!(
            at_cap
                .bind(Action::Pause {
                    agent: "pr-triage".into(),
                })
                .is_some(),
            "at_cap agent can still pause"
        );
        assert!(
            !waiting.admits(&allow_more),
            "old allow_more binding is rejected after status leaves at_cap"
        );
    }

    #[test]
    fn rejects_stale_revisions_empty_identity_and_unknown_fields() {
        let mut view = sample_view(StatusKind::AtCap);
        let stale = Binding {
            action: Action::AllowMore {
                agent: "pr-triage".into(),
            },
            revision: "stale-rev".into(),
        };
        assert!(!view.admits(&stale));

        let encoded = serde_json::to_value(&view).expect("serialize view");
        let decoded: View =
            serde_json::from_value(encoded).expect("deserialize view");
        assert_eq!(decoded, view);

        let unknown = serde_json::from_str::<Action>(
            r#"{"kind":"pause","agent":"pr-triage","extra":1}"#,
        );
        assert!(unknown.is_err());

        view.can_open_details = false;
        assert!(view.bind(Action::OpenDetails {}).is_none());

        view.run_id.clear();
        assert!(
            view.bind(Action::AllowMore {
                agent: "pr-triage".into(),
            })
            .is_none()
        );
    }
}

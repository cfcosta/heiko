//! Typed bridge state structs for `agents_overview`, `agents_notices`,
//! `agent_panel`, and `agent_wakes`.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentWakeChip {
    pub kind: &'static str,
    pub label: String,
    pub error: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentOverviewRow {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub purpose: String,
    pub status: &'static str,
    pub status_label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_warning: Option<String>,
    pub wakes: Vec<AgentWakeChip>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_line: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_at_ms: Option<i64>,
    pub allowance_percent: String,
    pub allowance_lit: u32,
    pub allowance_total: u32,
    pub allowance_hot: bool,
    pub has_chat: bool,
    pub can_allow_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentsOverviewState {
    pub revision: String,
    pub total: usize,
    pub waits: usize,
    pub can_create: bool,
    pub has_needs_you: bool,
    pub rows: Vec<AgentOverviewRow>,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, serde::Deserialize,
)]
pub struct NoticeTarget {
    pub agent: heiko_identity::AgentId,
    pub notice_id: heiko_identity::NoticeId,
}

impl NoticeTarget {
    pub fn input_key(self) -> String {
        format!("agent-answer-{}-{}", self.agent, self.notice_id)
    }
    pub fn slot(self) -> String {
        format!(
            "native/agent-notice-answer/{}/{}",
            self.agent, self.notice_id
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NoticeBody {
    Note,
    Choices { choices: Vec<String> },
    FreeText { can_submit: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentNoticeRow {
    pub agent_name: String,
    #[serde(flatten)]
    pub target: NoticeTarget,
    pub text: String,
    #[serde(flatten)]
    pub body: NoticeBody,
    pub pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentsNoticesState {
    pub surface: &'static str,
    pub waiting_count: usize,
    pub notices: Vec<AgentNoticeRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentEventEntry {
    pub kind: String,
    pub trigger: String,
    pub id: String,
    pub data_preview: String,
    pub time: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentEventCard {
    pub count: usize,
    pub span: String,
    pub events: Vec<AgentEventEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentVersionRow {
    pub commit_short: String,
    pub summary: String,
    pub state: &'static str,
    pub passed_tests: usize,
    pub total_tests: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentPanelState {
    pub agent_name: String,
    pub revision: String,
    pub run_id: String,
    pub agent: String,
    pub status: &'static str,
    pub status_label: &'static str,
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
    pub versions: Vec<AgentVersionRow>,
    pub latest_events: Vec<AgentEventCard>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broken_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentTriggerRow {
    pub name: String,
    pub kind_label: &'static str,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Cancellation {
    Confirming,
    Pending {
        #[serde(skip)]
        request: crate::operation::OperationId,
    },
    Failed {
        error: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentScheduledRow {
    pub agent: heiko_identity::AgentId,
    pub id: heiko_identity::ScheduleId,
    pub name: String,
    pub repeats: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(flatten)]
    pub cancellation: Option<Cancellation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WakePlacement {
    InspectorPreview,
    FullPage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentWakesState {
    pub agent_name: String,
    pub placement: WakePlacement,
    pub agent: heiko_identity::AgentId,
    pub total_count: usize,
    pub triggers: Vec<AgentTriggerRow>,
    pub scheduled: Vec<AgentScheduledRow>,
    pub can_go_back: bool,
}

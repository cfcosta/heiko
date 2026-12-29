//! Typed bridge state structs for `agents_overview`, `agents_notices`,
//! `agent_panel`, and `agent_wakes`.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentWakeChip {
    pub kind: &'static str,
    pub label: String,
    pub error: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryControl {
    Pause,
    Resume,
}

/// Extra tokens explicitly granted for one usage interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DailyGrant {
    pub since: i64,
    pub tokens: u64,
}

/// The allowance the person saw. Only a matching grant and base can
/// authorize one further increase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allowance {
    pub daily_cap: u64,
    pub grant: DailyGrant,
}

impl Allowance {
    pub fn limit(self) -> u64 {
        self.daily_cap.saturating_add(self.grant.tokens)
    }

    pub fn increased(self) -> Option<DailyGrant> {
        let tokens = self.limit();
        tokens.checked_add(self.daily_cap)?;
        (self.daily_cap > 0).then_some(DailyGrant {
            tokens,
            ..self.grant
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AllowanceMeter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extend: Option<Allowance>,
    pub percent: String,
    pub lit: u32,
    pub total: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentOverviewRow {
    pub id: heiko_identity::AgentId,
    pub name: String,
    pub purpose: String,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_warning: Option<String>,
    pub wakes: Vec<AgentWakeChip>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_line: Option<String>,
    pub allowance: AllowanceMeter,
    pub has_chat: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentsOverviewState {
    pub waits: usize,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryDecision {
    Allow,
    Decline,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NoticeBody {
    Note,
    Repository { repo: String, clone_required: bool },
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
pub struct AgentVersionRow {
    pub summary: String,
    pub state: &'static str,
    pub passed_tests: usize,
    pub total_tests: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentPanelState {
    pub agent_name: String,
    pub agent: heiko_identity::AgentId,
    pub status: &'static str,
    pub status_label: &'static str,
    pub model: String,
    pub effort: String,
    pub queued: usize,
    pub waits: usize,
    pub allowance: AllowanceMeter,
    pub delivery: DeliveryControl,
    pub versions: Vec<AgentVersionRow>,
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
    pub next_check: Option<String>,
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
    pub note: String,
    #[serde(flatten)]
    pub cancellation: Option<Cancellation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPlacement {
    InspectorPreview,
    FullPage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentWakesState {
    pub agent_name: String,
    pub placement: AgentPlacement,
    pub agent: heiko_identity::AgentId,
    pub total_count: usize,
    pub triggers: Vec<AgentTriggerRow>,
    pub scheduled: Vec<AgentScheduledRow>,
    pub can_go_back: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSection {
    Wakes,
    Keys,
}

impl AgentSection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wakes => "wakes",
            Self::Keys => "keys",
        }
    }
}

/// The native editor, never the bridge, receives the actual secret.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum KeyIntent {
    New {},
    Add { name: heiko_identity::SecretName },
    Replace { name: heiko_identity::SecretName },
    Remove { name: heiko_identity::SecretName },
}

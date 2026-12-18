//! Typed bridge state structs for Run, Transcript, Inspector, and Composer
//! screens (`new_run`, `run_chrome`, `run_steer`, `run_fork`,
//! `transcript_page`, `transcript_text`, `transcript_tools`, `inspector`,
//! `composer_submit`, `composer_context`, `composer_media`, `composer_model`,
//! and `composer_slash`).

use serde::Serialize;

use super::review::ReviewChromeBadge;

// ---------------------------------------------------------------------------
// Run chrome / new_run / steer / fork
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaunchStatusView {
    Pending,
    Failed { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NewRunLaunchRow {
    pub request: String,
    pub project: String,
    pub headline: String,
    pub model: String,
    pub status: LaunchStatusView,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NewRunRecentRow {
    pub run: String,
    pub title: String,
    pub status: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NewRunReadyIssueRow {
    pub id: String,
    pub title: String,
    pub priority: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NewRunState {
    pub project: String,
    pub revision: String,
    pub headline: &'static str,
    pub has_composer_slot: bool,
    pub launches: Vec<NewRunLaunchRow>,
    pub ready_issues: Vec<NewRunReadyIssueRow>,
    pub recent_runs: Vec<NewRunRecentRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunAlertView {
    pub title: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunForkFailureSummary {
    pub error: String,
    pub prompt: String,
    pub can_edit: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct RunChromeState {
    pub revision: String,
    pub available: bool,
    pub project: String,
    pub branch: String,
    pub title: String,
    pub can_cancel: bool,
    pub cancelling: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork_origin: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewChromeBadge>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alert: Option<RunAlertView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork_failure: Option<RunForkFailureSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunEndedView {
    pub headline: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_run: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SteerDeliveryView {
    Sending,
    Queued,
    Cancelled,
    Failed { error: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PendingSteerRow {
    pub id: u64,
    pub request: String,
    pub text: String,
    pub image_labels: Vec<String>,
    pub status: SteerDeliveryView,
    pub recoverable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunSteerState {
    pub run: String,
    pub project: String,
    pub revision: String,
    pub offline: bool,
    pub can_cancel: bool,
    pub cancelling: bool,
    pub pending: Vec<PendingSteerRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<RunEndedView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunForkFailureDetail {
    pub request: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<u32>,
    pub error: String,
    pub prompt: String,
    pub can_edit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunForkCheckpoint {
    pub id: String,
    pub revision: String,
    pub turn: u32,
    pub can_fork: bool,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunForkState {
    pub run: String,
    pub revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_request: Option<String>,
    pub checkpoints: Vec<RunForkCheckpoint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<RunForkFailureDetail>,
}

// ---------------------------------------------------------------------------
// Transcript & Inspector
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptPageItem {
    User {
        text: String,
    },
    Assistant {
        text: String,
    },
    Tool {
        verb: String,
        subject: String,
        receipt: String,
        status: &'static str,
    },
    Notice {
        label: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        error: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        retry: Option<bool>,
    },
    TurnEnd {
        turn: u32,
        can_fork: bool,
        fork_label: String,
    },
    Pictures {
        count: usize,
    },
    Anchor {
        plugin: String,
        key: String,
    },
    Other {
        label: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TranscriptPageRow {
    pub id: String,
    pub revision: String,
    pub selected: bool,
    pub item: TranscriptPageItem,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TranscriptPageState {
    pub run: String,
    pub revision: String,
    pub count: usize,
    pub start: usize,
    pub follow_tail: bool,
    pub complete: bool,
    pub missing_count: usize,
    pub rows: Vec<TranscriptPageRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TranscriptTextLink {
    pub id: String,
    pub url: String,
    pub permitted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptTextKind {
    User {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        mount_slot: Option<String>,
    },
    Assistant {
        preview: String,
        rich_slot: String,
        links: Vec<TranscriptTextLink>,
    },
    Notice {
        label: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        error: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        retry: Option<bool>,
    },
    Anchor {
        plugin: String,
        key: String,
        source_label: String,
        mount_slot: String,
        anchor_revision: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TranscriptTextRow {
    pub id: String,
    pub revision: String,
    pub kind: TranscriptTextKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TranscriptTextState {
    pub run: String,
    pub revision: String,
    pub rows: Vec<TranscriptTextRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_slot: Option<String>,
    pub has_context: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TranscriptToolRow {
    pub id: String,
    pub call_id: String,
    pub tool: String,
    pub subject: String,
    pub receipt: String,
    pub mark: String,
    pub loading: bool,
    pub expanded: bool,
    pub has_body: bool,
    pub always_open: bool,
    pub mark_slot: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt_slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_slot: Option<String>,
    pub badge_slots: Vec<String>,
    pub card_body_slots: Vec<String>,
    pub stat_slots: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TranscriptToolsState {
    pub run: String,
    pub revision: String,
    pub rows: Vec<TranscriptToolRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InspectorTabView {
    pub id: String,
    pub title: String,
    pub owner: String,
    pub point: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InspectorLimitView {
    pub label: String,
    pub value: String,
    pub meter: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InspectorDetailsView {
    pub status: &'static str,
    pub turns: usize,
    pub model: String,
    pub mode: &'static str,
    pub agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub repositories: Vec<String>,
    pub tokens: String,
    pub limits: Vec<InspectorLimitView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InspectorEventRow {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InspectorState {
    pub revision: String,
    pub run: String,
    pub placement: &'static str,
    pub open: bool,
    pub selected: String,
    pub tabs: Vec<InspectorTabView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<InspectorDetailsView>,
    pub events_open: bool,
    pub event_count: usize,
    pub events: Vec<InspectorEventRow>,
    pub has_panel_body: bool,
}

// ---------------------------------------------------------------------------
// Composer
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComposerSaveState {
    Hidden,
    Saving { request: String },
    Failed { error: String, can_restore: bool },
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerSubmitState {
    pub mode: &'static str,
    pub project: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_run: Option<String>,
    pub draft_key: String,
    pub draft_version: String,
    pub revision: String,
    pub can_send: bool,
    pub send_label: &'static str,
    pub offline_blocked: bool,
    pub ime_or_menu_owns_enter: bool,
    pub attachment_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_issue: Option<String>,
    pub model_id: String,
    pub save_state: ComposerSaveState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerIssueOption {
    pub id: String,
    pub title: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerSlotMount {
    pub mount: String,
    pub owner: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerHintView {
    pub placeholder: String,
    pub has_prompt: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerAnswerView {
    pub placeholder: String,
    pub owner: &'static str,
    pub action: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerContextState {
    pub revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub show_issue_picker: bool,
    pub issue_picker_open: bool,
    pub selected_issue_label: String,
    pub issues: Vec<ComposerIssueOption>,
    pub bands: Vec<ComposerSlotMount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement: Option<ComposerSlotMount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<ComposerHintView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<ComposerAnswerView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerMediaAttachment {
    pub id: String,
    pub label: String,
    pub size_label: String,
    pub mime_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dimensions: Option<(u32, u32)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_mount: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerMediaState {
    pub revision: String,
    pub draft_key: String,
    pub supported: bool,
    pub attachments: Vec<ComposerMediaAttachment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerModelOption {
    pub id: String,
    pub provider: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerEffortOption {
    pub id: &'static str,
    pub label: &'static str,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerSpeedOption {
    pub id: String,
    pub label: &'static str,
    pub detail: &'static str,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerModelState {
    pub revision: String,
    pub model_label: String,
    pub effort_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_label: Option<String>,
    pub show_speed: bool,
    pub open: &'static str,
    pub models: Vec<ComposerModelOption>,
    pub efforts: Vec<ComposerEffortOption>,
    pub speeds: Vec<ComposerSpeedOption>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerSlashOwner {
    pub package: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerSlashItem {
    pub name: String,
    pub hint: String,
    pub summary: String,
    pub owner: ComposerSlashOwner,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub popover_mount: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ComposerSlashState {
    pub revision: String,
    pub open: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_index: Option<usize>,
    pub items: Vec<ComposerSlashItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_popover_mount: Option<String>,
}

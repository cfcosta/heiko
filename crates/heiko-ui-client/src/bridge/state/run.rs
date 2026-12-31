//! Run, transcript and inspector state.

use serde::Serialize;

use super::review::ReviewChromeBadge;

// ---------------------------------------------------------------------------
// Run chrome / new_run / steer
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaunchStatusView {
    Pending,
    Failed { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NewRunLaunchRow {
    pub request: heiko_identity::RequestId,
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
    pub headline: &'static str,
    pub launches: Vec<NewRunLaunchRow>,
    pub ready_issues: Vec<NewRunReadyIssueRow>,
    pub recent_runs: Vec<NewRunRecentRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunAlertView<'a> {
    pub title: &'a str,
    pub message: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunControls {
    Idle,
    Live,
    Cancelling,
    Offline,
    Ended { reason: &'static str },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunChromeReady<'a> {
    pub run: String,
    pub owner: String,
    pub title: String,
    pub control: RunControls,
    pub pending: Vec<PendingSteerRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewChromeBadge>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alert: Option<RunAlertView<'a>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunChromeState<'a> {
    Unavailable,
    Ready(Box<RunChromeReady<'a>>),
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
    pub request: heiko_identity::RequestId,

    pub text: String,
    pub image_labels: Vec<String>,
    pub status: SteerDeliveryView,
}

// ---------------------------------------------------------------------------
// Transcript & Inspector
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptPageItem {
    Events {
        span: String,
        events: Vec<String>,
        omitted: usize,
    },
    User {
        text: String,
        /// The names of the records that the message is about.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        about: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        slot: Option<String>,
    },
    Assistant {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        slot: Option<String>,
    },
    Tool(Box<TranscriptToolRow>),
    DuplicateTool {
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
        retry: bool,
    },
    TurnEnd {
        turn: u32,
    },
    Pictures {
        count: usize,
    },
    Anchor {
        source_label: String,
        key: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        slot: Option<String>,
    },
    Other {
        label: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TranscriptPageRow {
    pub id: String,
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
    pub rows: Vec<TranscriptPageRow>,
    pub inline: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_slot: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TranscriptToolRow {
    pub call_id: String,
    pub tool: String,
    pub subject: String,
    pub receipt: String,
    pub mark: String,
    pub expanded: bool,
    pub has_body: bool,
    pub always_open: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mark_slot: Option<String>,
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
    pub fallback: Option<FallbackSummary>,
    /// What the step changed in an app.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<ChangedLink>,
    /// How many times a record has led here, when one led here last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shown: Option<u32>,
}

/// A record, or a page, that a step leads to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChangedLink {
    pub title: String,
    pub run: String,
    pub call: String,
    /// The place in the change, or none for the page alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FallbackSummary {
    pub args: Option<String>,
    pub output: Option<String>,
    pub output_is_error: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InspectorTabView {
    pub id: String,
    pub title: String,
    pub owner: &'static str,
    pub point: &'static str,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkout: Option<String>,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_chrome_ready_serializes_with_flat_kind_tag() {
        let state = RunChromeState::Ready(Box::new(RunChromeReady {
            run: "r1".into(),
            owner: "heiko".into(),
            title: "Fix lints".into(),
            control: RunControls::Idle,
            pending: Vec::new(),
            review: None,
            alert: None,
        }));
        let value = serde_json::to_value(&state).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "kind": "ready",
                "run": "r1",
                "owner": "heiko",
                "title": "Fix lints",
                "control": { "kind": "idle" },
                "pending": [],
            })
        );
    }
}

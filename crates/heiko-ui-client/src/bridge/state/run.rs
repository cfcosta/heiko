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
pub struct RunChromeReady {
    pub run: String,
    pub owner: String,
    pub branch: Option<String>,
    pub title: String,
    pub control: RunControls,
    pub pending: Vec<PendingSteerRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewChromeBadge>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alert: Option<RunAlertView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunChromeState {
    Unavailable,
    Ready(Box<RunChromeReady>),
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
pub struct EventLine {
    pub heading: String,
    pub id: String,
    pub preview: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptPageItem {
    Events {
        span: String,
        events: Vec<EventLine>,
        omitted: usize,
    },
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
    pub has_panel_body: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_chrome_ready_serializes_with_flat_kind_tag() {
        let state = RunChromeState::Ready(Box::new(RunChromeReady {
            run: "r1".into(),
            owner: "heiko".into(),
            branch: Some("main".into()),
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
                "branch": "main",
                "title": "Fix lints",
                "control": { "kind": "idle" },
                "pending": [],
            })
        );
    }
}

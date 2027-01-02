//! Typed bridge state structs for `issues_board`, `issue_detail`, and
//! `issue_triage`.

use serde::Serialize;

use crate::bridge::command::IssueTarget;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueColumnView {
    pub id: String,
    pub title: String,
    pub count: usize,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueFilterView {
    pub id: String,
    pub label: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IssueActivity {
    Start,
    Run { title: String, status: &'static str },
    Blocked { dependency: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueCardView {
    pub target: IssueTarget,
    pub title: String,
    pub column: String,
    pub column_title: String,
    pub priority: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<IssueActivity>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IssuesBoardState {
    Unavailable,
    Ready {
        revision: String,
        mode: crate::route::IssuesView,
        proposals: Vec<IssueTriageProposal>,
        can_create_issue: bool,
        total_count: usize,
        filtered_count: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        selected_column: Option<String>,
        columns: Vec<IssueColumnView>,
        filters: Vec<IssueFilterView>,
        issues: Vec<IssueCardView>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueRunLink {
    pub id: String,
    pub title: String,
    pub kind: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueDepLink {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssuePrLink {
    pub repo: String,
    pub number: u64,
    pub state: String,
}

/// The result of work another agent asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "summary", rename_all = "snake_case")]
pub enum IssueAnswer {
    Reply(String),
    Proposal(String),
}

/// The agent that asked for an issue, and what it got back so far.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueAsk {
    pub by: String,
    pub answer: Option<IssueAnswer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueDetailState {
    pub target: IssueTarget,
    pub found: bool,
    pub title: String,
    pub description: String,
    pub column: String,
    pub priority: String,
    pub tags: Vec<String>,
    pub asked: Option<IssueAsk>,
    pub runs: Vec<IssueRunLink>,
    pub waits_on: Vec<IssueDepLink>,
    pub blocks: Vec<IssueDepLink>,
    pub prs: Vec<IssuePrLink>,
    /// Whether the agent can be asked to work on it.
    pub can_ask: bool,
    pub can_edit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueTriageMove {
    pub to: String,
    pub label: String,
    pub needs_reason: bool,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueTriageProposal {
    pub id: String,
    pub title: String,
    pub line: String,
    pub confirm_label: String,
    pub refuse_label: String,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct IssueTriageState {
    pub target: IssueTarget,
    pub priority: String,
    pub can_edit_priority: bool,
    pub priorities: Vec<String>,
    pub moves: Vec<IssueTriageMove>,
    pub proposals: Vec<IssueTriageProposal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason_input: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feedback: Option<IssueFeedback>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueFeedback {
    pub tone: &'static str,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueEditorState {
    pub id: crate::operation::OperationId,
    pub heading: &'static str,
    pub status: Submit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Submit {
    MissingTitle,
    Ready,
    Saving,
    Failed { message: String },
}

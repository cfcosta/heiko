//! Typed bridge state structs for `issues_board`, `issue_detail`, and
//! `issue_triage`.

use serde::Serialize;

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
pub struct IssueSavedView {
    pub id: String,
    pub label: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueCardView {
    pub id: String,
    pub revision: String,
    pub title: String,
    pub column: String,
    pub column_title: String,
    pub priority: String,
    pub runs: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<String>,
    pub can_start_run: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct IssuesBoardState {
    pub revision: String,
    pub controls_revision: String,
    pub project: String,
    pub mode: &'static str,
    pub has_book: bool,
    pub has_moves: bool,
    pub can_create_issue: bool,
    pub total_count: usize,
    pub filtered_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_column: Option<String>,
    pub columns: Vec<IssueColumnView>,
    pub filters: Vec<IssueFilterView>,
    pub views: Vec<IssueSavedView>,
    pub issues: Vec<IssueCardView>,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueDetailState {
    pub revision: String,
    pub project: String,
    pub issue: String,
    pub found: bool,
    pub title: String,
    pub description: String,
    pub editing: bool,
    pub edit_title: String,
    pub edit_description: String,
    pub column: String,
    pub priority: String,
    pub show_priority_pill: bool,
    pub tags: Vec<String>,
    pub runs: Vec<IssueRunLink>,
    pub waits_on: Vec<IssueDepLink>,
    pub blocks: Vec<IssueDepLink>,
    pub prs: Vec<IssuePrLink>,
    pub launch_state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_error: Option<String>,
    pub can_launch: bool,
    pub can_edit: bool,
    pub has_triage: bool,
    pub has_moves: bool,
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

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct IssueTriageState {
    pub project: String,
    pub issue: String,
    pub revision: String,
    pub current_column: String,
    pub priority: String,
    pub can_edit_priority: bool,
    pub priorities: &'static [&'static str],
    pub moves: Vec<IssueTriageMove>,
    pub proposals: Vec<IssueTriageProposal>,
    pub has_reason_slot: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feedback: Option<serde_json::Value>,
}

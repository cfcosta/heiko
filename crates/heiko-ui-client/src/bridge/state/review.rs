//! Typed bridge state structs for `review_status`, `review_draft`,
//! `review_open`, `review_merge`, and `compare_forks`.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ValidationFreshness {
    Current,
    Stale {
        now_revision: String,
        now_short: String,
    },
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewChromeBadge {
    pub stage: &'static str,
    pub unpushed: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewValidationRow {
    pub repo: String,
    pub kind: &'static str,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_revision: Option<String>,
    pub on_short: String,
    pub freshness: ValidationFreshness,
    pub vouches: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewLink {
    pub label: &'static str,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewCommitRow {
    pub title: String,
    pub added: u32,
    pub removed: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewRepoRow {
    pub repo: String,
    pub name: String,
    pub head_branch: String,
    pub base_branch: String,
    pub state_label: String,
    pub selected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pushed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<ReviewLink>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewStatusState {
    pub run: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub stage: &'static str,
    pub stage_key: &'static str,
    pub step: usize,
    pub steps: [&'static str; 4],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_label: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub blockers: Vec<String>,
    pub behind: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_repo: Option<String>,
    pub repos: Vec<ReviewRepoRow>,
    pub validations: Vec<ReviewValidationRow>,
    pub commits: Vec<ReviewCommitRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_slot: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewWriteState {
    Writing,
    Failed { message: String },
    Ready,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewDraftRepoRow {
    pub repo: String,
    pub name: String,
    pub head_branch: String,
    pub base_branch: String,
    pub editable: bool,
    pub title_slot: String,
    pub body_slot: String,
    pub title: String,
    pub body: String,
    pub state_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewDraftState {
    pub run: String,
    pub write_state: ReviewWriteState,
    pub can_write: bool,
    pub write_label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub repos: Vec<ReviewDraftRepoRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewOpenState {
    pub run: String,
    pub proposal_version: String,
    pub state: &'static str,
    pub can_open: bool,
    pub can_retry: bool,
    pub label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewMergeState {
    pub run: String,
    pub revisions_digest: String,
    pub state: &'static str,
    pub can_merge: bool,
    pub can_retry: bool,
    pub label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CompareBranchCard {
    pub role: &'static str,
    pub run_id: String,
    pub title: String,
    pub status: String,
    pub model: String,
    pub turn_summary: String,
    pub diff_summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CompareConfirmPair {
    pub main_id: String,
    pub fork_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CompareBetweenFile {
    pub path: String,
    pub kind: &'static str,
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompareDiffState {
    Ready { between: Vec<CompareBetweenFile> },
    Loading,
    Unavailable { reason: String },
    Idle,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CompareForksState {
    pub main_id: String,
    pub fork_id: String,
    pub main_card: CompareBranchCard,
    pub fork_card: CompareBranchCard,
    pub diff_state: CompareDiffState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_confirm: Option<CompareConfirmPair>,
    pub can_back: bool,
}

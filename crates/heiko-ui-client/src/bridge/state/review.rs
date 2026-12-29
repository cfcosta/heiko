//! One review projection for the current session, shared by phone and desktop.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ValidationFreshness {
    Current,
    Stale { now_short: String },
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewChromeBadge {
    pub stage: &'static str,
    pub unpushed: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewValidationRow {
    pub kind: &'static str,
    pub outcome: String,
    pub on_short: String,
    pub freshness: ValidationFreshness,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewCommitRow {
    pub title: String,
    pub added: u32,
    pub removed: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChangeCard {
    pub name: String,
    pub branch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    pub title: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_pushing: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewAction {
    pub key: &'static str,
    pub label: &'static str,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewStatusState {
    pub run: String,
    pub title: String,
    pub stage: &'static str,
    pub stage_key: &'static str,
    pub step: usize,
    pub steps: &'static [&'static str],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_label: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub blockers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<ChangeCard>,
    pub editable: bool,
    pub has_link: bool,
    pub validations: Vec<ReviewValidationRow>,
    pub commits: Vec<ReviewCommitRow>,
    pub actions: Vec<ReviewAction>,
}

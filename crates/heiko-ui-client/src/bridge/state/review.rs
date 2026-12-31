//! One review projection for the current session, shared by phone and desktop.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewChromeBadge {
    pub stage: &'static str,
    pub unpushed: u32,
}

/// What the forge's own checks say, and on which commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ForgeChecks {
    pub outcome: &'static str,
    pub on_short: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChangeCard {
    pub name: String,
    pub branch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    pub title: String,
    pub body: String,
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
    pub stage: &'static str,
    pub stage_key: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_label: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub blockers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<ChangeCard>,
    pub editable: bool,
    pub has_link: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forge_checks: Option<ForgeChecks>,
    pub actions: Vec<ReviewAction>,
}

//! Typed bridge state structs for Models & plugin model selectors.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PickerOption {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppModelSelector {
    pub current_label: String,
    pub open: bool,
    pub options: Vec<PickerOption>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginModelSelector {
    pub plugin: String,
    pub title: String,
    pub current_label: String,
    pub open: bool,
    pub options: Vec<PickerOption>,
}

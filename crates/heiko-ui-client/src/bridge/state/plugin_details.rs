//! Typed bridge state structs for `window.state.plugin_details`.

use serde::Serialize;

use super::models::PluginModelSelector;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginPackageSummary {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub standing: &'static str,
    pub standing_label: &'static str,
    pub keeps_earlier: bool,
    pub overrides_built_in: bool,
    pub built_in: bool,
    pub passed_tests: usize,
    pub failed_tests: usize,
    pub total_tests: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginTestView {
    pub id: String,
    pub file: String,
    pub name: String,
    pub passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub expanded: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct PluginDetailView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<PluginPackageSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broken_error: Option<String>,
    pub steps_in: Vec<String>,
    pub reaches: Vec<String>,
    pub tests: Vec<PluginTestView>,
    pub has_settings_slot: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_selector: Option<PluginModelSelector>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_entry: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginDetailsState {
    pub revision: String,
    pub repo_label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overview_error: Option<String>,
    pub total: usize,
    pub active_count: usize,
    pub failing_count: usize,
    pub disabled_count: usize,
    pub packages: Vec<PluginPackageSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<PluginDetailView>,
}

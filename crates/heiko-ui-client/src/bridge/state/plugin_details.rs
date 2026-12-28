//! Typed bridge state structs for `window.state.plugin_details`.

use serde::Serialize;

use super::models::PluginModelSelector;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginPackageSummary {
    pub id: String,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginChatRow {
    pub run_id: String,
    pub title: String,
    pub live: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginScope {
    pub id: String,
    pub label: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginDetailView {
    pub package: PluginPackageSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broken_error: Option<String>,
    pub steps_in: Vec<String>,
    pub reaches: Vec<String>,
    pub tests: Vec<PluginTestView>,
    pub scopes: Vec<PluginScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_selector: Option<PluginModelSelector>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginDetailsState {
    Overview {
        #[serde(skip_serializing_if = "Option::is_none")]
        overview_error: Option<String>,
        active_count: usize,
        failing_count: usize,
        disabled_count: usize,
        packages: Vec<PluginPackageSummary>,
        chats: Vec<PluginChatRow>,
        #[serde(skip_serializing_if = "Option::is_none")]
        write_disabled: Option<&'static str>,
    },
    Detail(Box<PluginDetailView>),
    Missing {
        name: String,
    },
}

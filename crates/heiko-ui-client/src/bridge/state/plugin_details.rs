//! Typed bridge state structs for `window.state.plugin_details`.

use serde::{Deserialize, Serialize};

use super::models::PluginModelSelector;

/// A shipped package can be forked. Only its local override can be reverted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageSource {
    User,
    BuiltIn,
    Override,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    Active,
    Failing,
    Broken,
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginPackageSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub standing: Standing,
    pub keeps_earlier: bool,
    pub source: PackageSource,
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

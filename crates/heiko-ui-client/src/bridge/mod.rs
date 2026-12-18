//! Renderer-agnostic typed Rust ↔ Luau UI bridge contract.
//!
//! All state snapshots sent to Luau (`window.state`) and dispatch commands
//! returned from Luau controls (`{ kind = "..." }`) are defined here with
//! zero dependency on any renderer (`rune`) or scripting engine (`mlua`).

pub mod command;
pub mod state;

use std::collections::BTreeMap;

pub use command::{
    AgentsCommand,
    FileRef,
    IssuesCommand,
    ManualChoicePayload,
    ModelsCommand,
    NavCommand,
    PluginDetailsCommand,
    ReviewCommand,
    RunCommand,
    SetupCommand,
    ShellCommand,
    UiCommand,
    WorkspaceCommand,
    WorkspaceEnvelope,
};
use serde::{Deserialize, Serialize};

/// Project summary exposed to Luau navigation and project-picker screens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
}

/// Logical viewport dimensions and responsive compact flag.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ViewportState {
    pub width: f32,
    pub height: f32,
    pub compact: bool,
}

/// Host capabilities advertised to Luau UI modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilitiesState {
    pub direct_dispatch: bool,
    pub desktop_workspace_terminal: bool,
}

/// Typed root state snapshot exposed to Luau as `window.state`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UiStateSnapshot {
    pub route: crate::route::Route,
    pub project: Option<String>,
    pub projects: Vec<ProjectSummary>,
    pub viewport: ViewportState,
    pub capabilities: CapabilitiesState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled_plugins: Option<Vec<String>>,
    pub settings_store: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_picker: Option<crate::project_picker::View>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<crate::search::View>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_summary: Option<crate::mcp_summary::View>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_form: Option<crate::agent_form::View>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issues_graph: Option<serde_json::Value>,
    #[serde(flatten)]
    pub domains: BTreeMap<String, serde_json::Value>,
}

impl UiStateSnapshot {
    pub fn contains_domain(&self, key: &str) -> bool {
        self.domains.contains_key(key)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.domains.contains_key(key)
    }

    pub fn domain(&self, key: &str) -> Option<&serde_json::Value> {
        self.domains.get(key)
    }

    pub fn get(&self, key: &str) -> Option<&serde_json::Value> {
        self.domains.get(key)
    }

    pub fn domain_mut(&mut self, key: &str) -> Option<&mut serde_json::Value> {
        self.domains.get_mut(key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut serde_json::Value> {
        self.domains.get_mut(key)
    }

    pub fn insert_domain(
        &mut self,
        key: impl Into<String>,
        value: serde_json::Value,
    ) {
        self.domains.insert(key.into(), value);
    }
}

/// Returns the overlay id if `value` is a `{ kind = "open_overlay", id = ... }` dispatch payload.
pub fn open_overlay_id(value: &serde_json::Value) -> Option<&str> {
    (value.get("kind").and_then(serde_json::Value::as_str)
        == Some("open_overlay"))
    .then(|| value.get("id").and_then(serde_json::Value::as_str))
    .flatten()
}

/// Returns the overlay id if `value` is a `{ kind = "dismiss_overlay", id = ... }` dispatch payload.
pub fn dismiss_overlay_id(value: &serde_json::Value) -> Option<&str> {
    (value.get("kind").and_then(serde_json::Value::as_str)
        == Some("dismiss_overlay"))
    .then(|| value.get("id").and_then(serde_json::Value::as_str))
    .flatten()
}

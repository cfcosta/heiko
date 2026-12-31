//! Renderer-agnostic typed Rust ↔ Luau UI bridge contract.
//!
//! Shell state snapshots sent to Luau (`window.state`) and dispatch commands
//! returned from Luau controls are defined here with
//! zero dependency on any renderer (`rune`) or scripting engine (`mlua`).

pub mod command;
pub mod shell;
pub mod state;

use std::collections::BTreeMap;

pub use command::{
    IssuesCommand,
    KeyIntent,
    ModelsCommand,
    NavCommand,
    PhoneAction,
    PluginDetailsCommand,
    ReviewCommand,
    RunCommand,
    SetupCommand,
    ShellCommand,
    UiCommand,
};
use serde::{Deserialize, Serialize};
pub use shell::search;

/// Workspace summary exposed to Luau navigation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerSummary {
    pub id: heiko_identity::OwnerId,
    pub name: String,
}

/// Logical viewport dimensions and responsive compact flag.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ViewportState {
    pub width: f32,
    pub height: f32,
    pub compact: bool,
}

/// The shell sends one immutable snapshot and its layout to the client.
#[derive(Serialize)]
pub struct Window<'a> {
    pub viewport: ViewportState,
    pub state: std::borrow::Cow<'a, UiStateSnapshot>,
}

/// Typed root state snapshot exposed to Luau as `window.state`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UiStateSnapshot {
    pub route: crate::route::Route,
    pub owner: OwnerSummary,
    pub owners: Vec<OwnerSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled_plugins: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<search::View>,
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

    /// Whether the page has the window to itself. Pairing and the first
    /// setup do: there is nothing yet for a sidebar to lead to.
    pub fn is_alone(&self) -> bool {
        self.contains_key("pair_flow")
            || self
                .domain("setup")
                .is_some_and(|setup| setup["in_app"] != true)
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

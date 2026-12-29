//! Shared UI/Host state, settings, actions, and small helpers for CLI-backed
//! agent providers.

use heiko_ai::responses::request::ReasoningEffort;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Maps a [`ReasoningEffort`] to the CLI `--effort` flag value shared by
/// `claude` and `agy`.
pub fn effort_flag(effort: ReasoningEffort) -> Option<&'static str> {
    match effort {
        ReasoningEffort::None | ReasoningEffort::Minimal => None,
        ReasoningEffort::Low => Some("low"),
        ReasoningEffort::Medium => Some("medium"),
        ReasoningEffort::High => Some("high"),
        ReasoningEffort::Xhigh => Some("xhigh"),
        ReasoningEffort::Max => Some("max"),
    }
}

/// Returns the most recently persisted non-empty string value for `key` from
/// a run's `Entry::Plugin` records (e.g. `session_id` or `conversation_id`).
pub fn saved_record_str(records: &[Value], key: &str) -> Option<String> {
    records
        .iter()
        .rev()
        .find_map(|rec| rec.get(key).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// What a provider the person turned off says of itself: its panel's
/// badge, and why its models cannot be picked.
pub const DISABLED: &str = "Disabled";

/// What a CLI provider host half reports to its UI half.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CliData {
    /// Whether the CLI binary runs, even while the provider is disabled.
    pub available: bool,
    /// Resolved path to the CLI binary, if found.
    pub binary_path: Option<String>,
    /// Reported CLI version string, if probed.
    pub version: Option<String>,
    /// Number of models currently offered by this provider.
    pub model_count: usize,
    /// Last detection or execution error, if any.
    pub error: Option<String>,
    /// Whether the user has enabled this CLI provider (defaults to `true`).
    pub enabled: bool,
}

impl CliData {
    /// Only a working, enabled CLI with models can finish setup.
    pub fn ready(&self) -> bool {
        self.enabled && self.available && self.model_count > 0
    }
}

/// Persisted per-provider settings for a CLI provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CliSettings {
    /// Whether this CLI provider is enabled.
    pub enabled: bool,
    /// Optional custom path to the CLI executable (overrides `PATH` lookup).
    pub binary: Option<String>,
}

impl Default for CliSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            binary: None,
        }
    }
}

/// Actions sent from the CLI provider's Models/Setup UI to its host half.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum CliAct {
    /// Re-probe the CLI binary and refresh its model catalog.
    Refresh,
    /// Toggle whether this CLI provider is enabled.
    SetEnabled { enabled: bool },
    /// Run the CLI at this path; none looks its name up again.
    SetBinary { binary: Option<String> },
}

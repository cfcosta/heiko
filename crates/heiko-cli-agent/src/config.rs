//! Shared UI/Host state, settings, and actions for CLI-backed agent providers.

use serde::{Deserialize, Serialize};

/// What a CLI provider host half reports to its UI half.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CliData {
    /// Whether the CLI binary is available and the provider is enabled.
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
}

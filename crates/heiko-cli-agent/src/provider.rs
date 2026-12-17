//! Shared thread-safe state holder for CLI-backed `heiko.provider` plugins.

use std::{path::PathBuf, sync::RwLock};

use heiko_ui_plugin::provider::ModelOption;

use crate::{config::CliData, process::BinaryProbe};

#[derive(Debug, Clone)]
struct CliProviderState {
    probe: BinaryProbe,
    discovered_models: Vec<ModelOption>,
    enabled: bool,
    custom_binary: Option<String>,
}

/// Shared state backing a CLI provider's `HostHalf` and `Provider` impl.
pub struct CliProviderCore {
    state: RwLock<CliProviderState>,
}

impl CliProviderCore {
    pub fn new(probe: BinaryProbe) -> Self {
        Self {
            state: RwLock::new(CliProviderState {
                probe,
                discovered_models: Vec::new(),
                enabled: true,
                custom_binary: None,
            }),
        }
    }

    /// Returns the resolved executable path when enabled and healthy.
    pub fn active_binary(&self) -> Option<PathBuf> {
        let guard = self.state.read().expect("not poisoned");
        if !guard.enabled || guard.probe.error.is_some() {
            return None;
        }
        guard.probe.path.clone()
    }

    pub fn custom_binary(&self) -> Option<String> {
        self.state
            .read()
            .expect("not poisoned")
            .custom_binary
            .clone()
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.state.write().expect("not poisoned").enabled = enabled;
    }

    pub fn update_probe(
        &self,
        probe: BinaryProbe,
        custom_binary: Option<String>,
        discovered: Vec<ModelOption>,
    ) {
        let mut guard = self.state.write().expect("not poisoned");
        guard.probe = probe;
        guard.custom_binary = custom_binary;
        if !discovered.is_empty() {
            guard.discovered_models = discovered;
        }
    }

    /// Replaces the live-discovered model list if non-empty, returning
    /// whether the list changed.
    pub fn update_discovered_models(&self, parsed: Vec<ModelOption>) -> bool {
        if parsed.is_empty() {
            return false;
        }
        let mut guard = self.state.write().expect("not poisoned");
        let changed = guard.discovered_models != parsed;
        guard.discovered_models = parsed;
        changed
    }

    /// Returns the active model list (live-discovered if present, else
    /// `fallback`), or empty when disabled/unavailable.
    pub fn models(
        &self,
        fallback: fn() -> Vec<ModelOption>,
    ) -> Vec<ModelOption> {
        let guard = self.state.read().expect("not poisoned");
        if !guard.enabled
            || guard.probe.path.is_none()
            || guard.probe.error.is_some()
        {
            return Vec::new();
        }
        if !guard.discovered_models.is_empty() {
            guard.discovered_models.clone()
        } else {
            fallback()
        }
    }

    /// Snapshot of UI data for the Models and Setup screens.
    pub fn data(&self, fallback_count: usize) -> CliData {
        let guard = self.state.read().expect("not poisoned");
        let available =
            guard.probe.path.is_some() && guard.probe.error.is_none();
        let model_count = if !available || !guard.enabled {
            0
        } else if !guard.discovered_models.is_empty() {
            guard.discovered_models.len()
        } else {
            fallback_count
        };
        CliData {
            available,
            binary_path: guard
                .probe
                .path
                .as_ref()
                .map(|p| p.display().to_string()),
            version: guard.probe.version.clone(),
            model_count,
            error: guard.probe.error.clone(),
            enabled: guard.enabled,
        }
    }
}

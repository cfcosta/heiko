//! Populates `window.state` for Luau screens using the direct state bridge.
//!
//! Parallel migration waves add domain-specific sub-modules under
//! `ui_state/<domain>.rs` and populate their top-level keys from [`capture`].

use std::collections::BTreeSet;

use heiko_ui_state::client_navigation::NavigationSnapshot;
use serde_json::{Map, Value, json};

use crate::RuneShellState;

pub(super) mod agents;
pub(crate) mod cards;
mod issues;
pub(crate) mod models;
pub(super) mod nav;
pub(crate) mod review;
pub(crate) mod run;
pub(crate) mod setup;
pub(crate) mod setup_helpers;
mod workspace;

/// Captures the shared direct-bridge state map exposed to Luau as `window.state`.
pub(super) fn capture(
    state: &RuneShellState,
    navigation: &NavigationSnapshot,
    viewport: (f32, f32),
) -> Map<String, Value> {
    let (width, height) = viewport;
    let compact = super::phone_layout(state);
    let mut map = Map::new();
    map.insert(
        "route".into(),
        serde_json::to_value(&navigation.route).expect("ui_state route"),
    );
    map.insert(
        "project".into(),
        serde_json::to_value(&navigation.project).expect("ui_state project"),
    );
    map.insert(
        "viewport".into(),
        json!({
            "width": width,
            "height": height,
            "compact": compact,
        }),
    );
    map.insert(
        "capabilities".into(),
        json!({
            "direct_dispatch": true,
            "desktop_workspace_terminal": state.supports_client_workspace_terminal(),
        }),
    );
    if !state.plugins.is_empty() {
        let mut enabled_plugins: Vec<String> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut disabled: BTreeSet<&str> = BTreeSet::new();
        for plugin in &state.plugins {
            if plugin.enabled {
                if seen.insert(plugin.name.clone()) {
                    enabled_plugins.push(plugin.name.clone());
                }
            } else {
                disabled.insert(plugin.name.as_str());
            }
        }
        state.with_workspace(|ws| {
            for name in ws.synced.catalog.plugin_data.keys() {
                if !disabled.contains(name.as_str())
                    && seen.insert(name.clone())
                {
                    enabled_plugins.push(name.clone());
                }
            }
            for project in &ws.synced.catalog.projects {
                for name in project.plugins.keys() {
                    if !disabled.contains(name.as_str())
                        && seen.insert(name.clone())
                    {
                        enabled_plugins.push(name.clone());
                    }
                }
            }
            if !ws.synced.ui_state.of("heiko-tools").is_empty()
                && !disabled.contains("heiko-tools")
                && seen.insert("heiko-tools".to_owned())
            {
                enabled_plugins.push("heiko-tools".to_owned());
            }
        });
        map.insert("enabled_plugins".into(), json!(enabled_plugins));
    }
    workspace::insert(&mut map, state, compact);
    review::insert(&mut map, state);
    models::populate(&mut map, state, navigation);
    issues::insert(state, &mut map);
    setup::populate(state, navigation, &mut map);
    nav::populate(&mut map, state, navigation);
    cards::populate(state, &mut map);
    run::insert(&mut map, state, viewport);
    agents::insert(state, &mut map);
    map
}

#[cfg(test)]
mod tests {
    use heiko_ui_client::{Revision, route::Route};
    use heiko_ui_state::client_navigation::NavigationSnapshot;
    use serde_json::json;

    use super::capture;
    use crate::{PluginEntry, RuneShellState};

    fn empty_navigation() -> NavigationSnapshot {
        NavigationSnapshot {
            revision: Revision::new("0"),
            route: Route::Inbox {
                done: false,
                item: None,
            },
            project: None,
            projects: Vec::new(),
            runs: Vec::new(),
            next: None,
        }
    }

    #[test]
    fn capture_omits_enabled_plugins_when_catalog_empty() {
        let state = RuneShellState::default();
        let nav = empty_navigation();
        let captured = capture(&state, &nav, (1280.0, 800.0));
        assert!(
            !captured.contains_key("enabled_plugins"),
            "empty state.plugins should omit enabled_plugins so built-ins remain enabled"
        );
    }

    #[test]
    fn capture_populates_enabled_plugins_from_enabled_entries() {
        let mut state = RuneShellState::default();
        state.plugins = vec![
            PluginEntry {
                name: "heiko-mcp".into(),
                summary: "MCP".into(),
                enabled: true,
                accent: None,
                is_luau: false,
                status_note: None,
            },
            PluginEntry {
                name: "heiko-issues".into(),
                summary: "Issues".into(),
                enabled: false,
                accent: None,
                is_luau: true,
                status_note: None,
            },
            PluginEntry {
                name: "heiko-agents".into(),
                summary: "Agents".into(),
                enabled: true,
                accent: None,
                is_luau: false,
                status_note: None,
            },
        ];
        let nav = empty_navigation();
        let captured = capture(&state, &nav, (1280.0, 800.0));
        assert_eq!(
            captured.get("enabled_plugins"),
            Some(&json!(["heiko-mcp", "heiko-agents"]))
        );
    }
}

//! Populates `window.state` for Luau screens using the direct state bridge.
//!
//! Parallel migration waves add domain-specific sub-modules under
//! `ui_state/<domain>.rs` and populate their top-level keys from [`capture`].

use std::collections::BTreeSet;

use heiko_ui_state::client_navigation::NavigationSnapshot;
use serde_json::{Map, Value, json};

use crate::RuneShellState;

pub(super) mod agents;
mod issues;
pub(crate) mod models;
pub(super) mod nav;
pub(super) mod plugin_details;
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
    inspector_drawer_open: bool,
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
    state.with_workspace(|ws| {
        let catalog_plugins =
            crate::plugins::catalog_plugins(&ws.synced.catalog);
        if !catalog_plugins.is_empty() {
            let mut enabled_plugins: Vec<String> = Vec::new();
            let mut seen: BTreeSet<String> = BTreeSet::new();
            let mut disabled: BTreeSet<&str> = BTreeSet::new();
            for plugin in &catalog_plugins {
                if plugin.enabled {
                    if seen.insert(plugin.name.clone()) {
                        enabled_plugins.push(plugin.name.clone());
                    }
                } else {
                    disabled.insert(plugin.name.as_str());
                }
            }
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
            map.insert("enabled_plugins".into(), json!(enabled_plugins));
        }
        map.insert(
            "settings_store".into(),
            ws.synced.catalog.models.settings.settings_snapshot(),
        );
    });
    workspace::insert(&mut map, state, compact);
    review::insert(&mut map, state);
    models::populate(&mut map, state, navigation);
    issues::insert(state, &mut map);
    setup::populate(state, navigation, &mut map);
    nav::populate(&mut map, state, navigation);
    run::insert(&mut map, state, viewport, inspector_drawer_open);
    agents::insert(state, &mut map);
    plugin_details::insert(state, &mut map);
    map
}

#[cfg(test)]
mod tests {
    use heiko_ui_client::{Revision, route::Route};
    use heiko_ui_plugin::PluginValue;
    use heiko_ui_state::{
        catalog::{Catalog, PluginInfo},
        client_navigation::NavigationSnapshot,
        update::HostUpdate,
    };
    use serde_json::json;

    use super::capture;
    use crate::RuneShellState;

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
        let captured = capture(&state, &nav, (1280.0, 800.0), false);
        assert!(
            !captured.contains_key("enabled_plugins"),
            "empty catalog plugins should omit enabled_plugins so built-ins remain enabled"
        );
    }

    #[test]
    fn capture_populates_enabled_plugins_from_enabled_entries() {
        let mut state = RuneShellState::default();
        let mut catalog = Catalog {
            plugins: vec![
                PluginInfo {
                    name: "heiko-mcp".into(),
                    description: "MCP".into(),
                    ..PluginInfo::default()
                },
                PluginInfo {
                    name: "heiko-agents".into(),
                    description: "Agents".into(),
                    ..PluginInfo::default()
                },
            ],
            ..Catalog::default()
        };
        catalog.plugin_data.insert(
            "heiko-luau-plugins".into(),
            PluginValue::from_json(json!({
                "plugins": [
                    {
                        "name": "heiko-issues",
                        "description": "Issues",
                        "standing": { "state": "disabled" }
                    }
                ]
            })),
        );
        state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
        let nav = empty_navigation();
        let captured = capture(&state, &nav, (1280.0, 800.0), false);
        assert_eq!(
            captured.get("enabled_plugins"),
            Some(&json!(["heiko-mcp", "heiko-agents", "heiko-luau-plugins"]))
        );
    }

    #[test]
    fn settings_patch_updates_settings_store_and_emits_workspace_event() {
        let mut state = RuneShellState::default();
        super::super::ui_dispatch::apply(
            &mut state,
            None,
            json!({
                "kind": "settings_patch",
                "namespace": "app",
                "patch": {
                    "density": "compact",
                    "app_model": { "kind": "off" },
                }
            }),
        );
        let nav = empty_navigation();
        let captured = capture(&state, &nav, (1280.0, 800.0), false);
        let store = captured.get("settings_store").expect("settings_store");
        assert_eq!(store["global"]["app"]["density"], json!("compact"));
        assert_eq!(
            store["global"]["app"]["app_model"],
            json!({ "kind": "off" })
        );
        assert!(state.pending_workspace_events.iter().any(|ev| matches!(
            ev,
            heiko_ui_state::workspace::WorkspaceEvent::PatchSetting {
                namespace,
                project: None,
                ..
            } if namespace == "app"
        )));
    }
}

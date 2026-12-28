//! Populates `window.state` for Luau screens using the direct state bridge.
//!
//! Parallel migration waves add domain-specific sub-modules under
//! `ui_state/<domain>.rs` and populate their top-level keys from [`capture`].

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::bridge::{
    CapabilitiesState,
    OwnerSummary,
    UiStateSnapshot,
    ViewportState,
};
use serde_json::{Map, Value};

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

pub(super) fn insert_view(
    map: &mut Map<String, Value>,
    key: &str,
    view: impl serde::Serialize,
) {
    map.insert(key.into(), serde_json::to_value(view).expect(key));
}

pub(super) fn insert_opt(
    map: &mut Map<String, Value>,
    key: &str,
    view: Option<impl serde::Serialize>,
) {
    if let Some(view) = view {
        insert_view(map, key, view);
    }
}

pub(super) struct Captured {
    pub snapshot: UiStateSnapshot,
    pub models: models::Panels,
    pub inbox: Option<super::inbox::InboxPage>,
    pub editor: Option<super::issue_editor::Editor>,
    pub answers: Vec<heiko_ui_client::bridge::state::agents::NoticeTarget>,
}

pub(super) fn capture(
    state: &RuneShellState,
    viewport: (f32, f32),
    inspector_drawer_open: bool,
) -> Captured {
    let (width, height) = viewport;
    let compact = super::phone_layout(state);
    let mut enabled_plugins_opt: Option<Vec<String>> = None;
    let (route, owner, owners) = state.with_workspace(|ws| {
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
            for (_, owner) in ws.synced.catalog.owners() {
                for name in owner.plugins.keys() {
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
            enabled_plugins_opt = Some(enabled_plugins);
        }
        let route = heiko_ui_client::route::Route::from(ws.route());
        let owner = OwnerSummary {
            id: ws.project,
            name: ws
                .synced
                .catalog
                .owner(ws.project)
                .map(|o| o.name.clone())
                .unwrap_or_default(),
        };
        let owners = ws
            .synced
            .catalog
            .owners()
            .map(|(id, entry)| OwnerSummary {
                id,
                name: entry.name.clone(),
            })
            .collect();
        (route, owner, owners)
    });
    let mut map = Map::new();
    review::insert(&mut map, state);
    let models = models::populate(&mut map, state, owner.id);
    let editor = issues::insert(state, &mut map);
    if let Some(editor) = &editor {
        insert_view(&mut map, "issue_editor", editor.view(state));
    }
    setup::populate(state, &mut map);

    let inbox = super::inbox::InboxPage::capture(state, compact);
    let attention = inbox
        .as_ref()
        .map_or_else(|| state.attention_count(), |page| page.list.waiting);
    nav::populate(&mut map, state, &route, owner.id, attention);
    if let Some(page) = &inbox {
        insert_view(&mut map, "inbox_list", &page.list);
        insert_opt(
            &mut map,
            "inbox_preview",
            page.preview.as_ref().map(|p| p.view(state, compact)),
        );
    }

    run::insert(&mut map, state, viewport, inspector_drawer_open);
    let answers = agents::insert(state, &mut map);
    plugin_details::insert(state, &mut map);
    let domains: BTreeMap<String, Value> = map.into_iter().collect();
    Captured {
        models,
        snapshot: UiStateSnapshot {
            route,
            owner,
            owners,
            viewport: ViewportState {
                width,
                height,
                compact,
            },
            capabilities: CapabilitiesState {
                direct_dispatch: true,
            },
            enabled_plugins: enabled_plugins_opt,
            search: None,
            domains,
        },
        inbox,
        editor,
        answers,
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::PluginValue;
    use heiko_ui_state::{
        catalog::{Catalog, PluginInfo},
        update::HostUpdate,
    };
    use serde_json::json;

    use super::capture;
    use crate::RuneShellState;

    #[test]
    fn capture_omits_enabled_plugins_when_catalog_empty() {
        let state = RuneShellState::default();
        let captured = capture(&state, (1280.0, 800.0), false).snapshot;
        assert!(
            captured.enabled_plugins.is_none(),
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
        let captured = capture(&state, (1280.0, 800.0), false).snapshot;
        assert_eq!(
            captured.enabled_plugins,
            Some(vec![
                "heiko-mcp".to_owned(),
                "heiko-agents".to_owned(),
                "heiko-luau-plugins".to_owned(),
            ])
        );
    }
}

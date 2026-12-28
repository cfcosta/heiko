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
        let catalog = &ws.synced.catalog;
        if !catalog.plugins.is_empty() || !catalog.packages().is_empty() {
            let mut seen = BTreeSet::new();
            let disabled: BTreeSet<&str> = catalog
                .packages()
                .iter()
                .filter(|p| !p.enabled())
                .map(|p| p.name.as_str())
                .collect();
            let names = catalog
                .plugins
                .iter()
                .map(|p| p.name.as_str())
                .chain(catalog.packages().iter().map(|p| p.name.as_str()))
                .chain(catalog.plugin_data.keys().map(String::as_str))
                .chain(catalog.owners().flat_map(|(_, owner)| {
                    owner.plugins.keys().map(String::as_str)
                }))
                .chain(
                    (!ws.synced.ui_state.of("heiko-tools").is_empty())
                        .then_some("heiko-tools"),
                );
            enabled_plugins_opt = Some(
                names
                    .filter(|&name| {
                        !disabled.contains(name) && seen.insert(name)
                    })
                    .map(str::to_owned)
                    .collect(),
            );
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
                        "tests": [], "version": "1",
                    "state":{"kind":"disabled","source":"user"}
                    }
                ]
            })),
        );
        catalog
            .plugin_data
            .insert("heiko-issues".into(), PluginValue::from_json(json!({})));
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

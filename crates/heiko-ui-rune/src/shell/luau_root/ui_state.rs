//! Populates `window.state` for Luau screens using the direct state bridge.
//!
//! Parallel migration waves add domain-specific sub-modules under
//! `ui_state/<domain>.rs` and populate their top-level keys from [`capture`].

use heiko_ui_state::client_navigation::NavigationSnapshot;
use serde_json::{Map, Value, json};

use crate::RuneShellState;

pub(super) mod agents;
pub(crate) mod cards;
mod issues;
pub(crate) mod models;
pub(super) mod nav;
pub(super) mod review;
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

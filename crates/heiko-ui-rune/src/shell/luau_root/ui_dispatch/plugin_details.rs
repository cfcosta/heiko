//! Direct dispatch handler for the Plugin Details screen.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_plugin::{ENTRY, client_surface::str_field};
use serde_json::json;

use super::DispatchCx;
use crate::{
    RuneShellState,
    shell::luau_root::{plugin_helpers as ph, ui_state::plugin_details as pd},
};

pub(super) fn apply(
    cx: &mut DispatchCx<'_>,
    command: heiko_ui_client::bridge::PluginDetailsCommand,
) {
    use heiko_ui_client::bridge::PluginDetailsCommand as C;
    match command {
        C::PluginDetailsOpenPackage { id } => {
            if let Some((name, dup)) = find_plugin_target(cx.state, &id) {
                let mut params = BTreeMap::from([(ENTRY.to_owned(), name)]);
                if dup {
                    params.insert(pd::PACKAGE_ID_PARAM.to_owned(), id);
                }
                cx.nav_plugin(
                    pd::LUAU_PLUGINS_MANAGER,
                    pd::LUAU_PLUGINS_PAGE,
                    params,
                );
            }
        }
        C::PluginDetailsBackToOverview => {
            cx.nav_plugin(
                pd::LUAU_PLUGINS_MANAGER,
                pd::LUAU_PLUGINS_PAGE,
                BTreeMap::new(),
            );
        }
        C::PluginDetailsToggleTest { id } => {
            let mut expanded: BTreeSet<String> = ph::local_ui_get_or_default(
                cx.state,
                pd::PLUGIN_DETAILS_UI_NAMESPACE,
                pd::PLUGIN_DETAILS_EXPANDED_KEY,
            );
            if !expanded.remove(&id) {
                if expanded.len() >= 256 {
                    expanded.clear();
                }
                expanded.insert(id);
            }
            ph::local_ui_set(
                cx.state,
                pd::PLUGIN_DETAILS_UI_NAMESPACE,
                pd::PLUGIN_DETAILS_EXPANDED_KEY,
                &expanded,
            );
        }
        C::PluginDetailsSetEnabled { id, enabled } => {
            if let Some((name, _)) = find_plugin_target(cx.state, &id) {
                cx.emit_plugin_act(
                    pd::LUAU_PLUGINS_MANAGER,
                    json!({
                        "act": "set_enabled",
                        "plugin": name,
                        "enabled": enabled,
                    }),
                );
            }
        }
        C::PluginDetailsForkBuiltIn { id } => {
            if let Some((name, _)) = find_plugin_target(cx.state, &id) {
                cx.emit_plugin_act(
                    pd::LUAU_PLUGINS_MANAGER,
                    json!({ "act": "fork_built_in", "plugin": name }),
                );
            }
        }
        C::PluginDetailsRevertBuiltIn { id } => {
            if let Some((name, _)) = find_plugin_target(cx.state, &id) {
                cx.emit_plugin_act(
                    pd::LUAU_PLUGINS_MANAGER,
                    json!({ "act": "revert_built_in", "plugin": name }),
                );
            }
        }
        C::PluginDetailsWritePlugin => {
            cx.state.put_plugin_composer_text("/plugin ".to_owned());
        }
    }
}

fn find_plugin_target(
    state: &RuneShellState,
    id: &str,
) -> Option<(String, bool)> {
    state.with_workspace(|ws| {
        let entries =
            ph::catalog_plugin_data_raw(ws, pd::LUAU_PLUGINS_MANAGER)?
                .get("plugins")?
                .as_array()?;
        let entry = entries.iter().find(|e| pd::plugin_entry_id(e) == id)?;
        let name = str_field(entry, "name")?.trim();
        if name.is_empty() {
            return None;
        }
        let dup = entries
            .iter()
            .filter(|e| str_field(e, "name") == Some(name))
            .count()
            > 1;
        Some((name.to_owned(), dup))
    })
}

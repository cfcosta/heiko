//! Direct dispatch handler for the Plugin Details screen.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_plugin::{ENTRY, client_surface::str_field};
use heiko_ui_state::route::Route;
use rune::Tx;
use serde_json::{Value, json};

use crate::{
    RuneShellState,
    shell::luau_root::{plugin_helpers as ph, ui_state::plugin_details as pd},
};

pub(super) fn try_apply(
    state: &mut RuneShellState,
    _tx: Option<&mut Tx>,
    value: &Value,
) -> bool {
    apply_inner(state, value).is_some()
}

fn nav_plugin(
    state: &mut RuneShellState,
    plugin: &str,
    page: &str,
    params: BTreeMap<String, String>,
) {
    state.navigate_workspace(Route::Plugin {
        plugin: plugin.to_owned(),
        page: page.to_owned(),
        params,
    });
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

fn apply_inner(state: &mut RuneShellState, v: &Value) -> Option<()> {
    let kind = str_field(v, "kind")?;
    match kind {
        "plugin_details_open_package" => {
            let id = str_field(v, "id")?;
            if let Some((name, dup)) = find_plugin_target(state, id) {
                let mut params = BTreeMap::from([(ENTRY.to_owned(), name)]);
                if dup {
                    params
                        .insert(pd::PACKAGE_ID_PARAM.to_owned(), id.to_owned());
                }
                nav_plugin(
                    state,
                    pd::LUAU_PLUGINS_MANAGER,
                    pd::LUAU_PLUGINS_PAGE,
                    params,
                );
            }
        }
        "plugin_details_back_to_overview" => {
            nav_plugin(
                state,
                pd::LUAU_PLUGINS_MANAGER,
                pd::LUAU_PLUGINS_PAGE,
                BTreeMap::new(),
            );
        }
        "plugin_details_toggle_test" => {
            let id = str_field(v, "id")?;
            let mut expanded: BTreeSet<String> = ph::local_ui_get_or_default(
                state,
                pd::PLUGIN_DETAILS_UI_NAMESPACE,
                pd::PLUGIN_DETAILS_EXPANDED_KEY,
            );
            if !expanded.remove(id) {
                if expanded.len() >= 256 {
                    expanded.clear();
                }
                expanded.insert(id.to_owned());
            }
            ph::local_ui_set(
                state,
                pd::PLUGIN_DETAILS_UI_NAMESPACE,
                pd::PLUGIN_DETAILS_EXPANDED_KEY,
                &expanded,
            );
        }
        "plugin_details_set_enabled" => {
            let id = str_field(v, "id")?;
            let enabled = v.get("enabled").and_then(Value::as_bool)?;
            if let Some((name, _)) = find_plugin_target(state, id) {
                ph::emit_plugin_act(
                    state,
                    pd::LUAU_PLUGINS_MANAGER,
                    json!({
                        "act": "set_enabled",
                        "plugin": name,
                        "enabled": enabled,
                    }),
                );
            }
        }
        "plugin_details_fork_built_in" | "plugin_details_revert_built_in" => {
            let act = kind.strip_prefix("plugin_details_")?;
            if let Some((name, _)) =
                find_plugin_target(state, str_field(v, "id")?)
            {
                ph::emit_plugin_act(
                    state,
                    pd::LUAU_PLUGINS_MANAGER,
                    json!({ "act": act, "plugin": name }),
                );
            }
        }
        "plugin_details_write_plugin" => {
            state.put_plugin_composer_text("/plugin ".to_owned());
        }
        _ => return None,
    }
    Some(())
}

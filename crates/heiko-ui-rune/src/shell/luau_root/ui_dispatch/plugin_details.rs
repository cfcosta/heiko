//! Resolve each control against the same live selection used to render it.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::bridge::PluginDetailsCommand as C;
use heiko_ui_plugin::{
    ENTRY,
    SCOPE,
    Scope,
    luau::catalog::{Entry, MANAGER, PackageSource},
};
use heiko_ui_state::route::Route;
use serde_json::json;

use super::DispatchCx;
use crate::{
    RuneShellState,
    ShellAction,
    shell::luau_root::{
        plugin_helpers as ph,
        ui_state::{
            nav::MANAGER_PAGE,
            plugin_details::{self as pd, Selection},
        },
    },
};

pub(super) fn apply(cx: &mut DispatchCx<'_>, command: C) {
    match command {
        C::PluginDetailsOpenPackage { id } => {
            let params = cx.state.with_workspace(|ws| {
                if !matches!(pd::manager_page(ws), Some(Selection::Overview)) {
                    return None;
                }
                let catalog = &ws.synced.catalog;
                let entries = catalog.packages();
                let entry =
                    entries.iter().find(|e| pd::entry_id(catalog, e) == id)?;
                let mut params =
                    BTreeMap::from([(ENTRY.to_owned(), entry.name.clone())]);
                if entries
                    .iter()
                    .filter(|e| e.name == entry.name)
                    .nth(1)
                    .is_some()
                {
                    params.insert(pd::PACKAGE_ID_PARAM.to_owned(), id);
                }
                Some(params)
            });
            if let Some(params) = params {
                cx.nav_plugin(MANAGER, MANAGER_PAGE, params);
            }
        }
        C::PluginDetailsBackToOverview => {
            if cx.state.with_workspace(|ws| pd::manager_page(ws).is_some()) {
                cx.nav_plugin(MANAGER, MANAGER_PAGE, BTreeMap::new());
            }
        }
        C::PluginDetailsToggleTest { id } => {
            let live = cx.state.with_workspace(|ws| {
                let Some(Selection::Package { entry, .. }) =
                    pd::manager_page(ws)
                else {
                    return false;
                };
                let package = pd::entry_id(&ws.synced.catalog, entry);
                pd::tests(&package, entry).any(|(test, _)| test == id)
            });
            if !live {
                return;
            }
            let mut expanded: BTreeSet<String> = ph::local_ui_get_or_default(
                cx.state,
                pd::PLUGIN_DETAILS_UI_NAMESPACE,
                pd::PLUGIN_DETAILS_EXPANDED_KEY,
            );
            if !expanded.remove(&id) {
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
            if let Some(name) =
                selected(cx.state, &id, |e| e.enabled() != enabled)
            {
                cx.emit_plugin_act(MANAGER, json!({"act":"set_enabled","plugin":name,"enabled":enabled}));
            }
        }
        C::PluginDetailsForkBuiltIn { id } => {
            if let Some(name) = selected(cx.state, &id, |e| {
                e.source() == PackageSource::BuiltIn
            }) {
                cx.emit_plugin_act(
                    MANAGER,
                    json!({"act":"fork_built_in","plugin":name}),
                );
            }
        }
        C::PluginDetailsRevertBuiltIn { id } => {
            if let Some(name) = selected(cx.state, &id, |entry| {
                entry.source() == PackageSource::Override
            }) {
                cx.emit_plugin_act(
                    MANAGER,
                    json!({"act":"revert_built_in","plugin":name}),
                );
            }
        }
        C::PluginDetailsSelectScope { id } => {
            let params = cx.state.with_workspace(|ws| {
                let Selection::Package { entry, params } =
                    pd::manager_page(ws)?
                else {
                    return None;
                };
                let (_, scope, _) = pd::scopes(&ws.synced.catalog, entry)
                    .find(|(key, ..)| key == &id)?;
                let mut params = params.clone();
                match scope {
                    Scope::App => params.remove(SCOPE),
                    Scope::Owner(owner) => {
                        params.insert(SCOPE.to_owned(), owner.to_string())
                    }
                };
                Some(params)
            });
            if let Some(params) = params {
                cx.nav_plugin(MANAGER, MANAGER_PAGE, params);
            }
        }
        C::PluginDetailsOpenChat { run_id } => {
            let run = cx.state.with_workspace(|ws| {
                if !matches!(pd::manager_page(ws), Some(Selection::Overview)) {
                    return None;
                }
                pd::chats(ws)
                    .find(|run| run.id.0.as_ref() == run_id)
                    .map(|run| run.id.clone())
            });
            if let Some(run) = run {
                cx.state.navigate_workspace(Route::Run(run));
            }
        }
        C::PluginDetailsWritePlugin => {
            let source = cx.state.with_workspace(|ws| {
                if !matches!(ws.route(), Route::Plugins)
                    && !matches!(
                        pd::manager_page(ws),
                        Some(Selection::Overview)
                    )
                {
                    return None;
                }
                pd::source(&ws.synced.catalog).ok().cloned()
            });
            if let Some(source) = source {
                cx.state.put_plugin_composer_text("/plugin ".to_owned());
                cx.state.apply(ShellAction::SelectCheckout(Some(source)));
            }
        }
    }
}

fn selected(
    state: &RuneShellState,
    id: &str,
    allowed: impl FnOnce(&Entry) -> bool,
) -> Option<String> {
    state.with_workspace(|ws| {
        let Selection::Package { entry, .. } = pd::manager_page(ws)? else {
            return None;
        };
        (pd::entry_id(&ws.synced.catalog, entry) == id && allowed(entry))
            .then(|| entry.name.clone())
    })
}

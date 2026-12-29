//! Native settings slot for the plugin details page.

use std::collections::BTreeMap;

use heiko_ui_plugin::tree::Node;
use heiko_ui_state::plugins::{Origin, registry};
use rune::{El, col};

use crate::{
    RuneShellState,
    format::plugin_page_width,
    plugins,
    shell::{
        ContentFrame,
        luau_root::{
            plugin_helpers::{ScopedSlotSpec, draw_scoped_plugin_node},
            scoped_plugin::{Mounted, Scope},
            ui_state::plugin_details::settings_params,
        },
    },
};

// ---------------------------------------------------------------------------
// Plugin details native settings slot
// ---------------------------------------------------------------------------

pub(crate) const PLUGIN_DETAILS_SETTINGS_SLOT: &str =
    "native/plugin-details-settings";
pub(crate) const PLUGIN_DETAILS_FETCH_PREFIX: &str =
    "heiko-plugin-details-settings/";

#[derive(PartialEq)]
pub(crate) struct PluginDetailsSettingsSlot {
    scope: Scope,
    provider: &'static str,
    tree: Node,
    params: BTreeMap<String, String>,
}

impl PluginDetailsSettingsSlot {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let (scope, settings_params) = state.with_workspace(|workspace| {
            let settings_params = settings_params(workspace)?.clone();
            let scope =
                Scope::new(state, workspace.route().clone(), workspace.owner);
            Some((scope, settings_params))
        })?;

        let erased = registry().get(heiko_ui_plugin::luau::catalog::MANAGER)?;
        let (drawn, _) = plugins::with_plugin(
            state,
            erased.as_ref(),
            None,
            &settings_params,
            |p, env| p.draw_settings(env),
        );
        let tree = drawn?;
        Some(Self {
            scope,
            provider: erased.name(),
            tree,
            params: settings_params,
        })
    }

    pub(crate) fn mount_spec(&self) -> ScopedSlotSpec<'_> {
        ScopedSlotSpec {
            scope: &self.scope,
            provider: self.provider,
            fetch_prefix: PLUGIN_DETAILS_FETCH_PREFIX,
        }
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: &Mounted,
    ) -> Option<El> {
        let body = draw_scoped_plugin_node(
            state,
            Origin {
                run: None,
                params: self.params.clone(),
            },
            self.provider,
            mounted.key(),
            &self.tree,
            plugin_page_width(state, frame.layout, true),
            mounted,
        );
        Some(
            col()
                .key("plugin-details-settings-child")
                .w_full()
                .min_w(0.0)
                .child(body),
        )
    }
}

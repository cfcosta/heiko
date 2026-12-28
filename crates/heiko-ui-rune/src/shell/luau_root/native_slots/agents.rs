//! Native Rune slot drawers and mount tables backing `children["native/..."]`
//! for the Agents and Plugin Details screens.

use std::collections::BTreeMap;

use heiko_ui_client::{binding::MountId, bridge::state::agents::NoticeTarget};
use heiko_ui_kit_rune::theme::Theme;
use heiko_ui_plugin::{agents::NoticeKind, tree::Node};
use heiko_ui_state::plugins::{Origin, registry};
use rune::{El, col, edit_access};

use crate::{
    RuneShellState,
    format::plugin_page_width,
    plugins,
    shell::{
        ContentFrame,
        luau_root::{
            plugin_helpers::{
                ScopedSlotSpec,
                draw_card_text_input,
                draw_scoped_plugin_node,
            },
            scoped_plugin::{Mounted, Scope},
            slot_mounts::SlotTable,
            ui_state::{agents::live_notice, plugin_details::settings_params},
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
                Scope::new(state, workspace.route().clone(), workspace.project);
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

// ---------------------------------------------------------------------------
// Agents notices native free-text answer mounts
// ---------------------------------------------------------------------------

#[derive(Default)]
pub(crate) struct NoticeAnswerMounts {
    table: SlotTable<NoticeTarget>,
}

impl NoticeAnswerMounts {
    pub(crate) fn mounts_from_state(
        &mut self,
        inputs: &[NoticeTarget],
    ) -> BTreeMap<String, MountId> {
        self.table.sync_entries(
            inputs.iter().map(|target| (target.slot(), *target)),
            "agent notice answer mount",
        )
    }

    pub(crate) fn draw_mount(
        &self,
        mount: MountId,
        state: &RuneShellState,
        theme: &Theme,
    ) -> Option<El> {
        let target = *self.table.get(mount)?;
        let key = target.input_key();
        let edit = state.plugin_inputs.get(&key).cloned().unwrap_or_default();
        Some(
            draw_card_text_input(
                &edit,
                key.clone(),
                format!("{} answer for {}", target.agent, target.notice_id),
                "Your answer",
                true,
                theme,
            )
            .on_edit(edit_access(
                move |state: &mut RuneShellState| {
                    if !matches!(
                        live_notice(state, target),
                        Some(NoticeKind::FreeText)
                    ) {
                        return &mut state.ignored_edit;
                    }
                    state.plugin_inputs.entry(key.clone()).or_default()
                },
            )),
        )
    }
}

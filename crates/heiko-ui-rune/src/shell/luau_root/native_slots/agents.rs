//! Native Rune slot drawers and mount tables backing `children["native/..."]`
//! for the Agents and Plugin Details screens.

use std::collections::BTreeMap;

use heiko_ui_client::{binding::MountId, bridge::state::agents::NoticeTarget};
use heiko_ui_kit_rune::theme::Theme;
use heiko_ui_plugin::{ENTRY, agents::NoticeKind, tree::Node};
use heiko_ui_state::{
    plugins::{Origin, registry},
    route::Route,
};
use rune::{El, col, edit_access};
use serde_json::Value;

use crate::{
    RuneShellState,
    format::plugin_page_width,
    plugins,
    shell::{
        ContentFrame,
        luau_root::{
            plugin_helpers::{
                ScopedSlotSpec,
                catalog_plugin_data_raw,
                draw_card_text_input,
                draw_scoped_plugin_node,
            },
            scoped_plugin::{Mounted, Scope},
            slot_mounts::SlotTable,
            ui_state::{agents::live_notice, plugin_details::plugin_entry_id},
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

const LUAU_PLUGINS_MANAGER: &str = "heiko-luau-plugins";
const LUAU_PLUGINS_PAGE: &str = "luau-plugins";
const PACKAGE_ID_PARAM: &str = "package_id";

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
            let Route::Plugin {
                plugin,
                page,
                params,
            } = workspace.route()
            else {
                return None;
            };
            if plugin != LUAU_PLUGINS_MANAGER
                || page != LUAU_PLUGINS_PAGE
                || params.contains_key("page")
            {
                return None;
            }
            let entry_name = params.get(ENTRY).map(String::as_str)?;
            let requested_id = params.get(PACKAGE_ID_PARAM).map(String::as_str);
            let entries =
                catalog_plugin_data_raw(workspace, LUAU_PLUGINS_MANAGER)?
                    .get("plugins")?
                    .as_array()?;
            let entry = entries.iter().find(|entry| {
                let name_matches = entry.get("name").and_then(Value::as_str)
                    == Some(entry_name);
                if !name_matches {
                    return false;
                }
                requested_id.is_none_or(|id| plugin_entry_id(entry) == id)
            })?;
            let declaration = entry.get("declaration");
            let declares_settings = declaration
                .and_then(|decl| decl.get("settings"))
                .is_some_and(|val| !val.is_null());
            let declares_secrets = declaration
                .and_then(|decl| decl.get("uses"))
                .and_then(|uses| uses.get("secrets"))
                .and_then(Value::as_array)
                .is_some_and(|secrets| !secrets.is_empty());
            if !declares_settings && !declares_secrets {
                return None;
            }
            let mut settings_params = params.clone();
            settings_params.insert(ENTRY.to_owned(), entry_name.to_owned());

            let scope =
                Scope::new(state, workspace.route().clone(), workspace.project);
            Some((scope, settings_params))
        })?;

        let erased = registry().get(LUAU_PLUGINS_MANAGER)?;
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

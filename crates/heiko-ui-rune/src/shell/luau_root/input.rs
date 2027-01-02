//! Snapshot capture and native-slot mount planning for a Luau window frame.

use std::collections::BTreeMap;

use heiko_ui_client::{binding::MountId, bridge::state::nav::TabSize};

use super::{
    agent_keys,
    client_surfaces,
    issue_editor,
    mounts::SliceMounts,
    native_slots,
    ui_state::{self, run::TranscriptPosition},
};
use crate::{RuneShellState, shell::search};

#[derive(PartialEq)]
pub(super) struct Input {
    pub(super) plugin_details_settings:
        Option<native_slots::plugin_details::PluginDetailsSettingsSlot>,
    pub(super) search: Option<search::Snapshot>,
    // Native Rune slot backing state (NOT emitted as window.<slice> props):
    pub(super) selected_run_id: Option<heiko_agent::tool::RunId>,
    pub(super) transcript_position: TranscriptPosition,
    pub(super) settings_slot: Option<native_slots::settings::Page>,
    pub(super) setup_provider_slot:
        Option<native_slots::setup::SetupProviderSlot>,
    pub(super) models: ui_state::models::Panels,
    pub(super) issue_editor: Option<issue_editor::Editor>,
    pub(super) composer: Option<crate::composer::Slot>,
    pub(super) team_chat_slot: Option<native_slots::inbox::TeamChatTranscript>,
    pub(super) team_composer_slot:
        Option<native_slots::inbox::TeamChatComposer>,
    pub(super) app_chat_slot: Option<native_slots::app_chat::AppChatBody>,
    pub(super) app_composer_slot:
        Option<native_slots::app_chat::AppChatComposer>,
    pub(super) inspector_slot: Option<native_slots::inspector::Inspector>,
    pub(super) phones_pairing_slot:
        Option<native_slots::phones_management::PairingSlot>,
    pub(super) transcript: Option<ui_state::run::transcript::Native>,
    pub(super) client_surfaces: client_surfaces::CapturedClientSurfaces,
    pub(super) viewport: heiko_ui_client::bridge::ViewportState,
    pub(super) ui_state: heiko_ui_client::bridge::UiStateSnapshot,
}

const DEDICATED_STATE_KEYS: &[&str] =
    &["issues_board", "phones_management", "plugin_details"];

const DEDICATED_PLACEMENTS: &[(&str, &str)] =
    &[("decide_settings", "key_page"), ("agent_keys", "full_page")];

const STATE_KEY_SLOTS: &[(&str, &str)] = &[
    (
        "issue_triage",
        native_slots::widgets::ISSUE_TRIAGE_REASON_SLOT,
    ),
    ("issue_editor", issue_editor::TITLE),
    ("issue_editor", issue_editor::DESCRIPTION),
    ("sidebar", native_slots::widgets::SIDEBAR_BRAND_SLOT),
    (
        "setup_repos",
        native_slots::widgets::SETUP_REPOS_FILTER_SLOT,
    ),
];

const STATE_FLAG_SLOTS: &[(&str, &str, &str)] = &[
    (
        "review_status",
        "editable",
        native_slots::review_draft::TITLE,
    ),
    (
        "review_status",
        "editable",
        native_slots::review_draft::BODY,
    ),
    (
        "pair_flow",
        "has_native_controls",
        native_slots::widgets::PAIR_FLOW_CONTROLS_SLOT,
    ),
    (
        "decide_settings",
        "has_key_slot",
        ui_state::models::decide_settings::SLOT,
    ),
    ("agent_keys", "has_entry_slot", agent_keys::SLOT),
    (
        "connect",
        "has_entry_slot",
        ui_state::models::connect::ENTRY_SLOT,
    ),
    (
        "connect",
        "searchable",
        ui_state::models::connect::SEARCH_SLOT,
    ),
    (
        "openrouter_account",
        "has_signin_slot",
        ui_state::models::openrouter_account::SIGNIN_SLOT,
    ),
    (
        "google_account",
        "has_signin_slot",
        ui_state::models::google_account::SIGNIN_SLOT,
    ),
    (
        "chatgpt_account",
        "has_signin_slot",
        ui_state::models::chatgpt_account::SIGNIN_SLOT,
    ),
];

impl Input {
    pub(super) fn capture(
        plugins: &heiko_ui_plugin::Registry,
        state: &RuneShellState,
        viewport: (f32, f32),
        inspector_drawer_open: bool,
        transcript_position: TranscriptPosition,
    ) -> Self {
        let viewport = if state.phone_preview() {
            (390.0, 844.0)
        } else {
            viewport
        };
        let layout = crate::ShellLayout::from_width(viewport.0);
        let compact = layout.is_phone();
        let (route, selected_run_id) = state.with_workspace(|workspace| {
            (
                workspace.route().clone(),
                workspace.selected_client_run().map(|run| run.id.clone()),
            )
        });
        let plugin_details_settings =
            native_slots::plugin_details::PluginDetailsSettingsSlot::capture(
                state,
            );
        let client_surfaces =
            client_surfaces::CapturedClientSurfaces::capture(state, plugins);
        // While the agent's chat is on screen the person is reading it
        // there: mark its replies seen. An app can hide the chat, or be
        // hidden by it, and other screens show it when there is room.
        let chat_shows = match ui_state::nav::tab_sizes(state, viewport.0) {
            Some(sizes) => sizes.now != TabSize::Thing,
            None if matches!(route, heiko_ui_state::route::Route::Home) => true,
            None => !compact && viewport.0 >= ui_state::nav::TWO_HALVES,
        };
        let visible_team_view = chat_shows
            .then(|| client_surfaces.views.get("agent_team"))
            .flatten()
            .filter(|view| {
                view.get("first_request")
                    .and_then(serde_json::Value::as_bool)
                    != Some(true)
            });
        let visible_team_chat = visible_team_view.and_then(|_| {
            native_slots::inbox::mark_active_agent_chat_seen(state)
        });
        let team_chat_slot =
            visible_team_chat.as_ref().and_then(|chat_run_id| {
                let name = visible_team_view
                    .and_then(|v| v.get("name"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("Agent");
                native_slots::inbox::TeamChatTranscript::capture(
                    state,
                    chat_run_id,
                    name,
                )
            });
        let team_composer_slot =
            client_surfaces.views.get("agent_team").and_then(|view| {
                native_slots::inbox::TeamChatComposer::capture(state, view)
            });
        let app_view = client_surfaces.views.get("app_chat");
        let app_chat_slot = app_view.filter(|_| chat_shows).and_then(|view| {
            native_slots::app_chat::AppChatBody::capture(state, view)
        });
        let app_composer_slot = app_view.and_then(|view| {
            native_slots::app_chat::AppChatComposer::capture(
                state,
                view,
                !chat_shows,
            )
        });
        let ui_state::Captured {
            snapshot: mut ui_state,
            inspector_slot,
            transcript,
            models,
            editor: issue_editor,
        } = ui_state::capture(
            state,
            viewport,
            inspector_drawer_open,
            transcript_position,
        );
        let phones_pairing_slot =
            native_slots::phones_management::capture(state, &mut ui_state);
        client_surfaces.populate_state(&mut ui_state);
        let search = search::Snapshot::capture(
            state,
            if compact {
                crate::ShellLayout::Phone
            } else {
                layout
            },
        );
        ui_state.search = search.as_ref().map(|s| s.view.clone());
        let dedicated_plugin_route = client_surfaces.dedicated
            || DEDICATED_STATE_KEYS
                .iter()
                .any(|key| ui_state.contains_domain(key))
            || DEDICATED_PLACEMENTS.iter().any(|(key, placement)| {
                ui_state
                    .domain(key)
                    .and_then(|v| v.get("placement"))
                    .and_then(serde_json::Value::as_str)
                    == Some(*placement)
            });
        let owner = ui_state.owner.id;
        let settings_slot = (!dedicated_plugin_route)
            .then(|| {
                native_slots::settings::Page::capture(state, &route, owner)
            })
            .flatten();
        let setup_provider_slot =
            native_slots::setup::SetupProviderSlot::capture(
                state, &route, owner,
            );
        Self {
            plugin_details_settings,
            search,
            selected_run_id,
            transcript_position,
            settings_slot,
            setup_provider_slot,
            models,
            issue_editor,
            composer: crate::composer::Slot::capture(state),
            team_chat_slot,
            team_composer_slot,
            app_chat_slot,
            app_composer_slot,
            inspector_slot,
            phones_pairing_slot,
            transcript,
            client_surfaces,
            viewport: heiko_ui_client::bridge::ViewportState {
                width: viewport.0,
                height: viewport.1,
                compact,
            },
            ui_state,
        }
    }

    pub(super) fn mounts(
        &self,
        slot_mounts: &mut SliceMounts,
    ) -> BTreeMap<String, MountId> {
        let mut mounts = BTreeMap::new();
        let mut mount = |slot: &'static str| {
            mounts.insert(slot.into(), slot_mounts.native.mount_for(slot));
        };
        for &(key, slot) in STATE_KEY_SLOTS {
            if self.ui_state.contains_key(key) {
                mount(slot);
            }
        }
        for &(key, flag, slot) in STATE_FLAG_SLOTS {
            if self
                .ui_state
                .get(key)
                .and_then(|v| v.get(flag))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
            {
                mount(slot);
            }
        }
        if self.selected_run_id.is_some()
            && self.ui_state.contains_key("run_chrome")
        {
            mount(native_slots::widgets::RUN_BANNERS_SLOT);
        }
        for (needed, slot) in [
            (self.settings_slot.is_some(), native_slots::settings::SLOT),
            (
                self.models.accounts.is_some(),
                ui_state::models::models_page::ACCOUNTS,
            ),
            (
                self.setup_provider_slot.is_some(),
                native_slots::setup::SLOT,
            ),
            (
                self.plugin_details_settings.is_some(),
                native_slots::plugin_details::PLUGIN_DETAILS_SETTINGS_SLOT,
            ),
            (
                self.team_chat_slot.is_some(),
                native_slots::inbox::TEAM_CHAT_BODY,
            ),
            (
                self.team_composer_slot.is_some(),
                native_slots::inbox::TEAM_CHAT_COMPOSER,
            ),
            (self.app_chat_slot.is_some(), native_slots::app_chat::BODY),
            (
                self.app_composer_slot.is_some(),
                native_slots::app_chat::COMPOSER,
            ),
            (self.composer.is_some(), crate::composer::SLOT),
            (
                self.inspector_slot.is_some(),
                native_slots::inspector::PANEL_SLOT,
            ),
            (
                self.phones_pairing_slot.is_some(),
                native_slots::phones_management::PAIRING_SLOT,
            ),
        ] {
            if needed {
                mount(slot);
            }
        }
        slot_mounts.collect_dynamic_mounts(self, &mut mounts);
        mounts
    }

    pub(super) fn window_props(&self) -> heiko_ui_client::bridge::Window<'_> {
        heiko_ui_client::bridge::Window {
            viewport: self.viewport,
            state: std::borrow::Cow::Borrowed(&self.ui_state),
        }
    }

    #[cfg(test)]
    pub(super) fn props(&self) -> serde_json::Value {
        serde_json::to_value(self.window_props())
            .expect("typed window props serialize")
    }
}

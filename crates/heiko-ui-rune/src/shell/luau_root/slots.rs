//! Native Rune slot dispatch for mounted Luau root child slots.

use rune::El;

use super::{
    Live,
    agent_keys,
    issue_editor,
    live::ScopedMountKey,
    native_slots,
    ui_state,
};
use crate::{RuneShellState, shell::ContentFrame};

impl Live {
    pub(super) fn draw_native_slot(
        &self,
        slot: &str,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        child_frame: &ContentFrame<'_>,
    ) -> Option<El> {
        let input = self.input.as_ref();
        macro_rules! draw_input_slot {
            ($($pat:path => $field:ident . $method:ident ($($arg:expr),* $(,)?)),* $(,)?) => {
                match slot {
                    $($pat => input?.$field.as_ref()?.$method($($arg),*),)*
                    _ => None,
                }
            };
        }
        match slot {
            issue_editor::TITLE | issue_editor::DESCRIPTION => Some(
                input?.issue_editor.as_ref()?.draw(slot, state, frame.theme),
            ),
            native_slots::review_draft::TITLE
            | native_slots::review_draft::BODY => {
                native_slots::review_draft::draw(slot, state, frame.theme)
            }
            native_slots::widgets::SIDEBAR_BRAND_SLOT => Some(
                crate::shell::sidebar_brand(frame.titlebar_inset, frame.theme),
            ),
            crate::composer::SLOT => Some(input?.composer.as_ref()?.draw(
                state,
                frame.layout,
                frame.theme,
                self.installation,
            )),
            ui_state::models::decide_settings::SLOT => {
                native_slots::models::draw_decide_key_entry(
                    state,
                    child_frame,
                    &state.secret_entries.decide,
                )
            }
            ui_state::models::connect::ENTRY_SLOT => {
                native_slots::models::draw_provider_key_entry(
                    state,
                    child_frame,
                    &state.secret_entries.provider,
                )
            }
            ui_state::models::connect::SEARCH_SLOT => {
                Some(native_slots::setup::provider_search(state, frame.theme))
            }
            agent_keys::SLOT => agent_keys::draw(
                state,
                child_frame,
                &state.secret_entries.agent_keys,
            ),
            native_slots::widgets::ISSUE_TRIAGE_REASON_SLOT => {
                let heiko_ui_state::route::Route::Issue { issue: id } =
                    state.route()
                else {
                    return None;
                };
                let target = heiko_ui_client::bridge::command::IssueTarget {
                    owner: state.active_owner(),
                    id,
                };
                Some(native_slots::widgets::draw_issue_triage_reason_input(
                    state,
                    target,
                    input?
                        .ui_state
                        .get("issue_triage")?
                        .get("reason_input")?
                        .as_str()?
                        .to_owned(),
                    frame.theme,
                ))
            }
            native_slots::widgets::RUN_BANNERS_SLOT => {
                native_slots::widgets::draw_run_banners(
                    state,
                    input?.selected_run_id.as_ref()?,
                    frame.layout,
                )
            }
            ui_state::models::models_page::ACCOUNTS => {
                Some(native_slots::models::draw_accounts(
                    input?.models.accounts.as_ref()?,
                    state,
                    child_frame,
                    &self.model_accounts,
                ))
            }
            native_slots::widgets::PAIR_FLOW_CONTROLS_SLOT => {
                native_slots::pairing::draw_pair_flow(state, child_frame)
            }
            native_slots::widgets::SETUP_REPOS_FILTER_SLOT => {
                Some(native_slots::setup::setup_repo_filter(state, frame.theme))
            }
            ui_state::models::openrouter_account::SIGNIN_SLOT => {
                native_slots::models::draw_oauth_signin_slot(
                    input?.models.openrouter.as_ref()?,
                    state,
                    child_frame,
                    &state.oauth_signins.openrouter,
                )
            }
            ui_state::models::google_account::SIGNIN_SLOT => {
                native_slots::models::draw_oauth_signin_slot(
                    input?.models.google.as_ref()?,
                    state,
                    child_frame,
                    &state.oauth_signins.google,
                )
            }
            ui_state::models::chatgpt_account::SIGNIN_SLOT => {
                native_slots::models::draw_oauth_signin_slot(
                    input?.models.chatgpt.as_ref()?,
                    state,
                    child_frame,
                    &state.oauth_signins.chatgpt,
                )
            }
            native_slots::inbox::TEAM_CHAT_COMPOSER => {
                Some(input?.team_composer_slot.as_ref()?.draw(
                    state,
                    child_frame.layout,
                    child_frame.theme,
                ))
            }
            native_slots::app_chat::BODY => {
                Some(input?.app_chat_slot.as_ref()?.draw(state, child_frame))
            }
            native_slots::app_chat::COMPOSER => {
                Some(input?.app_composer_slot.as_ref()?.draw(
                    state,
                    child_frame.layout,
                    child_frame.theme,
                ))
            }
            _ => draw_input_slot!(
                native_slots::inspector::PANEL_SLOT => inspector_slot.draw_panel(
                    state,
                    child_frame,
                    self.scoped_mounts.iter().find_map(|(k, m)| matches!(k, ScopedMountKey::InspectorPanel(_)).then_some(m))?,
                ),
                native_slots::setup::SLOT => setup_provider_slot.draw(state, child_frame, self.scoped_mounts.get(&ScopedMountKey::SetupProvider)?),
                native_slots::phones_management::PAIRING_SLOT => phones_pairing_slot.draw(state, child_frame),
                native_slots::plugin_details::PLUGIN_DETAILS_SETTINGS_SLOT => plugin_details_settings.draw(state, child_frame, self.scoped_mounts.get(&ScopedMountKey::PluginDetailsSettings)?),
                native_slots::inbox::TEAM_CHAT_BODY => team_chat_slot.draw(state, child_frame),
                native_slots::settings::SLOT => settings_slot.draw(state, child_frame, self.scoped_mounts.get(&ScopedMountKey::Settings)?),
            ),
        }
    }
}

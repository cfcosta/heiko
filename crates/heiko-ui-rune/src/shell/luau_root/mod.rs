//! Connects a local Luau root to the native frame and navigation reducer.

use std::sync::Arc;

use heiko_ui_client_luau::root::Root;
use heiko_ui_plugin::client_surface::canonical_digest;
use rune::El;
use ui_state::run::TranscriptPosition;

use super::{
    ContentFrame,
    root::{ActiveRoot, Prepared},
};
use crate::RuneShellState;

mod activation;
pub(crate) mod agent_keys;
pub(crate) mod client_surfaces;
mod input;
pub(crate) mod issue_editor;
mod live;
mod mounts;
mod native_slots;
pub(crate) mod oauth_adapter;
mod overlays;
mod plugin_helpers;
mod render;
mod scoped_plugin;
pub(crate) mod secret_slot;
mod slot_mounts;
mod slots;
pub(crate) mod tracker;
pub(crate) mod ui_dispatch;
pub(crate) mod ui_state;

#[cfg(test)]
mod tests;

use input::Input;
pub(crate) use live::Live;
use live::ScopedMountKey;
pub(crate) use native_slots::app_chat::app_on_show;
pub(crate) use plugin_helpers::{
    in_app_chat,
    plugin_scope_denied,
    read_overview,
};
pub(crate) use scoped_plugin::Scope as ScreenScope;

pub(crate) const MAX_LABEL_BYTES: usize = 256;

pub(crate) fn display_capped(text: &str, limit: usize) -> String {
    let mut text: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect();
    text.truncate(text.floor_char_boundary(limit));
    text
}

const PHONE_DRAWER: &str = "phone-drawer";

fn phone_layout(state: &RuneShellState) -> bool {
    state.phone_preview()
        || crate::ShellLayout::from_width(state.window_size.0).is_phone()
}

fn ui_state_usize(
    input: Option<&Input>,
    key: &str,
    field: &str,
) -> Option<usize> {
    input?
        .ui_state
        .domain(key)?
        .get(field)?
        .as_u64()
        .map(|n| n as usize)
}

pub(super) fn bind_window_paste(state: &RuneShellState, root: El) -> El {
    if let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    {
        let live = live.lock().expect("client root");
        if live.has_native_slot(crate::composer::SLOT)
            && let Some(slot) = live
                .input
                .as_ref()
                .and_then(|input| input.composer.as_ref())
        {
            return slot.bind_paste(live.installation, root);
        }
    }
    root
}

pub(super) fn dismiss_phone_back(state: &mut RuneShellState) -> bool {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    else {
        return false;
    };
    let live = Arc::clone(live);
    let mut live = live.lock().expect("client root");
    if live.overlays.top().is_none() {
        return false;
    }
    if live.activation_allowed(state) {
        live.close_top();
    }
    true
}

const SCOPED_FETCH_PREFIXES: &[&str] = &[
    native_slots::settings::FETCH_PREFIX,
    native_slots::setup::FETCH_PREFIX,
    ui_state::models::models_page::FETCH_PREFIX,
    native_slots::inspector::FETCH_PREFIX,
    native_slots::widgets::COMPOSER_CONTEXT_FETCH_PREFIX,
    native_slots::transcript_text::FETCH_PREFIX,
    native_slots::transcript_tools::FETCH_PREFIX,
    native_slots::plugin_details::PLUGIN_DETAILS_FETCH_PREFIX,
];

pub(crate) fn accepts_scoped_plugin_fetch(
    state: &RuneShellState,
    plugin: &str,
    key: &str,
) -> bool {
    if !SCOPED_FETCH_PREFIXES
        .iter()
        .any(|prefix| key.starts_with(prefix))
    {
        return true;
    }
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    else {
        return false;
    };
    live.try_lock().ok().is_some_and(|live| {
        live.scoped_mounts
            .values()
            .chain(live.model_accounts.values())
            .any(|mounted| mounted.accepts(state, plugin, key))
            || live.mounts.transcript_text.accepts(state, plugin, key)
            || live.mounts.transcript_tools.accepts(state, plugin, key)
    })
}

pub(crate) fn accepts_setup_reply(
    state: &RuneShellState,
    plugin: &str,
    scope: &str,
) -> bool {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    else {
        return false;
    };
    live.try_lock().ok().is_some_and(|live| {
        live.scoped_mounts
            .get(&ScopedMountKey::SetupProvider)
            .is_some_and(|mounted| {
                mounted.accepts_setup_reply(state, plugin, scope)
            })
    })
}

pub(crate) fn is_setup_input(key: &str) -> bool {
    key.starts_with(native_slots::setup::FETCH_PREFIX)
}

pub(super) fn suspend_overlays(state: &RuneShellState) {
    if let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    {
        let mut live = live.lock().expect("client root");
        live.suspend_overlays();
        live.clear_ephemeral_plugins();
        live.mounts.clear_ephemeral();
    }
}

pub(crate) fn reconcile_account_slices(state: &mut RuneShellState) {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    else {
        return;
    };
    let live = Arc::clone(live);
    if let Ok(_guard) = live.try_lock() {
        sync_account_trackers(state);
    }
}

fn sync_account_trackers(state: &mut RuneShellState) {
    oauth_adapter::OAuthTrackers::sync_all(state);
    secret_slot::SecretEntries::reconcile_all(state);
}

pub(super) fn prepare(
    state: &RuneShellState,
    root: Root,
    installation: u64,
) -> Result<Prepared, String> {
    let mut live = Live::new(root, installation);
    let input = Input::capture(
        heiko_ui_state::plugins::registry(),
        state,
        state.window_size,
        false,
        TranscriptPosition::Tail,
    );
    live.refresh(state, input)?;
    Ok(live.into_prepared())
}

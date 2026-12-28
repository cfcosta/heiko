//! Direct Luau bridge state projection for Models, Accounts, Decide, and
//! Agent Keys screens.

use std::sync::Mutex;

use serde_json::{Map, Value};

use super::insert_view;
use crate::{
    RuneShellState,
    shell::luau_root::oauth_adapter::{
        OAuthProvider,
        ProviderIndex,
        ProviderTracker,
    },
};

pub(crate) mod agent_keys;
pub(crate) mod decide_settings;
pub(crate) mod models_page;

macro_rules! oauth_provider_module {
    ($mod_name:ident, $marker:ident, $config:ident) => {
        pub(crate) mod $mod_name {
            use crate::shell::luau_root::oauth_adapter::{
                ProviderIndex,
                ProviderTracker,
                $config,
                $marker,
            };

            pub(crate) const SIGNIN_SLOT: &str = $config.signin_slot;
            pub(crate) type Tracker = ProviderTracker<$marker>;
            pub(crate) type Index = ProviderIndex<$marker>;
        }
    };
}

oauth_provider_module!(openrouter_account, OpenRouter, OPENROUTER_CONFIG);
oauth_provider_module!(google_account, Google, GOOGLE_CONFIG);
oauth_provider_module!(chatgpt_account, ChatGpt, CHATGPT_CONFIG);

fn populate_oauth<P: OAuthProvider>(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    tracker_arc: &Mutex<ProviderTracker<P>>,
    key: &str,
) {
    let mut tracker = tracker_arc.lock().expect("oauth signin tracker");
    let first = ProviderIndex::<P>::capture(state, &tracker);
    tracker.sync_without_clearing(first.as_ref());
    if let Some(index) = ProviderIndex::<P>::capture(state, &tracker) {
        insert_view(map, key, index.view);
    }
}

/// Populates `window.state` entries for the Models, Accounts, Decide, and
/// Agent Keys screens.
pub(super) fn populate(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    owner: heiko_ui_plugin::OwnerId,
) {
    let route = state.with_workspace(|ws| ws.route().clone());
    let accounts = models_page::Accounts::capture(state, &route, owner)
        .map_or(0, |accounts| accounts.count());

    let phone = super::super::phone_layout(state);
    if let Some(view) = state.with_workspace(|ws| {
        models_page::Index::capture(
            ws,
            accounts,
            phone,
            state.open_model_selector.as_deref(),
        )
        .map(|index| index.full_view(state.models_page_error))
    }) {
        insert_view(map, "models_page", view);
    }
    if models_page::Screen::of(&route, phone)
        == Some(models_page::Screen::Accounts)
    {
        let view = state.with_workspace(|ws| {
            models_page::AccountsView::capture(
                ws,
                accounts,
                state.open_model_selector.as_deref(),
            )
        });
        insert_view(map, "model_accounts", view);
    }

    populate_oauth(map, state, &state.openrouter_signin, "openrouter_account");
    populate_oauth(map, state, &state.google_signin, "google_account");
    populate_oauth(map, state, &state.chatgpt_signin, "chatgpt_account");

    if let Some(index) = state.with_workspace(|ws| {
        decide_settings::Index::capture(
            state,
            ws,
            Some(&state.decide_key_entry),
        )
    }) {
        insert_view(map, "decide_settings", index.view);
    }

    if let Some(index) = state.with_workspace(|ws| {
        agent_keys::Index::capture(state, ws, Some(&state.agent_keys_entry))
    }) {
        insert_view(map, "agent_keys", index.view);
    }
}

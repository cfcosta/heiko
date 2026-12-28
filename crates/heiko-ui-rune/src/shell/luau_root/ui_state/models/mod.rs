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

#[derive(PartialEq)]
pub(crate) struct Panels {
    pub accounts: Option<models_page::Accounts>,
    pub openrouter: Option<openrouter_account::Index>,
    pub google: Option<google_account::Index>,
    pub chatgpt: Option<chatgpt_account::Index>,
}

fn populate_oauth<P: OAuthProvider>(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    tracker: &Mutex<ProviderTracker<P>>,
    key: &str,
) -> Option<ProviderIndex<P>> {
    let mut tracker = tracker.lock().expect("oauth signin tracker");
    let before = tracker.inner.clone();
    let mut index = ProviderIndex::<P>::capture(state, &tracker);
    tracker.sync_without_clearing(index.as_ref());
    if tracker.inner != before {
        index = ProviderIndex::<P>::capture(state, &tracker);
    }
    let index = index?;
    insert_view(map, key, &index.view);
    Some(index)
}

/// Use the same account anchors and attempts for the visible controls and
/// their native input slots.
pub(super) fn populate(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    owner: heiko_ui_plugin::OwnerId,
) -> Panels {
    let route = state.route();
    let account_rows = models_page::Accounts::capture(state, &route, owner);
    let accounts = account_rows
        .as_ref()
        .map_or(0, models_page::Accounts::count);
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

    if let Some(index) = state.with_workspace(|ws| {
        decide_settings::Index::capture(
            state,
            ws,
            Some(&state.decide_key_entry),
        )
    }) {
        insert_view(map, "decide_settings", index.view);
    }
    Panels {
        accounts: account_rows,
        openrouter: populate_oauth(
            map,
            state,
            &state.openrouter_signin,
            "openrouter_account",
        ),
        google: populate_oauth(
            map,
            state,
            &state.google_signin,
            "google_account",
        ),
        chatgpt: populate_oauth(
            map,
            state,
            &state.chatgpt_signin,
            "chatgpt_account",
        ),
    }
}

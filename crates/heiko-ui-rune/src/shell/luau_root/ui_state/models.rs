//! Direct Luau bridge state projection for Models, Accounts, Decide, and
//! Agent Keys screens.

use heiko_ui_state::client_navigation::NavigationSnapshot;
use serde_json::{Map, Value};

use super::super::{
    agent_keys,
    chatgpt_account,
    decide_settings,
    google_account,
    models_page,
    openrouter_account,
};
use crate::RuneShellState;

/// Populates `window.state` entries for the Models, Accounts, Decide, and
/// Agent Keys screens.
pub(super) fn populate(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    navigation: &NavigationSnapshot,
) {
    let project = navigation.project.as_deref();
    let route = state.with_workspace(|ws| ws.route().clone());

    let has_accounts =
        models_page::Accounts::capture(state, &route, project).is_some();
    if let Some(view) = state.with_workspace(|ws| {
        models_page::Index::capture(ws, has_accounts)
            .map(|index| index.full_view(state.models_page_error))
    }) {
        map.insert(
            "models_page".into(),
            serde_json::to_value(view).expect("ui_state models_page"),
        );
    }

    {
        let tracker = state
            .openrouter_signin
            .lock()
            .expect("openrouter signin tracker");
        if let Some(index) = openrouter_account::Index::capture(state, &tracker)
        {
            map.insert(
                "openrouter_account".into(),
                serde_json::to_value(index.view)
                    .expect("ui_state openrouter_account"),
            );
        }
    }

    {
        let tracker =
            state.google_signin.lock().expect("google signin tracker");
        if let Some(index) = google_account::Index::capture(state, &tracker) {
            map.insert(
                "google_account".into(),
                serde_json::to_value(index.view)
                    .expect("ui_state google_account"),
            );
        }
    }

    {
        let tracker =
            state.chatgpt_signin.lock().expect("chatgpt signin tracker");
        if let Some(index) = chatgpt_account::Index::capture(state, &tracker) {
            map.insert(
                "chatgpt_account".into(),
                serde_json::to_value(index.view)
                    .expect("ui_state chatgpt_account"),
            );
        }
    }

    if let Some(index) = state.with_workspace(|ws| {
        decide_settings::Index::capture(
            state,
            ws,
            Some(&state.decide_key_entry),
        )
    }) {
        map.insert(
            "decide_settings".into(),
            serde_json::to_value(index.view).expect("ui_state decide_settings"),
        );
    }

    if let Some(index) = state.with_workspace(|ws| {
        agent_keys::Index::capture(state, ws, Some(&state.agent_keys_entry))
    }) {
        map.insert(
            "agent_keys".into(),
            serde_json::to_value(index.view).expect("ui_state agent_keys"),
        );
    }
}

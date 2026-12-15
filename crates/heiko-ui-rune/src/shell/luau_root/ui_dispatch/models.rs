//! Direct Luau dispatch handler for Models, Accounts, Decide, and Agent Keys
//! screens.

use std::{collections::BTreeMap, sync::Arc};

use heiko_ui_state::{route::Route, workspace::WorkspaceEvent};
use rune::Tx;
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::{
    oauth_adapter,
    plugin_helpers::emit_plugin_act,
    ui_state::models::{
        agent_keys::{
            self,
            KEYS_SECTION,
            OVERVIEW_PAGE,
            PLUGIN_NAME as AGENT_KEYS_PLUGIN,
            Placement as AgentKeysPlacement,
            SECTION_KEY,
        },
        chatgpt_account::{
            self,
            AccountState as ChatGptAccountState,
            Placement as ChatGptPlacement,
        },
        decide_settings::{
            self,
            KEY_PAGE as DECIDE_KEY_PAGE,
            KeyStatus as DecideKeyStatus,
            PLUGIN_NAME as DECIDE_PLUGIN,
            Placement as DecidePlacement,
        },
        google_account::{self, Placement as GooglePlacement},
        models_page,
        openrouter_account::{self, Placement as OpenRouterPlacement},
    },
};
use crate::{RuneShellState, plugins::plugin_setup_meta};

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ModelsDispatchEvent {
    ModelsSelect {
        row: String,
    },
    ModelsRefresh,
    OpenrouterSignIn,
    OpenrouterCancel {
        attempt: u64,
    },
    OpenrouterSwitch {
        id: String,
    },
    OpenrouterSignOut,
    GoogleSignIn {
        force_consent: bool,
    },
    GoogleCancel {
        attempt: u64,
    },
    GoogleSwitch {
        id: String,
    },
    GoogleSignOut,
    ChatgptSignIn {
        #[serde(default)]
        account: Option<String>,
        consent: bool,
    },
    ChatgptCancel {
        attempt: u64,
    },
    ChatgptSwitch {
        id: String,
    },
    ChatgptSignOut,
    ChatgptContinue,
    DecideOpenKeyPage,
    DecideRequestEntry,
    DecideForget,
    AgentKeysOpenFull {
        project_id: String,
    },
    AgentKeysBack,
    AgentKeysBeginSet {
        agent: String,
        #[serde(default)]
        name: Option<String>,
    },
    AgentKeysCancelEntry,
    AgentKeysRequestRemove {
        agent: String,
        name: String,
    },
}

/// Handles Models, Accounts, Decide, and Agent Keys dispatch payloads directly
/// against live [`RuneShellState`].
pub(super) fn try_apply(
    state: &mut RuneShellState,
    _tx: Option<&mut Tx>,
    value: &Value,
) -> bool {
    let Ok(event) =
        serde_json::from_value::<ModelsDispatchEvent>(value.clone())
    else {
        return false;
    };
    match event {
        ModelsDispatchEvent::ModelsSelect { row } => {
            if let Some(index) = state
                .with_workspace(|ws| models_page::Index::capture(ws, false))
            {
                index.select_row(state, &row);
            }
        }
        ModelsDispatchEvent::ModelsRefresh => {
            if state.with_workspace(|ws| ws.route() == &Route::Models) {
                state
                    .pending_workspace_events
                    .push(WorkspaceEvent::RefreshModels);
            }
        }
        ModelsDispatchEvent::OpenrouterSignIn => {
            if !openrouter_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.openrouter_signin);
            let mut tracker =
                tracker_arc.lock().expect("openrouter signin tracker");
            if let Some(index) =
                openrouter_account::Index::capture(state, &tracker)
                && index.view.can_sign_in
            {
                tracker.on_sign_in(state);
                openrouter_account::ADAPTER
                    .emit_plugin_act(state, json!({ "do": "sign_in" }));
            }
        }
        ModelsDispatchEvent::OpenrouterCancel { attempt } => {
            if !openrouter_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.openrouter_signin);
            let tracker =
                tracker_arc.lock().expect("openrouter signin tracker");
            if let Some(index) =
                openrouter_account::Index::capture(state, &tracker)
                && index.view.can_cancel
                && index.view.attempt == attempt
            {
                let mut guard = tracker.lock();
                oauth_adapter::emit_cancel(
                    &openrouter_account::CONFIG,
                    state,
                    &mut guard,
                    attempt,
                    index.waiting_digest,
                );
            }
        }
        ModelsDispatchEvent::OpenrouterSwitch { id } => {
            if !openrouter_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.openrouter_signin);
            let tracker =
                tracker_arc.lock().expect("openrouter signin tracker");
            if let Some(index) =
                openrouter_account::Index::capture(state, &tracker)
                && index
                    .view
                    .accounts
                    .iter()
                    .any(|row| row.id == id && row.signed_in && !row.active)
            {
                oauth_adapter::emit_switch(
                    &openrouter_account::CONFIG,
                    state,
                    &index.account_ids,
                    &id,
                );
            }
        }
        ModelsDispatchEvent::OpenrouterSignOut => {
            if !openrouter_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.openrouter_signin);
            let tracker =
                tracker_arc.lock().expect("openrouter signin tracker");
            if let Some(index) =
                openrouter_account::Index::capture(state, &tracker)
                && index.view.placement == OpenRouterPlacement::Models
                && index.view.can_sign_out
            {
                oauth_adapter::emit_sign_out(
                    &openrouter_account::CONFIG,
                    state,
                );
            }
        }
        ModelsDispatchEvent::GoogleSignIn { force_consent } => {
            if !google_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.google_signin);
            let mut tracker =
                tracker_arc.lock().expect("google signin tracker");
            if let Some(index) = google_account::Index::capture(state, &tracker)
            {
                let allowed = if force_consent {
                    index.view.can_retry_force_consent
                } else {
                    index.view.can_sign_in
                };
                if allowed {
                    tracker.on_sign_in(state);
                    google_account::ADAPTER.emit_plugin_act(
                        state,
                        json!({
                            "do": "sign_in",
                            "force_consent": force_consent,
                        }),
                    );
                }
            }
        }
        ModelsDispatchEvent::GoogleCancel { attempt } => {
            if !google_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.google_signin);
            let tracker = tracker_arc.lock().expect("google signin tracker");
            if let Some(index) = google_account::Index::capture(state, &tracker)
                && index.view.can_cancel
                && index.view.attempt == attempt
            {
                let mut guard = tracker.lock();
                oauth_adapter::emit_cancel(
                    &google_account::CONFIG,
                    state,
                    &mut guard,
                    attempt,
                    index.waiting_digest,
                );
            }
        }
        ModelsDispatchEvent::GoogleSwitch { id } => {
            if !google_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.google_signin);
            let tracker = tracker_arc.lock().expect("google signin tracker");
            if let Some(index) = google_account::Index::capture(state, &tracker)
                && index
                    .view
                    .accounts
                    .iter()
                    .any(|row| row.id == id && row.signed_in && !row.active)
            {
                oauth_adapter::emit_switch(
                    &google_account::CONFIG,
                    state,
                    &index.account_ids,
                    &id,
                );
            }
        }
        ModelsDispatchEvent::GoogleSignOut => {
            if !google_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.google_signin);
            let tracker = tracker_arc.lock().expect("google signin tracker");
            if let Some(index) = google_account::Index::capture(state, &tracker)
                && index.view.placement == GooglePlacement::Models
                && index.view.can_sign_out
            {
                oauth_adapter::emit_sign_out(&google_account::CONFIG, state);
            }
        }
        ModelsDispatchEvent::ChatgptSignIn { account, consent } => {
            if !chatgpt_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.chatgpt_signin);
            let mut tracker =
                tracker_arc.lock().expect("chatgpt signin tracker");
            if let Some(index) =
                chatgpt_account::Index::capture(state, &tracker)
            {
                let allowed = if consent {
                    match &account {
                        Some(id) => index.view.accounts.iter().any(|row| {
                            &row.id == id
                                && row.state
                                    == ChatGptAccountState::PlanDisabled
                        }),
                        None => index.view.can_enable_plan_use,
                    }
                } else {
                    index.view.can_sign_in || index.view.can_reauth
                };
                if !allowed {
                    return true;
                }
                let raw_account = match account {
                    Some(id) => {
                        let Some(raw_id) = index.account_ids.get(&id) else {
                            return true;
                        };
                        Some(raw_id.clone())
                    }
                    None => None,
                };
                tracker.on_sign_in(state, index.active_account_key);
                chatgpt_account::ADAPTER.emit_plugin_act(
                    state,
                    json!({
                        "do": "sign_in",
                        "account": raw_account,
                        "consent": consent,
                    }),
                );
            }
        }
        ModelsDispatchEvent::ChatgptCancel { attempt } => {
            if !chatgpt_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.chatgpt_signin);
            let tracker = tracker_arc.lock().expect("chatgpt signin tracker");
            if let Some(index) =
                chatgpt_account::Index::capture(state, &tracker)
                && index.view.can_cancel
                && index.view.attempt == attempt
            {
                let mut guard = tracker.lock();
                oauth_adapter::emit_cancel(
                    &chatgpt_account::CONFIG,
                    state,
                    &mut guard,
                    attempt,
                    index.waiting_digest,
                );
            }
        }
        ModelsDispatchEvent::ChatgptSwitch { id } => {
            if !chatgpt_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.chatgpt_signin);
            let mut tracker =
                tracker_arc.lock().expect("chatgpt signin tracker");
            if let Some(index) =
                chatgpt_account::Index::capture(state, &tracker)
                && index
                    .view
                    .accounts
                    .iter()
                    .any(|row| row.id == id && !row.active)
                && let Some(raw_id) = index.account_ids.get(&id)
            {
                tracker.on_switch(state, Some(id), index.waiting_digest);
                chatgpt_account::ADAPTER.emit_plugin_act(
                    state,
                    json!({ "do": "switch", "account": raw_id }),
                );
            }
        }
        ModelsDispatchEvent::ChatgptSignOut => {
            if !chatgpt_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.chatgpt_signin);
            let mut tracker =
                tracker_arc.lock().expect("chatgpt signin tracker");
            if let Some(index) =
                chatgpt_account::Index::capture(state, &tracker)
                && index.view.placement == ChatGptPlacement::Models
                && index.view.can_sign_out
            {
                tracker.on_sign_out(state, index.waiting_digest);
                chatgpt_account::ADAPTER
                    .emit_plugin_act(state, json!({ "do": "sign_out" }));
            }
        }
        ModelsDispatchEvent::ChatgptContinue => {
            if !chatgpt_account::computer_local(state) {
                return true;
            }
            let tracker_arc = Arc::clone(&state.chatgpt_signin);
            let mut tracker =
                tracker_arc.lock().expect("chatgpt signin tracker");
            if let Some(index) =
                chatgpt_account::Index::capture(state, &tracker)
                && index.view.placement == ChatGptPlacement::Setup
                && index.view.can_continue
            {
                tracker.on_leave(state);
                let steps = plugin_setup_meta(state);
                state.update_workspace(|ws| {
                    let events = ws.plugin_setup_step_done(
                        chatgpt_account::PLUGIN,
                        &steps,
                    );
                    ((), events)
                });
            }
        }
        ModelsDispatchEvent::DecideOpenKeyPage => {
            let entry_arc = Arc::clone(&state.decide_key_entry);
            let Some(index) = state.with_workspace(|ws| {
                decide_settings::Index::capture(state, ws, Some(&entry_arc))
            }) else {
                return true;
            };
            if index.view.placement == DecidePlacement::Models {
                entry_arc
                    .lock()
                    .expect("decide key entry state")
                    .clear(state);
                state.navigate_workspace(Route::Plugin {
                    plugin: DECIDE_PLUGIN.into(),
                    page: DECIDE_KEY_PAGE.into(),
                    params: BTreeMap::new(),
                });
            }
        }
        ModelsDispatchEvent::DecideRequestEntry => {
            let entry_arc = Arc::clone(&state.decide_key_entry);
            let Some(index) = state.with_workspace(|ws| {
                decide_settings::Index::capture(state, ws, Some(&entry_arc))
            }) else {
                return true;
            };
            if index.view.can_enter_key
                && index.view.status == DecideKeyStatus::Unconfigured
            {
                entry_arc
                    .lock()
                    .expect("decide key entry state")
                    .open(state, index.scope);
            }
        }
        ModelsDispatchEvent::DecideForget => {
            let entry_arc = Arc::clone(&state.decide_key_entry);
            let Some(index) = state.with_workspace(|ws| {
                decide_settings::Index::capture(state, ws, Some(&entry_arc))
            }) else {
                return true;
            };
            if index.view.can_forget
                && index.view.status == DecideKeyStatus::Configured
            {
                entry_arc
                    .lock()
                    .expect("decide key entry state")
                    .clear(state);
                emit_plugin_act(
                    state,
                    DECIDE_PLUGIN,
                    json!({ "do": "key", "key": Value::Null }),
                );
            }
        }
        ModelsDispatchEvent::AgentKeysOpenFull { project_id } => {
            let entry_arc = Arc::clone(&state.agent_keys_entry);
            let Some(index) = state.with_workspace(|ws| {
                agent_keys::Index::capture(state, ws, Some(&entry_arc))
            }) else {
                return true;
            };
            if index.view.placement == AgentKeysPlacement::InspectorPreview
                && !project_id.is_empty()
                && index.view.project_id == project_id
            {
                entry_arc
                    .lock()
                    .expect("agent keys entry state")
                    .clear(state);
                let mut params = BTreeMap::new();
                params.insert("project".to_owned(), project_id);
                params.insert(SECTION_KEY.to_owned(), KEYS_SECTION.to_owned());
                state.navigate_workspace(Route::Plugin {
                    plugin: AGENT_KEYS_PLUGIN.into(),
                    page: OVERVIEW_PAGE.into(),
                    params,
                });
            }
        }
        ModelsDispatchEvent::AgentKeysBack => {
            let entry_arc = Arc::clone(&state.agent_keys_entry);
            let Some(index) = state.with_workspace(|ws| {
                agent_keys::Index::capture(state, ws, Some(&entry_arc))
            }) else {
                return true;
            };
            if index.view.placement == AgentKeysPlacement::FullPage {
                entry_arc
                    .lock()
                    .expect("agent keys entry state")
                    .clear(state);
                state.navigate_workspace(Route::Plugin {
                    plugin: AGENT_KEYS_PLUGIN.into(),
                    page: OVERVIEW_PAGE.into(),
                    params: BTreeMap::new(),
                });
            }
        }
        ModelsDispatchEvent::AgentKeysBeginSet { agent, name } => {
            let entry_arc = Arc::clone(&state.agent_keys_entry);
            let Some(index) = state.with_workspace(|ws| {
                agent_keys::Index::capture(state, ws, Some(&entry_arc))
            }) else {
                return true;
            };
            if !index.view.can_manage
                || !index.scope.matches(state)
                || index.view.agent != agent
            {
                return true;
            }
            if let Some(ref target) = name
                && !index
                    .view
                    .secrets
                    .iter()
                    .any(|row| &row.name == target && !row.pending)
            {
                return true;
            }
            entry_arc.lock().expect("agent keys entry state").open(
                state,
                index.scope,
                agent_keys::KeyEntryMode::Set { fixed_name: name },
            );
        }
        ModelsDispatchEvent::AgentKeysCancelEntry => {
            let entry_arc = Arc::clone(&state.agent_keys_entry);
            entry_arc
                .lock()
                .expect("agent keys entry state")
                .clear(state);
        }
        ModelsDispatchEvent::AgentKeysRequestRemove { agent, name } => {
            let entry_arc = Arc::clone(&state.agent_keys_entry);
            let Some(index) = state.with_workspace(|ws| {
                agent_keys::Index::capture(state, ws, Some(&entry_arc))
            }) else {
                return true;
            };
            if !index.view.can_manage
                || !index.scope.matches(state)
                || index.view.agent != agent
            {
                return true;
            }
            if !index
                .view
                .secrets
                .iter()
                .any(|row| row.name == name && row.is_set && !row.pending)
            {
                return true;
            }
            entry_arc.lock().expect("agent keys entry state").open(
                state,
                index.scope,
                agent_keys::KeyEntryMode::ConfirmRemove { name },
            );
        }
    }
    true
}

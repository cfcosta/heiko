//! Direct Luau dispatch handler for Models, Accounts, Decide, and Agent Keys
//! screens.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_state::{route::Route, workspace::WorkspaceEvent};
use rune::Tx;
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::{
    oauth_adapter::{
        AccountState,
        ChatGpt,
        Google,
        OAuthProvider,
        OpenRouter,
        Placement,
        ProviderIndex,
        ProviderTracker,
    },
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
        decide_settings::{
            self,
            KEY_PAGE as DECIDE_KEY_PAGE,
            KeyStatus as DecideKeyStatus,
            PLUGIN_NAME as DECIDE_PLUGIN,
            Placement as DecidePlacement,
        },
        models_page,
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

fn with_oauth<P: OAuthProvider>(
    state: &mut RuneShellState,
    tracker_arc: Arc<Mutex<ProviderTracker<P>>>,
    f: impl FnOnce(&mut RuneShellState, &mut ProviderTracker<P>, ProviderIndex<P>),
) {
    if !P::CONFIG.computer_local(state) {
        return;
    }
    let mut tracker = tracker_arc.lock().expect("oauth signin tracker");
    if let Some(index) = ProviderIndex::<P>::capture(state, &tracker) {
        f(state, &mut tracker, index);
    }
}

fn dispatch_oauth_cancel<P: OAuthProvider>(
    state: &mut RuneShellState,
    tracker_arc: Arc<Mutex<ProviderTracker<P>>>,
    attempt: u64,
) {
    with_oauth(state, tracker_arc, |state, tracker, index| {
        if index.view.can_cancel && index.view.attempt == attempt {
            let mut guard = tracker.lock();
            P::CONFIG.emit_cancel(
                state,
                &mut guard,
                attempt,
                index.waiting_digest,
            );
        }
    });
}

fn dispatch_oauth_switch<P: OAuthProvider>(
    state: &mut RuneShellState,
    tracker_arc: Arc<Mutex<ProviderTracker<P>>>,
    id: String,
) {
    with_oauth(state, tracker_arc, |state, tracker, index| {
        let can_switch = index.view.accounts.iter().any(|row| {
            row.id == id && !row.active && row.signed_in.unwrap_or(true)
        });
        if !can_switch {
            return;
        }
        let Some(raw_id) = index.account_ids.get(&id).cloned() else {
            return;
        };
        if P::CONFIG.tracks_active_account {
            tracker.on_switch(state, Some(id), index.waiting_digest);
        }
        P::CONFIG.emit_plugin_act(
            state,
            json!({ "do": "switch", "account": raw_id }),
        );
    });
}

fn dispatch_oauth_sign_out<P: OAuthProvider>(
    state: &mut RuneShellState,
    tracker_arc: Arc<Mutex<ProviderTracker<P>>>,
) {
    with_oauth(state, tracker_arc, |state, tracker, index| {
        if index.view.placement != Placement::Models || !index.view.can_sign_out
        {
            return;
        }
        if P::CONFIG.tracks_active_account {
            tracker.on_sign_out(state, index.waiting_digest);
        } else {
            P::CONFIG.clear_paste(state);
        }
        P::CONFIG.emit_plugin_act(state, json!({ "do": "sign_out" }));
    });
}

fn with_decide(
    state: &mut RuneShellState,
    f: impl FnOnce(
        &mut RuneShellState,
        &Arc<Mutex<decide_settings::KeyEntryState>>,
        decide_settings::Index,
    ),
) {
    let entry_arc = Arc::clone(&state.decide_key_entry);
    if let Some(index) = state.with_workspace(|ws| {
        decide_settings::Index::capture(state, ws, Some(&entry_arc))
    }) {
        f(state, &entry_arc, index);
    }
}

fn with_agent_keys(
    state: &mut RuneShellState,
    f: impl FnOnce(
        &mut RuneShellState,
        &Arc<Mutex<agent_keys::KeyEntryState>>,
        agent_keys::Index,
    ),
) {
    let entry_arc = Arc::clone(&state.agent_keys_entry);
    if let Some(index) = state.with_workspace(|ws| {
        agent_keys::Index::capture(state, ws, Some(&entry_arc))
    }) {
        f(state, &entry_arc, index);
    }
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
            let tracker_arc = Arc::clone(&state.openrouter_signin);
            with_oauth::<OpenRouter>(
                state,
                tracker_arc,
                |state, tracker, index| {
                    if index.view.can_sign_in {
                        tracker.on_sign_in(state, None);
                        OpenRouter::CONFIG
                            .emit_plugin_act(state, json!({ "do": "sign_in" }));
                    }
                },
            );
        }
        ModelsDispatchEvent::OpenrouterCancel { attempt } => {
            let tracker_arc = Arc::clone(&state.openrouter_signin);
            dispatch_oauth_cancel(state, tracker_arc, attempt);
        }
        ModelsDispatchEvent::OpenrouterSwitch { id } => {
            let tracker_arc = Arc::clone(&state.openrouter_signin);
            dispatch_oauth_switch(state, tracker_arc, id);
        }
        ModelsDispatchEvent::OpenrouterSignOut => {
            let tracker_arc = Arc::clone(&state.openrouter_signin);
            dispatch_oauth_sign_out(state, tracker_arc);
        }
        ModelsDispatchEvent::GoogleSignIn { force_consent } => {
            let tracker_arc = Arc::clone(&state.google_signin);
            with_oauth::<Google>(
                state,
                tracker_arc,
                |state, tracker, index| {
                    let allowed = if force_consent {
                        index.view.can_retry_force_consent.unwrap_or(false)
                    } else {
                        index.view.can_sign_in
                    };
                    if allowed {
                        tracker.on_sign_in(state, None);
                        Google::CONFIG.emit_plugin_act(
                            state,
                            json!({
                                "do": "sign_in",
                                "force_consent": force_consent,
                            }),
                        );
                    }
                },
            );
        }
        ModelsDispatchEvent::GoogleCancel { attempt } => {
            let tracker_arc = Arc::clone(&state.google_signin);
            dispatch_oauth_cancel(state, tracker_arc, attempt);
        }
        ModelsDispatchEvent::GoogleSwitch { id } => {
            let tracker_arc = Arc::clone(&state.google_signin);
            dispatch_oauth_switch(state, tracker_arc, id);
        }
        ModelsDispatchEvent::GoogleSignOut => {
            let tracker_arc = Arc::clone(&state.google_signin);
            dispatch_oauth_sign_out(state, tracker_arc);
        }
        ModelsDispatchEvent::ChatgptSignIn { account, consent } => {
            let tracker_arc = Arc::clone(&state.chatgpt_signin);
            with_oauth::<ChatGpt>(
                state,
                tracker_arc,
                |state, tracker, index| {
                    let allowed = if consent {
                        match &account {
                            Some(id) => index.view.accounts.iter().any(|row| {
                                &row.id == id
                                    && row.state
                                        == Some(AccountState::PlanDisabled)
                            }),
                            None => {
                                index.view.can_enable_plan_use.unwrap_or(false)
                            }
                        }
                    } else {
                        index.view.can_sign_in
                            || index.view.can_reauth.unwrap_or(false)
                    };
                    if !allowed {
                        return;
                    }
                    let raw_account = match account {
                        Some(id) => {
                            let Some(raw_id) = index.account_ids.get(&id)
                            else {
                                return;
                            };
                            Some(raw_id.clone())
                        }
                        None => None,
                    };
                    tracker.on_sign_in(state, index.active_account_key);
                    ChatGpt::CONFIG.emit_plugin_act(
                        state,
                        json!({
                            "do": "sign_in",
                            "account": raw_account,
                            "consent": consent,
                        }),
                    );
                },
            );
        }
        ModelsDispatchEvent::ChatgptCancel { attempt } => {
            let tracker_arc = Arc::clone(&state.chatgpt_signin);
            dispatch_oauth_cancel(state, tracker_arc, attempt);
        }
        ModelsDispatchEvent::ChatgptSwitch { id } => {
            let tracker_arc = Arc::clone(&state.chatgpt_signin);
            dispatch_oauth_switch(state, tracker_arc, id);
        }
        ModelsDispatchEvent::ChatgptSignOut => {
            let tracker_arc = Arc::clone(&state.chatgpt_signin);
            dispatch_oauth_sign_out(state, tracker_arc);
        }
        ModelsDispatchEvent::ChatgptContinue => {
            let tracker_arc = Arc::clone(&state.chatgpt_signin);
            with_oauth::<ChatGpt>(
                state,
                tracker_arc,
                |state, tracker, index| {
                    if index.view.placement == Placement::Setup
                        && index.view.can_continue.unwrap_or(false)
                    {
                        tracker.on_leave(state);
                        let steps = plugin_setup_meta(state);
                        state.update_workspace(|ws| {
                            let events = ws.plugin_setup_step_done(
                                ChatGpt::CONFIG.plugin,
                                &steps,
                            );
                            ((), events)
                        });
                    }
                },
            );
        }
        ModelsDispatchEvent::DecideOpenKeyPage => {
            with_decide(state, |state, entry_arc, index| {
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
            });
        }
        ModelsDispatchEvent::DecideRequestEntry => {
            with_decide(state, |state, entry_arc, index| {
                if index.view.can_enter_key
                    && index.view.status == DecideKeyStatus::Unconfigured
                {
                    entry_arc
                        .lock()
                        .expect("decide key entry state")
                        .open(state, index.scope);
                }
            });
        }
        ModelsDispatchEvent::DecideForget => {
            with_decide(state, |state, entry_arc, index| {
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
            });
        }
        ModelsDispatchEvent::AgentKeysOpenFull { project_id } => {
            with_agent_keys(state, |state, entry_arc, index| {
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
                    params.insert(
                        SECTION_KEY.to_owned(),
                        KEYS_SECTION.to_owned(),
                    );
                    state.navigate_workspace(Route::Plugin {
                        plugin: AGENT_KEYS_PLUGIN.into(),
                        page: OVERVIEW_PAGE.into(),
                        params,
                    });
                }
            });
        }
        ModelsDispatchEvent::AgentKeysBack => {
            with_agent_keys(state, |state, entry_arc, index| {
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
            });
        }
        ModelsDispatchEvent::AgentKeysBeginSet { agent, name } => {
            with_agent_keys(state, |state, entry_arc, index| {
                if !index.view.can_manage
                    || !index.scope.matches(state)
                    || index.view.agent != agent
                {
                    return;
                }
                if let Some(ref target) = name
                    && !index
                        .view
                        .secrets
                        .iter()
                        .any(|row| &row.name == target && !row.pending)
                {
                    return;
                }
                entry_arc.lock().expect("agent keys entry state").open(
                    state,
                    index.scope,
                    agent_keys::KeyEntryMode::Set { fixed_name: name },
                );
            });
        }
        ModelsDispatchEvent::AgentKeysCancelEntry => {
            let entry_arc = Arc::clone(&state.agent_keys_entry);
            entry_arc
                .lock()
                .expect("agent keys entry state")
                .clear(state);
        }
        ModelsDispatchEvent::AgentKeysRequestRemove { agent, name } => {
            with_agent_keys(state, |state, entry_arc, index| {
                if !index.view.can_manage
                    || !index.scope.matches(state)
                    || index.view.agent != agent
                {
                    return;
                }
                if !index
                    .view
                    .secrets
                    .iter()
                    .any(|row| row.name == name && row.is_set && !row.pending)
                {
                    return;
                }
                entry_arc.lock().expect("agent keys entry state").open(
                    state,
                    index.scope,
                    agent_keys::KeyEntryMode::ConfirmRemove { name },
                );
            });
        }
    }
    true
}

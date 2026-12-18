//! Direct Luau dispatch handler for Models, Accounts, Decide, and Agent Keys
//! screens.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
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
    secret_slot::SecretScope,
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
    ModelsToggleSelector {
        target: String,
    },
    ModelsSetAppModel {
        choice: String,
        #[serde(default)]
        model: Option<String>,
    },
    ModelsSetPluginModel {
        plugin: String,
        choice: String,
        #[serde(default)]
        model: Option<String>,
    },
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

enum OAuthCommon {
    Cancel(u64),
    Switch(String),
    SignOut,
}

fn with_oauth<P: OAuthProvider>(
    state: &mut RuneShellState,
    tracker_of: impl Fn(&RuneShellState) -> &Arc<Mutex<ProviderTracker<P>>>,
    f: impl FnOnce(&mut RuneShellState, &mut ProviderTracker<P>, ProviderIndex<P>),
) {
    if !P::CONFIG.computer_local(state) {
        return;
    }
    let tracker_arc = Arc::clone(tracker_of(state));
    let mut tracker = tracker_arc.lock().expect("oauth signin tracker");
    if let Some(index) = ProviderIndex::<P>::capture(state, &tracker) {
        f(state, &mut tracker, index);
    }
}

fn dispatch_oauth_common<P: OAuthProvider>(
    state: &mut RuneShellState,
    tracker_of: impl Fn(&RuneShellState) -> &Arc<Mutex<ProviderTracker<P>>>,
    action: OAuthCommon,
) {
    with_oauth(state, tracker_of, |state, tracker, index| match action {
        OAuthCommon::Cancel(attempt) => {
            if index.view.can_cancel && index.view.attempt == attempt {
                tracker.emit_cancel(state, attempt, index.waiting_digest);
            }
        }
        OAuthCommon::Switch(id) => {
            let can_switch = index.view.accounts.iter().any(|row| {
                row.id == id && !row.active && row.signed_in.unwrap_or(true)
            });
            let Some(raw_id) = can_switch
                .then(|| index.account_ids.get(&id).cloned())
                .flatten()
            else {
                return;
            };
            if P::CONFIG.tracks_active_account {
                tracker.on_switch(state, Some(id), index.waiting_digest);
            }
            P::CONFIG.emit_plugin_act(
                state,
                json!({ "do": "switch", "account": raw_id }),
            );
        }
        OAuthCommon::SignOut => {
            if index.view.placement != Placement::Models
                || !index.view.can_sign_out
            {
                return;
            }
            if P::CONFIG.tracks_active_account {
                tracker.on_sign_out(state, index.waiting_digest);
            } else {
                P::CONFIG.clear_paste(state);
            }
            P::CONFIG.emit_plugin_act(state, json!({ "do": "sign_out" }));
        }
    });
}

fn with_entry<E, I>(
    state: &mut RuneShellState,
    entry_of: impl FnOnce(&RuneShellState) -> &Arc<Mutex<E>>,
    capture: impl FnOnce(
        &RuneShellState,
        &HeadlessWorkspace,
        Option<&Arc<Mutex<E>>>,
    ) -> Option<I>,
    f: impl FnOnce(&mut RuneShellState, &mut E, I),
) {
    let entry_arc = Arc::clone(entry_of(state));
    if let Some(index) =
        state.with_workspace(|ws| capture(state, ws, Some(&entry_arc)))
    {
        f(
            state,
            &mut entry_arc.lock().expect("key entry state"),
            index,
        );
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
    macro_rules! oauth_common {
        ($field:ident, $action:expr) => {
            dispatch_oauth_common(state, |s| &s.$field, $action)
        };
    }
    macro_rules! with_decide {
        ($body:expr) => {
            with_entry(
                state,
                |s| &s.decide_key_entry,
                decide_settings::Index::capture,
                $body,
            )
        };
    }
    macro_rules! with_agent_keys {
        ($body:expr) => {
            with_entry(
                state,
                |s| &s.agent_keys_entry,
                agent_keys::Index::capture,
                $body,
            )
        };
    }
    match event {
        ModelsDispatchEvent::ModelsSelect { row } => {
            if let Some(index) = state.with_workspace(|ws| {
                models_page::Index::capture(ws, false, None)
            }) {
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
        ModelsDispatchEvent::ModelsToggleSelector { target } => {
            state.toggle_model_selector(&target);
        }
        ModelsDispatchEvent::ModelsSetAppModel { choice, model } => {
            let parsed = match choice.as_str() {
                "auto" => Some(heiko_ui_state::models::AppModel::Auto),
                "off" => Some(heiko_ui_state::models::AppModel::Off),
                "model" => model
                    .filter(|id| !id.trim().is_empty())
                    .map(heiko_ui_state::models::AppModel::Model),
                _ => None,
            };
            if let Some(app_model) = parsed {
                state.request_app_model(app_model);
            }
        }
        ModelsDispatchEvent::ModelsSetPluginModel {
            plugin,
            choice,
            model,
        } => {
            let parsed = match choice.as_str() {
                "app_default" => {
                    Some(heiko_ui_state::models::PluginModelChoice::AppDefault)
                }
                "off" => Some(heiko_ui_state::models::PluginModelChoice::Off),
                "model" => model
                    .filter(|id| !id.trim().is_empty())
                    .map(heiko_ui_state::models::PluginModelChoice::Model),
                _ => None,
            };
            if !plugin.trim().is_empty()
                && let Some(plugin_model) = parsed
            {
                state.request_plugin_model(&plugin, plugin_model);
            }
        }
        ModelsDispatchEvent::OpenrouterSignIn => {
            with_oauth::<OpenRouter>(
                state,
                |s| &s.openrouter_signin,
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
            oauth_common!(openrouter_signin, OAuthCommon::Cancel(attempt));
        }
        ModelsDispatchEvent::OpenrouterSwitch { id } => {
            oauth_common!(openrouter_signin, OAuthCommon::Switch(id));
        }
        ModelsDispatchEvent::OpenrouterSignOut => {
            oauth_common!(openrouter_signin, OAuthCommon::SignOut);
        }
        ModelsDispatchEvent::GoogleCancel { attempt } => {
            oauth_common!(google_signin, OAuthCommon::Cancel(attempt));
        }
        ModelsDispatchEvent::GoogleSwitch { id } => {
            oauth_common!(google_signin, OAuthCommon::Switch(id));
        }
        ModelsDispatchEvent::GoogleSignOut => {
            oauth_common!(google_signin, OAuthCommon::SignOut);
        }
        ModelsDispatchEvent::ChatgptCancel { attempt } => {
            oauth_common!(chatgpt_signin, OAuthCommon::Cancel(attempt));
        }
        ModelsDispatchEvent::ChatgptSwitch { id } => {
            oauth_common!(chatgpt_signin, OAuthCommon::Switch(id));
        }
        ModelsDispatchEvent::ChatgptSignOut => {
            oauth_common!(chatgpt_signin, OAuthCommon::SignOut);
        }
        ModelsDispatchEvent::GoogleSignIn { force_consent } => {
            with_oauth::<Google>(
                state,
                |s| &s.google_signin,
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
        ModelsDispatchEvent::ChatgptSignIn { account, consent } => {
            with_oauth::<ChatGpt>(
                state,
                |s| &s.chatgpt_signin,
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
                        Some(id) => match index.account_ids.get(&id) {
                            Some(raw_id) => Some(raw_id.clone()),
                            None => return,
                        },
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
        ModelsDispatchEvent::ChatgptContinue => {
            with_oauth::<ChatGpt>(
                state,
                |s| &s.chatgpt_signin,
                |state, tracker, index| {
                    if index.view.placement == Placement::Setup
                        && index.view.can_continue.unwrap_or(false)
                    {
                        tracker.on_leave(state);
                        let steps = plugin_setup_meta(state);
                        state.update_workspace(|ws| {
                            (
                                (),
                                ws.plugin_setup_step_done(
                                    ChatGpt::CONFIG.plugin,
                                    &steps,
                                ),
                            )
                        });
                    }
                },
            );
        }
        ModelsDispatchEvent::DecideOpenKeyPage => {
            with_decide!(|state, entry, index| {
                if index.view.placement == DecidePlacement::Models {
                    entry.clear(state);
                    state.navigate_workspace(Route::Plugin {
                        plugin: DECIDE_PLUGIN.into(),
                        page: DECIDE_KEY_PAGE.into(),
                        params: BTreeMap::new(),
                    });
                }
            });
        }
        ModelsDispatchEvent::DecideRequestEntry => {
            with_decide!(|state, entry, index| {
                if index.view.can_enter_key
                    && index.view.status == DecideKeyStatus::Unconfigured
                {
                    decide_settings::open_entry(entry, state, index.scope);
                }
            });
        }
        ModelsDispatchEvent::DecideForget => {
            with_decide!(|state, entry, index| {
                if index.view.can_forget
                    && index.view.status == DecideKeyStatus::Configured
                {
                    entry.clear(state);
                    emit_plugin_act(
                        state,
                        DECIDE_PLUGIN,
                        json!({ "do": "key", "key": Value::Null }),
                    );
                }
            });
        }
        ModelsDispatchEvent::AgentKeysOpenFull { project_id } => {
            with_agent_keys!(|state, entry, index| {
                if index.view.placement == AgentKeysPlacement::InspectorPreview
                    && !project_id.is_empty()
                    && index.view.project_id == project_id
                {
                    entry.clear(state);
                    state.navigate_workspace(Route::Plugin {
                        plugin: AGENT_KEYS_PLUGIN.into(),
                        page: OVERVIEW_PAGE.into(),
                        params: BTreeMap::from([
                            ("project".to_owned(), project_id),
                            (SECTION_KEY.to_owned(), KEYS_SECTION.to_owned()),
                        ]),
                    });
                }
            });
        }
        ModelsDispatchEvent::AgentKeysBack => {
            with_agent_keys!(|state, entry, index| {
                if index.view.placement == AgentKeysPlacement::FullPage {
                    entry.clear(state);
                    state.navigate_workspace(Route::Plugin {
                        plugin: AGENT_KEYS_PLUGIN.into(),
                        page: OVERVIEW_PAGE.into(),
                        params: BTreeMap::new(),
                    });
                }
            });
        }
        ModelsDispatchEvent::AgentKeysBeginSet { agent, name } => {
            with_agent_keys!(|state, entry, index| {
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
                entry.open(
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
            with_agent_keys!(|state, entry, index| {
                if !index.view.can_manage
                    || !index.scope.matches(state)
                    || index.view.agent != agent
                    || !index.view.secrets.iter().any(|row| {
                        row.name == name && row.is_set && !row.pending
                    })
                {
                    return;
                }
                entry.open(
                    state,
                    index.scope,
                    agent_keys::KeyEntryMode::ConfirmRemove { name },
                );
            });
        }
    }
    true
}

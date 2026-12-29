//! Direct Luau dispatch for Models, Accounts and Decide.

use std::{collections::BTreeMap, sync::Arc};

use heiko_ui_client::bridge::ModelsCommand as ModelsDispatchEvent;
use heiko_ui_state::{
    route::Route,
    workspace::{HostCommand, WorkspaceEvent},
};
use serde_json::json;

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
    ui_state::models::{decide_settings, models_page},
};
use crate::{RuneShellState, plugins::plugin_setup_meta};

enum OAuthCommon {
    Cancel(u64),
    Switch(String),
    SignOut,
}

fn with_oauth<P: OAuthProvider>(
    state: &mut RuneShellState,
    f: impl FnOnce(&mut RuneShellState, &mut ProviderTracker<P>, ProviderIndex<P>),
) {
    if !P::CONFIG.computer_local(state) {
        return;
    }
    let tracker_arc = Arc::clone(state.oauth_signins.get::<P>());
    let mut tracker = tracker_arc.lock().expect("oauth signin tracker");
    if let Some(index) = ProviderIndex::<P>::capture(state, &tracker) {
        f(state, &mut tracker, index);
    }
}

fn dispatch_oauth_common<P: OAuthProvider>(
    state: &mut RuneShellState,
    action: OAuthCommon,
) {
    with_oauth::<P>(state, |state, tracker, index| match action {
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

pub(super) fn apply(state: &mut RuneShellState, event: ModelsDispatchEvent) {
    match event {
        ModelsDispatchEvent::ModelsSelect { row } => {
            let separate = models_page::separate_accounts(state);
            if let Some(index) = state.with_workspace(|ws| {
                models_page::Index::capture(ws, 0, separate, None)
            }) {
                index.select_row(state, &row);
            }
        }
        ModelsDispatchEvent::ModelsRefresh => {
            if state.with_workspace(|ws| {
                matches!(ws.route(), Route::Models | Route::Accounts)
            }) {
                state
                    .pending_workspace_events
                    .push(WorkspaceEvent::Command(HostCommand::RefreshModels));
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
            with_oauth::<OpenRouter>(state, |state, tracker, index| {
                if index.view.can_sign_in {
                    tracker.on_sign_in(state, None);
                    OpenRouter::CONFIG
                        .emit_plugin_act(state, json!({ "do": "sign_in" }));
                }
            });
        }
        ModelsDispatchEvent::OpenrouterCancel { attempt } => {
            dispatch_oauth_common::<OpenRouter>(
                state,
                OAuthCommon::Cancel(attempt),
            );
        }
        ModelsDispatchEvent::OpenrouterSwitch { id } => {
            dispatch_oauth_common::<OpenRouter>(state, OAuthCommon::Switch(id));
        }
        ModelsDispatchEvent::OpenrouterSignOut => {
            dispatch_oauth_common::<OpenRouter>(state, OAuthCommon::SignOut);
        }
        ModelsDispatchEvent::GoogleCancel { attempt } => {
            dispatch_oauth_common::<Google>(
                state,
                OAuthCommon::Cancel(attempt),
            );
        }
        ModelsDispatchEvent::GoogleSwitch { id } => {
            dispatch_oauth_common::<Google>(state, OAuthCommon::Switch(id));
        }
        ModelsDispatchEvent::GoogleSignOut => {
            dispatch_oauth_common::<Google>(state, OAuthCommon::SignOut);
        }
        ModelsDispatchEvent::ChatgptCancel { attempt } => {
            dispatch_oauth_common::<ChatGpt>(
                state,
                OAuthCommon::Cancel(attempt),
            );
        }
        ModelsDispatchEvent::ChatgptSwitch { id } => {
            dispatch_oauth_common::<ChatGpt>(state, OAuthCommon::Switch(id));
        }
        ModelsDispatchEvent::ChatgptSignOut => {
            dispatch_oauth_common::<ChatGpt>(state, OAuthCommon::SignOut);
        }
        ModelsDispatchEvent::GoogleSignIn { force_consent } => {
            with_oauth::<Google>(state, |state, tracker, index| {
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
            });
        }
        ModelsDispatchEvent::ChatgptSignIn { account, consent } => {
            with_oauth::<ChatGpt>(state, |state, tracker, index| {
                let allowed = if consent {
                    match &account {
                        Some(id) => index.view.accounts.iter().any(|row| {
                            &row.id == id
                                && row.state == Some(AccountState::PlanDisabled)
                        }),
                        None => index.view.can_enable_plan_use.unwrap_or(false),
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
            });
        }
        ModelsDispatchEvent::ChatgptContinue => {
            with_oauth::<ChatGpt>(state, |state, tracker, index| {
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
            });
        }
        ModelsDispatchEvent::DecideOpenKeyPage => {
            if matches!(state.route(), Route::Models | Route::Accounts) {
                state.navigate_workspace(Route::Plugin {
                    plugin: heiko_ui_plugin::decide::NAME.into(),
                    page: decide_settings::KEY_PAGE.into(),
                    params: BTreeMap::new(),
                });
            }
        }
        ModelsDispatchEvent::DecideRequestEntry => {
            decide_settings::open_entry(state)
        }
        ModelsDispatchEvent::DecideForget => decide_settings::forget(state),
    }
}

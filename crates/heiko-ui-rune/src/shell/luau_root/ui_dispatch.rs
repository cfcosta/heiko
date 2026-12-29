//! Direct dispatch handler for `Effect::Dispatch(serde_json::Value)` events
//! emitted by Luau screens via `ui.button(label, { kind = "..." })`.

use std::collections::BTreeMap;

use heiko_ui_client::bridge::{ShellCommand, UiCommand};
use heiko_ui_state::route::Route;

use crate::{RuneShellState, ShellAction, effect::ShellEffect};

pub(crate) mod issues;
mod models;
pub(super) mod nav;
mod plugin_details;
mod review;
mod run;
mod setup;

/// Shared dispatch context exposing flat helpers for plugin
/// navigation, and plugin actions across all domain dispatchers.
pub(super) struct DispatchCx<'a> {
    pub(super) state: &'a mut RuneShellState,
}

impl DispatchCx<'_> {
    pub(super) fn nav_plugin(
        &mut self,
        plugin: impl Into<String>,
        page: impl Into<String>,
        params: BTreeMap<String, String>,
    ) {
        self.state.navigate_workspace(Route::Plugin {
            plugin: plugin.into(),
            page: page.into(),
            params,
        });
    }
}

fn manage(state: &mut RuneShellState, action: heiko_ui_plugin::luau::Act) {
    super::plugin_helpers::emit_plugin_act(
        state,
        heiko_ui_plugin::luau::catalog::MANAGER,
        serde_json::json!(action),
    );
}

/// Applies a direct Luau dispatch payload to native shell state, returning
/// any toolkit-neutral [`ShellEffect`]s for the active renderer to execute.
pub(super) fn apply(
    state: &mut RuneShellState,
    value: serde_json::Value,
) -> Vec<ShellEffect> {
    let mut effects = Vec::new();
    if super::client_surfaces::try_dispatch(state, &value) {
        return effects;
    }
    let Some(command) = UiCommand::from_value(value) else {
        return effects;
    };
    let mut cx = DispatchCx { state };
    match command {
        UiCommand::Shell(event) => apply_shell(cx.state, event),
        UiCommand::Review(event) => review::apply(cx.state, event),
        UiCommand::Models(event) => models::apply(cx.state, event),
        UiCommand::Issues(event) => issues::apply(cx.state, event),
        UiCommand::Setup(event) => setup::apply(cx.state, &mut effects, event),
        UiCommand::Nav(event) => nav::apply(cx.state, event),
        UiCommand::Run(event) => run::apply(cx.state, &mut effects, event),
        UiCommand::PluginDetails(event) => {
            plugin_details::apply(&mut cx, event)
        }
    }
    effects
}

fn apply_shell(state: &mut RuneShellState, event: ShellCommand) {
    match event {
        ShellCommand::AgentKeysBegin { agent, intent } => {
            super::agent_keys::begin(state, agent, intent)
        }
        ShellCommand::Back => state.workspace_back(),
        ShellCommand::Navigate { route } => {
            let target = match route.as_str() {
                "new_run" => Some(Route::NewRun),
                "models" => Some(Route::Models),
                "plugins" => Some(Route::Plugins),
                "history" => Some(Route::History),
                "repositories" => Some(Route::Repositories),
                "active" => Some(Route::Active),
                _ => None,
            };
            let accounts = route == "accounts"
                && super::ui_state::models::models_page::separate_accounts(
                    state,
                )
                && state.with_workspace(|ws| ws.route() == &Route::Models);
            let target = target.or(accounts.then_some(Route::Accounts));
            if let Some(target) = target {
                state.navigate_workspace(target);
            }
        }
        ShellCommand::NavigateRoute { route } => {
            let steps: Vec<_> = crate::plugins::plugin_setup_meta(state)
                .into_iter()
                .filter(|s| !s.disabled)
                .map(|s| heiko_ui_state::setup::SetupStep::Plugin(s.page))
                .collect();
            if let Ok(target) = Route::from_client(route, &steps) {
                state.apply(ShellAction::Navigate(target));
            }
        }
        ShellCommand::OpenOverlay { .. }
        | ShellCommand::DismissOverlay { .. } => {}
    }
}

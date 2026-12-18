//! Direct dispatch handler for `Effect::Dispatch(serde_json::Value)` events
//! emitted by Luau screens via `ui.button(label, { kind = "..." })`.

use heiko_ui_client::bridge::{ShellCommand, UiCommand};
use heiko_ui_state::route::Route;
use rune::Tx;

use crate::{RuneShellState, ShellAction};

pub(crate) mod agents;
pub(crate) mod issues;
mod models;
pub(super) mod nav;
mod plugin_details;
mod review;
mod run;
mod setup;
mod workspace;

/// Applies a direct Luau dispatch payload to native shell state.
pub(super) fn apply(
    state: &mut RuneShellState,
    tx: Option<&mut Tx>,
    value: serde_json::Value,
) {
    if super::client_surfaces::try_dispatch(state, &value) {
        return;
    }
    let Some(command) = UiCommand::from_value(value) else {
        return;
    };
    match command {
        UiCommand::Shell(event) => apply_shell(state, event),
        UiCommand::Workspace(envelope) => workspace::apply(state, envelope),
        UiCommand::Review(event) => review::apply(state, event),
        UiCommand::Models(event) => models::apply(state, event),
        UiCommand::Issues(event) => issues::apply(state, event),
        UiCommand::Setup(event) => setup::apply(state, tx, event),
        UiCommand::Nav(event) => nav::apply(state, event),
        UiCommand::Run(event) => run::apply(state, tx, event),
        UiCommand::Agents(event) => agents::apply(state, event),
        UiCommand::PluginDetails(event) => plugin_details::apply(state, event),
    }
}

fn apply_shell(state: &mut RuneShellState, event: ShellCommand) {
    match event {
        ShellCommand::Back => state.workspace_back(),
        ShellCommand::Navigate { route } => {
            let target = match route.as_str() {
                "new_run" => Some(Route::NewRun),
                "models" => Some(Route::Models),
                "plugins" => Some(Route::Plugins),
                "history" => Some(Route::History),
                "repositories" => Some(Route::Repositories),
                "active" => Some(Route::Active),
                "workspace" => Some(Route::Workspace),
                _ => None,
            };
            if let Some(target) = target {
                state.navigate_workspace(target);
            }
        }
        ShellCommand::NavigateRoute { route } => {
            let steps: Vec<_> = crate::plugins::plugin_setup_meta(state)
                .into_iter()
                .map(|s| s.step)
                .collect();
            if let Ok(target) = Route::from_client(route, &steps) {
                state.apply(ShellAction::Navigate(target));
            }
        }
        ShellCommand::SelectProject { project } => {
            if !project.is_empty() {
                state.apply(ShellAction::SelectProject(project));
            }
        }
        ShellCommand::SearchClose => {
            state.apply(ShellAction::CloseSearch);
        }
        ShellCommand::SettingsPatch {
            namespace,
            project,
            patch,
            unset,
        } => {
            state.request_patch_setting(
                &namespace,
                project.as_deref(),
                patch,
                unset,
            );
        }
        ShellCommand::OpenOverlay { .. }
        | ShellCommand::DismissOverlay { .. }
        | ShellCommand::ProjectPickerCancel
        | ShellCommand::ProjectPickerSubmit
        | ShellCommand::SearchOpen { .. }
        | ShellCommand::AgentForm { .. } => {}
    }
}

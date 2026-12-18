//! Direct dispatch handler for `Effect::Dispatch(serde_json::Value)` events
//! emitted by Luau screens via `ui.button(label, { kind = "..." })`.

use heiko_ui_client::bridge::ShellCommand;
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
    mut tx: Option<&mut Tx>,
    value: serde_json::Value,
) {
    if workspace::try_apply(state, tx.as_deref_mut(), &value) {
        return;
    }
    if review::try_apply(state, tx.as_deref_mut(), &value) {
        return;
    }
    if models::try_apply(state, tx.as_deref_mut(), &value) {
        return;
    }
    if issues::try_apply(state, tx.as_deref_mut(), &value) {
        return;
    }
    if setup::try_apply(state, tx.as_deref_mut(), &value) {
        return;
    }
    if nav::try_apply(state, tx.as_deref_mut(), &value) {
        return;
    }
    if super::client_surfaces::try_dispatch(state, &value) {
        return;
    }
    if run::try_apply(state, tx.as_deref_mut(), &value) {
        return;
    }
    if agents::try_apply(state, tx.as_deref_mut(), &value) {
        return;
    }
    if plugin_details::try_apply(state, tx, &value) {
        return;
    }
    let Ok(event) = serde_json::from_value::<ShellCommand>(value) else {
        return;
    };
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

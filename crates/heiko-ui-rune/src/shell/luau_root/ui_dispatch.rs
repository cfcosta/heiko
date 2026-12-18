//! Direct dispatch handler for `Effect::Dispatch(serde_json::Value)` events
//! emitted by Luau screens via `ui.button(label, { kind = "..." })`.

use heiko_ui_state::route::Route;
use rune::Tx;
use serde::Deserialize;

use crate::RuneShellState;

pub(crate) mod agents;
pub(crate) mod issues;
mod models;
pub(super) mod nav;
mod plugin_details;
mod review;
mod run;
mod setup;
mod workspace;

/// Tagged dispatch events sent directly from Luau UI controls.
///
/// Parallel migration waves extend this enum and route domain-specific variants
/// into dedicated `ui_dispatch::<domain>` handlers.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum UiDispatchEvent {
    /// Navigates back in workspace history.
    Back,
    /// Navigates to a top-level workspace screen by name.
    Navigate { route: String },
    /// Patches or unsets keys in a unified settings namespace (`heiko.settings.set`/`reset`).
    SettingsPatch {
        namespace: String,
        #[serde(default)]
        project: Option<String>,
        #[serde(default)]
        patch: serde_json::Value,
        #[serde(default)]
        unset: Vec<String>,
    },
}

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
    let Ok(event) = serde_json::from_value::<UiDispatchEvent>(value) else {
        return;
    };
    match event {
        UiDispatchEvent::Back => state.workspace_back(),
        UiDispatchEvent::Navigate { route } => {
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
        UiDispatchEvent::SettingsPatch {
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
    }
}

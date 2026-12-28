//! Review commands can only select an action offered by the active session.

use heiko_ui_client::bridge::ReviewCommand;
use heiko_ui_state::route::Route;

use crate::{
    shell::luau_root::ui_state::review,
    state::{DesktopAction, RuneShellState},
};

pub(super) fn apply(state: &mut RuneShellState, event: ReviewCommand) {
    match event {
        ReviewCommand::ReviewOpenLink { run } => {
            if let Some(url) = review::link(state, &run) {
                state.push_desktop_action(DesktopAction::OpenUrl(url));
            }
        }
        ReviewCommand::ReviewBackToRun => {
            if let Some(run) = state.with_workspace(|ws| match ws.route() {
                Route::PullRequest(id) => Some(id.clone()),
                _ => None,
            }) {
                state.navigate_workspace(Route::Run(run));
            }
        }
        ReviewCommand::ReviewSubmit { run, version } => {
            review::submit(state, &run, &version)
        }
    }
}

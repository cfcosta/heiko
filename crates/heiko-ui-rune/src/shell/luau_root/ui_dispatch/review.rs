//! Review commands can only select an action offered by the active session.

use heiko_ui_client::bridge::ReviewCommand;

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
        ReviewCommand::ReviewSubmit { run, version } => {
            review::submit(state, &run, &version)
        }
    }
}

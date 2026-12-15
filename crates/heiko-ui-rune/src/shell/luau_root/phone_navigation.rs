//! Projects the compact window shell without giving a layout host authority.

use heiko_crdt::canonical::hex_encode;
use heiko_ui_client::{
    phone_navigation::{Action, Cancel, View},
    route::Tab,
};
use heiko_ui_state::{
    pairing::PairStep,
    route::{Route, Tab as WorkspaceTab},
};

use crate::{RuneShellState, ShellAction};

pub(super) fn capture(state: &RuneShellState) -> View {
    let (tab, back, project_name, unsent, active, route) = state
        .with_workspace(|workspace| {
            (
                workspace.route().tab(),
                workspace.can_go_back(),
                workspace.active_project_id().and_then(|project| {
                    workspace
                        .synced
                        .catalog
                        .projects
                        .iter()
                        .find(|entry| entry.id == project)
                        .map(|entry| entry.name.clone())
                }),
                workspace.pairing.unsent.len(),
                workspace.active_project_id(),
                heiko_ui_client::route::Route::from(workspace.route()),
            )
        });
    let tab = match tab {
        WorkspaceTab::Inbox => Tab::Inbox,
        WorkspaceTab::Issues => Tab::Issues,
        WorkspaceTab::Runs => Tab::Runs,
        WorkspaceTab::More => Tab::More,
    };
    let run = state.active_run_id();
    let cancellation = state.can_cancel_active_run().then(|| {
        if state.is_cancelling_active_run() {
            Cancel::Pending
        } else {
            Cancel::Available
        }
    });
    let mut view = View {
        revision: String::new(),
        title: super::super::active_route_title(state),
        tab,
        project: project_name,
        back,
        drawer_open: false,
        attention: state.attention_count(),
        unsent,
        details: run.is_some(),
        cancellation,
    };
    let bytes = serde_json::to_vec(&(route, active, run, &view))
        .expect("owned phone navigation");
    view.revision = hex_encode(&heiko_crdt::canonical::blake3_hash(&bytes));
    view
}

pub(super) fn apply(state: &mut RuneShellState, action: Action) {
    match action {
        Action::Search => state.apply(ShellAction::OpenSearch),
        Action::Details => state.apply(ShellAction::ToggleInspector),
        Action::CancelRun => state.apply(ShellAction::StopActiveRun),
        Action::Outbox => {
            let step = state.with_workspace(|ws| {
                if ws.pairing.tries > 0 {
                    PairStep::Unreachable
                } else {
                    PairStep::Paired
                }
            });
            state.navigate_workspace(Route::Pair(step));
        }
    }
}

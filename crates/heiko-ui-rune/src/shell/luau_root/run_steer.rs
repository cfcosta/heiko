//! Active-run steering, cancel, pending-message recovery, and ended-run bar
//! host adapter (issue #345).

use heiko_agent::tool::RunId;
use heiko_ui_client::run_steer::{
    Action,
    Binding,
    EndedBar,
    PendingSteerRow,
    PendingSteerStatus,
    View,
};
use heiko_ui_state::{
    client_workspace::SelectedRun,
    route::Route,
    view::Ending,
    workspace::headless::HeadlessWorkspace,
};

use super::{canonical_digest as digest, display_capped as display};
use crate::{RuneShellState, state::SteeringDelivery};

const MAX_TEXT_BYTES: usize = 4096;
const MAX_ERROR_BYTES: usize = 400;
const MAX_LABEL_BYTES: usize = 240;

#[derive(PartialEq)]
pub(super) struct RunSteer {
    pub(super) view: View,
    run_id: RunId,
}

fn ended_bar_for(ending: &Ending, parent: Option<&RunId>) -> EndedBar {
    match ending {
        Ending::Merged { .. } => EndedBar {
            headline: "Merged. This run takes no more messages.".to_owned(),
            parent_run: None,
        },
        Ending::Landed { on, .. } => EndedBar {
            headline: "Landed on its parent. This run takes no more messages."
                .to_owned(),
            parent_run: Some(on.0.to_string()),
        },
        Ending::Dropped => EndedBar {
            headline: "Dropped. This run takes no more messages.".to_owned(),
            parent_run: parent.map(|id| id.0.to_string()),
        },
    }
}

impl RunSteer {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        selected: &SelectedRun<'_>,
    ) -> Option<Self> {
        let Route::Run(route_id) = workspace.route() else {
            return None;
        };
        let run = selected.run()?;
        if run.id != *route_id {
            return None;
        }

        let active_project = workspace
            .active_project_id()
            .map(|id| id.as_str().to_owned())
            .unwrap_or_default();
        let project = if !run.project.as_str().is_empty() {
            run.project.as_str().to_owned()
        } else {
            active_project.clone()
        };

        let offline = state.remote_page_connection() == Some(false);
        let ended = run
            .ending
            .as_ref()
            .map(|ending| ended_bar_for(ending, run.origin.parent()));
        let is_live = ended.is_none() && run.status.is_live();
        let cancelling =
            is_live && state.cancelling_runs.contains(run.id.0.as_ref());
        let can_cancel = !offline && is_live && !cancelling;

        let pending: Vec<PendingSteerRow> = state
            .pending_steers_for(run.id.0.as_ref())
            .iter()
            .map(|steer| {
                let (status, recoverable) = match steer.delivery {
                    SteeringDelivery::Sending => {
                        (PendingSteerStatus::Sending, false)
                    }
                    SteeringDelivery::Queued => {
                        (PendingSteerStatus::Queued, false)
                    }
                    SteeringDelivery::Cancelled => {
                        (PendingSteerStatus::Cancelled, true)
                    }
                    SteeringDelivery::Failed => (
                        PendingSteerStatus::Failed {
                            error: display(
                                steer
                                    .error
                                    .as_deref()
                                    .unwrap_or("Could not send"),
                                MAX_ERROR_BYTES,
                            ),
                        },
                        true,
                    ),
                };
                PendingSteerRow {
                    id: steer.id,
                    request: steer.request.clone().unwrap_or_default(),
                    text: display(&steer.text, MAX_TEXT_BYTES),
                    image_labels: steer
                        .images
                        .iter()
                        .map(|img| display(&img.label, MAX_LABEL_BYTES))
                        .collect(),
                    status,
                    recoverable,
                }
            })
            .collect();

        let revision = digest((
            &project,
            &active_project,
            run.id.0.as_ref(),
            offline,
            can_cancel,
            cancelling,
            &pending,
            &ended,
        ));

        Some(Self {
            view: View {
                run: run.id.0.to_string(),
                project,
                revision,
                offline,
                can_cancel,
                cancelling,
                pending,
                ended,
            },
            run_id: run.id.clone(),
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        if !self.admits(binding) {
            return;
        }
        let active_run = state.with_workspace(|ws| match ws.route() {
            Route::Run(id) => Some(id.clone()),
            _ => None,
        });
        if active_run.as_ref() != Some(&self.run_id) {
            return;
        }

        match &binding.action {
            Action::CancelRun { run, .. } => {
                if run.as_str() != self.run_id.0.as_ref()
                    || state.remote_page_connection() == Some(false)
                    || !state.can_cancel_active_run()
                    || state.is_cancelling_active_run()
                {
                    return;
                }
                state.stop_run(&self.run_id);
            }
            Action::RecoverSteer { run, steer_id, .. } => {
                if run.as_str() != self.run_id.0.as_ref() {
                    return;
                }
                let recoverable =
                    state.pending_steers_for(run).iter().any(|entry| {
                        entry.id == *steer_id
                            && matches!(
                                entry.delivery,
                                SteeringDelivery::Cancelled
                                    | SteeringDelivery::Failed
                            )
                    });
                if recoverable {
                    state.recover_pending_steer(run, *steer_id);
                }
            }
            Action::DismissSteer { run, steer_id, .. } => {
                if run.as_str() != self.run_id.0.as_ref() {
                    return;
                }
                let recoverable =
                    state.pending_steers_for(run).iter().any(|entry| {
                        entry.id == *steer_id
                            && matches!(
                                entry.delivery,
                                SteeringDelivery::Cancelled
                                    | SteeringDelivery::Failed
                            )
                    });
                if recoverable {
                    state.dismiss_pending_steer(run, *steer_id);
                }
            }
            Action::OpenParentRun { run, .. } => {
                let expected_parent = state.with_workspace(|ws| {
                    ws.synced
                        .runs
                        .iter()
                        .find(|item| item.id == self.run_id)
                        .and_then(|item| {
                            item.ending.as_ref().and_then(|ending| {
                                ended_bar_for(ending, item.origin.parent())
                                    .parent_run
                            })
                        })
                });
                if expected_parent.as_deref() == Some(run.as_str()) {
                    state.navigate_workspace(Route::Run(RunId(
                        run.clone().into(),
                    )));
                }
            }
            Action::StartNewRun { .. } => {
                let is_ended = state.with_workspace(|ws| {
                    ws.synced
                        .runs
                        .iter()
                        .find(|item| item.id == self.run_id)
                        .is_some_and(|item| item.ending.is_some())
                });
                if is_ended {
                    state.navigate_workspace(Route::NewRun);
                }
            }
        }
    }
}

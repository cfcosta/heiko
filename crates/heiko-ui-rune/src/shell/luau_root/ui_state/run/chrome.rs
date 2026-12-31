//! Client projections for steering an open session.

use heiko_ui_client::bridge::state::run::{
    PendingSteerRow,
    RunAlertView,
    RunChromeReady,
    RunChromeState,
    SteerDeliveryView,
};
use heiko_ui_state::route::Route;
use serde_json::{Map, Value};

use super::super::insert_opt;
use crate::{
    RuneShellState,
    shell::luau_root::{MAX_LABEL_BYTES, display_capped as capped},
    state::SteeringDelivery,
};

const MAX_TITLE_BYTES: usize = 8192;
const MAX_TEXT_BYTES: usize = 4096;
const MAX_ERROR_BYTES: usize = 400;

pub(super) fn insert(map: &mut Map<String, Value>, state: &RuneShellState) {
    insert_opt(map, "run_chrome", capture_run_chrome(state));
}

fn capture_run_chrome(state: &RuneShellState) -> Option<RunChromeState<'_>> {
    state.with_workspace(|workspace| {
        let Route::Run(_) = workspace.route() else {
            return None;
        };
        let Some(run) = workspace.selected_client_run() else {
            return Some(RunChromeState::Unavailable);
        };
        let catalog = &workspace.synced.catalog;
        let owner = catalog
            .owner(run.owner)
            .map(|o| o.name.clone())
            .unwrap_or_default();
        let alert = state
            .run_alert
            .as_ref()
            .filter(|alert| *run.id.0 == *alert.run)
            .map(|alert| RunAlertView {
                title: &alert.title,
                message: &alert.message,
            });
        let pending: Vec<PendingSteerRow> = state
            .pending_steers_for(run.id.0.as_ref())
            .iter()
            .map(|steer| {
                let status = match &steer.delivery {
                    SteeringDelivery::Sending => SteerDeliveryView::Sending,
                    SteeringDelivery::Queued => SteerDeliveryView::Queued,
                    SteeringDelivery::Cancelled => SteerDeliveryView::Cancelled,
                    SteeringDelivery::Failed(error) => {
                        SteerDeliveryView::Failed {
                            error: capped(error, MAX_ERROR_BYTES),
                        }
                    }
                };

                let image_labels: Vec<String> = steer
                    .images
                    .iter()
                    .map(|img| capped(&img.label, MAX_LABEL_BYTES))
                    .collect();
                PendingSteerRow {
                    request: steer.request,
                    text: capped(&steer.text, MAX_TEXT_BYTES),
                    image_labels,
                    status,
                }
            })
            .collect();
        Some(RunChromeState::Ready(Box::new(RunChromeReady {
            run: run.id.0.to_string(),
            owner,
            title: capped(&run.title, MAX_TITLE_BYTES),
            control: state.run_controls(run),
            pending,
            alert,
        })))
    })
}

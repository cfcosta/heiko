//! Direct-bridge `window.state` projections for `new_run`, `run_chrome`,
//! `run_steer`, and `run_fork`.

use std::collections::BTreeSet;

use heiko_ui_client::bridge::state::run::{
    LaunchStatusView,
    NewRunLaunchRow,
    NewRunReadyIssueRow,
    NewRunRecentRow,
    NewRunState,
    PendingSteerRow,
    RunAlertView,
    RunChromeState,
    RunEndedView,
    RunForkCheckpoint,
    RunForkFailureDetail,
    RunForkFailureSummary,
    RunForkState,
    RunSteerState,
    SteerDeliveryView,
};
use heiko_ui_state::{
    launch::LaunchState,
    route::Route,
    run_display::RunDisplay,
    view::{Item, Origin},
};
use serde_json::{Map, Value};

use super::{
    super::insert_opt,
    ended_bar_for,
    logical_item_id,
    unique_item_id,
};
use crate::{
    RuneShellState,
    shell::luau_root::{
        MAX_LABEL_BYTES,
        canonical_digest as digest,
        display_capped as capped,
    },
    state::SteeringDelivery,
};

const NEW_RUN_HEADLINE: &str = "What should this run do?";
const MAX_LAUNCHES: usize = 32;
const MAX_RECENT_RUNS: usize = 6;
const MAX_TITLE_BYTES: usize = 8192;
const MAX_TEXT_BYTES: usize = 4096;
const MAX_ERROR_BYTES: usize = 400;

pub(super) fn insert(map: &mut Map<String, Value>, state: &RuneShellState) {
    insert_opt(map, "new_run", capture_new_run(state));
    insert_opt(map, "run_chrome", capture_run_chrome(state));
    insert_opt(map, "run_steer", capture_run_steer(state));
    insert_opt(map, "run_fork", capture_run_fork(state));
}

fn capture_new_run(state: &RuneShellState) -> Option<NewRunState> {
    let (project, launches) = state.with_workspace(|workspace| {
        if !matches!(workspace.route(), Route::NewRun) {
            return None;
        }
        let project = workspace.active_project_id();
        let launches: Vec<NewRunLaunchRow> = project
            .as_ref()
            .map(|project| {
                workspace
                    .launches
                    .of_project(project)
                    .take(MAX_LAUNCHES)
                    .map(|launch| {
                        let status = match &launch.state {
                            LaunchState::Pending => LaunchStatusView::Pending,
                            LaunchState::Failed(reason) => {
                                LaunchStatusView::Failed {
                                    reason: capped(reason, 320),
                                }
                            }
                        };
                        NewRunLaunchRow {
                            request: launch.request.clone(),
                            project: launch.project.0.clone(),
                            headline: capped(&launch.headline(), 200),
                            model: capped(&launch.model.model, 120),
                            status,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some((project, launches))
    })?;

    let recent_runs: Vec<NewRunRecentRow> = if project.is_some() {
        state.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .take(MAX_RECENT_RUNS)
                .map(|run| NewRunRecentRow {
                    run: run.id.0.to_string(),
                    title: capped(&run.title, 200),
                    status: RunDisplay::of(run).word(),
                })
                .collect()
        })
    } else {
        Vec::new()
    };

    let project_id = project.as_ref().map_or("", |id| id.0.as_str());
    let ready_issues: Vec<NewRunReadyIssueRow> = if !project_id.is_empty() {
        let at = heiko_ui_plugin::points::AtProject::new(project_id.to_owned());
        crate::plugins::contributions_by(
            state,
            heiko_ui_plugin::points::ISSUES,
            &at,
        )
        .into_iter()
        .next()
        .map(|(_, book)| {
            let ready_col = book
                .columns
                .iter()
                .find(|c| c.id.eq_ignore_ascii_case("ready"))
                .map(|c| c.id.as_str())
                .unwrap_or("ready");
            book.issues
                .iter()
                .filter(|issue| issue.column.eq_ignore_ascii_case(ready_col))
                .take(MAX_RECENT_RUNS)
                .map(|issue| NewRunReadyIssueRow {
                    id: capped(&issue.id, 48),
                    title: capped(&issue.title, 200),
                    priority: capped(&issue.priority, 16),
                })
                .collect()
        })
        .unwrap_or_default()
    } else {
        Vec::new()
    };

    let revision = digest((
        project_id,
        launches.len(),
        recent_runs.len(),
        ready_issues.len(),
    ));

    Some(NewRunState {
        project: project_id.to_owned(),
        revision,
        headline: NEW_RUN_HEADLINE,
        has_composer_slot: true,
        launches,
        ready_issues,
        recent_runs,
    })
}

fn capture_run_chrome(state: &RuneShellState) -> Option<RunChromeState> {
    state.with_workspace(|workspace| {
        let Route::Run(route_id) = workspace.route() else {
            return None;
        };
        let selected = workspace.selected_client_run();
        let project = workspace.active_project_id();
        let project_id = project.as_ref().map(|id| id.as_str());
        let Some(run) = selected
            .run()
            .filter(|run| run.title.len() <= MAX_TITLE_BYTES)
        else {
            return Some(RunChromeState {
                revision: digest((
                    "unavailable",
                    route_id.0.as_ref(),
                    project_id,
                )),
                ..Default::default()
            });
        };
        let project_label = (!run.project.0.is_empty())
            .then_some(run.project.0.as_ref())
            .or(project_id)
            .map(|id| {
                workspace
                    .synced
                    .catalog
                    .project(&heiko_ui_plugin::ProjectId::from(id))
                    .map_or(id, |entry| entry.name.as_str())
                    .to_owned()
            })
            .unwrap_or_default();
        let branch = run
            .repos
            .first()
            .and_then(|id| workspace.synced.catalog.repo_by_id(id))
            .and_then(|repo| repo.trunk.clone())
            .unwrap_or_else(|| "main".to_owned());
        let can_cancel = run.status.is_live();
        let cancelling =
            can_cancel && state.cancelling_runs.contains(run.id.0.as_ref());
        let fork_origin = match &run.origin {
            Origin::Fork { turn, .. } => Some(*turn),
            Origin::Root | Origin::SubAgent { .. } => None,
        };
        let pr = workspace.synced.pull_requests.get(&run.id);
        let review = crate::shell::luau_root::ui_state::review::review_chrome(
            run,
            pr,
            state.ship_requests.get(&run.id),
        );
        let alert = state
            .run_alert
            .as_ref()
            .filter(|alert| *run.id.0 == *alert.run)
            .map(|alert| RunAlertView {
                title: alert.title.clone(),
                message: alert.message.clone(),
            });
        let fork_failure =
            state.forks.get(run.id.0.as_ref()).and_then(|intent| {
                let error = intent.error.as_deref()?;
                Some(RunForkFailureSummary {
                    error: error.to_owned(),
                    prompt: intent.prompt.clone(),
                    can_edit: !intent.prompt.is_empty()
                        || !intent.images.is_empty(),
                })
            });
        let revision = digest((
            project_id,
            &project_label,
            run.id.0.as_ref(),
            &branch,
            &run.title,
            can_cancel,
            cancelling,
            fork_origin,
        ));
        Some(RunChromeState {
            revision,
            available: true,
            project: project_label,
            branch,
            title: run.title.clone(),
            can_cancel,
            cancelling,
            fork_origin,
            review,
            alert,
            fork_failure,
        })
    })
}

fn capture_run_steer(state: &RuneShellState) -> Option<RunSteerState> {
    state.with_workspace(|workspace| {
        let Route::Run(route_id) = workspace.route() else {
            return None;
        };
        let run = workspace.selected_client_run().run()?;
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
        let offline = state.remote_connection() == Some(false);
        let ended = run.ending.as_ref().map(|ending| {
            let (headline, parent_run) =
                ended_bar_for(ending, run.origin.parent());
            RunEndedView {
                headline,
                parent_run,
            }
        });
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
                        (SteerDeliveryView::Sending, false)
                    }
                    SteeringDelivery::Queued => {
                        (SteerDeliveryView::Queued, false)
                    }
                    SteeringDelivery::Cancelled => {
                        (SteerDeliveryView::Cancelled, true)
                    }
                    SteeringDelivery::Failed => (
                        SteerDeliveryView::Failed {
                            error: capped(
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
                let image_labels: Vec<String> = steer
                    .images
                    .iter()
                    .map(|img| capped(&img.label, MAX_LABEL_BYTES))
                    .collect();
                PendingSteerRow {
                    id: steer.id,
                    request: steer.request.clone().unwrap_or_default(),
                    text: capped(&steer.text, MAX_TEXT_BYTES),
                    image_labels,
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
            pending.len(),
            ended.is_some(),
        ));

        Some(RunSteerState {
            run: run.id.0.to_string(),
            project,
            revision,
            offline,
            can_cancel,
            cancelling,
            pending,
            ended,
        })
    })
}

fn capture_run_fork(state: &RuneShellState) -> Option<RunForkState> {
    state.with_workspace(|workspace| {
        let Route::Run(_) = workspace.route() else {
            return None;
        };
        let run = workspace.selected_client_run().run()?;
        let project = workspace.active_project_id();
        let project_id = project.as_ref().map(|id| id.as_str());

        let status_label = state
            .fork_action_status(run.id.0.as_ref())
            .map(str::to_owned);
        let (pending_request, failure) =
            match state.forks.get(run.id.0.as_ref()) {
                Some(intent) if intent.error.is_none() => {
                    (Some(intent.request.clone()), None)
                }
                Some(intent) => {
                    let error = intent.error.as_deref().unwrap_or_default();
                    (
                        None,
                        Some(RunForkFailureDetail {
                            request: intent.request.clone(),
                            turn: intent.turn,
                            error: capped(error, MAX_TEXT_BYTES),
                            prompt: capped(&intent.prompt, MAX_TEXT_BYTES),
                            can_edit: !intent.prompt.is_empty()
                                || !intent.images.is_empty(),
                        }),
                    )
                }
                None => (None, None),
            };

        let can_fork = status_label.is_none()
            && pending_request.is_none()
            && failure.is_none();
        let label = status_label
            .clone()
            .unwrap_or_else(|| "Fork here".to_owned());

        let mut seen_ids = BTreeSet::new();
        let mut checkpoint_positions = Vec::new();
        for (index, item) in run.items.iter().enumerate() {
            let Item::TurnEnd { turn } = item else {
                continue;
            };
            let id =
                unique_item_id(logical_item_id(&run.id, item), &mut seen_ids);
            checkpoint_positions.push((index, id, *turn));
        }

        let revision = digest((
            project_id,
            run.id.0.as_ref(),
            &status_label,
            &pending_request,
            &checkpoint_positions,
            failure.is_some(),
        ));
        let checkpoints = checkpoint_positions
            .into_iter()
            .map(|(_, id, turn)| RunForkCheckpoint {
                id,
                revision: revision.clone(),
                turn,
                can_fork,
                label: label.clone(),
            })
            .collect();

        Some(RunForkState {
            run: run.id.0.to_string(),
            revision,
            status_label,
            pending_request,
            checkpoints,
            failure,
        })
    })
}

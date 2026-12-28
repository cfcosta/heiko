//! Direct-bridge `window.state` projections for `new_run`, `run_chrome`,
//! `run_steer`.

use heiko_ui_client::bridge::state::run::{
    LaunchStatusView,
    NewRunLaunchRow,
    NewRunReadyIssueRow,
    NewRunRecentRow,
    NewRunState,
    PendingSteerRow,
    RunAlertView,
    RunChromeState,
    RunSteerState,
    SteerDeliveryView,
};
use heiko_ui_state::{
    launch::LaunchState,
    route::Route,
    run_display::RunDisplay,
};
use serde_json::{Map, Value};

use super::super::insert_opt;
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
}

fn capture_new_run(state: &RuneShellState) -> Option<NewRunState> {
    let (project, launches) = state.with_workspace(|workspace| {
        if !matches!(workspace.route(), Route::NewRun) {
            return None;
        }
        let project = workspace.project.clone();
        let launches: Vec<NewRunLaunchRow> = workspace
            .launches
            .of_project(&project)
            .take(MAX_LAUNCHES)
            .map(|launch| {
                let status = match &launch.state {
                    LaunchState::Pending => LaunchStatusView::Pending,
                    LaunchState::Failed(reason) => LaunchStatusView::Failed {
                        reason: capped(reason, 320),
                    },
                };
                NewRunLaunchRow {
                    request: launch.request.clone(),
                    project: launch.ask.project.0.clone(),
                    headline: capped(&launch.headline(), 200),
                    model: capped(&launch.ask.model.model, 120),
                    status,
                }
            })
            .collect();
        Some((project, launches))
    })?;

    let recent_runs: Vec<NewRunRecentRow> = state.with_workspace(|ws| {
        ws.synced
            .runs
            .iter()
            .filter(|run| run.project == project)
            .take(MAX_RECENT_RUNS)
            .map(|run| NewRunRecentRow {
                run: run.id.0.to_string(),
                title: capped(&run.title, 200),
                status: RunDisplay::of(run).word(),
            })
            .collect()
    });

    let project_id = project.as_str();
    let at = heiko_ui_plugin::points::AtProject::new(project.clone());
    let ready_issues: Vec<NewRunReadyIssueRow> =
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
        .unwrap_or_default();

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
        let project = workspace.project.clone();
        let project_id = Some(project.as_str());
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
            .checkout
            .as_ref()
            .and_then(|id| workspace.synced.catalog.repo_by_id(id))
            .and_then(|repo| repo.trunk.clone())
            .unwrap_or_default();
        let can_cancel = run.status.is_live();
        let cancelling =
            can_cancel && state.cancelling_runs.contains(run.id.0.as_ref());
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
        let revision = digest((
            project_id,
            &project_label,
            run.id.0.as_ref(),
            &branch,
            &run.title,
            can_cancel,
            cancelling,
        ));
        Some(RunChromeState {
            revision,
            available: true,
            project: project_label,
            branch,
            title: run.title.clone(),
            can_cancel,
            cancelling,
            review,
            alert,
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
        let active_project =
            Some(workspace.project.0.clone()).unwrap_or_default();
        let project = run.project.0.clone();
        let offline = state.remote_connection() == Some(false);
        let ended = run.ending.as_ref().map(|ending| ending.headline());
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

#[test]
fn recent_sessions_are_limited_after_filtering_by_owner() {
    use heiko_ui_plugin::ProjectId;
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        update::HostUpdate,
        view::RunView,
    };
    let mut state = RuneShellState::new_workspace(1440.);
    let peer = heiko_ui_plugin::agents::AgentId::allocate().scope();
    let owners = vec![
        Project::new(peer.clone(), "Reviewer"),
        Project::new(ProjectId::personal(), "Personal"),
    ];
    state.apply_host_update(
        &HostUpdate::catalog(Catalog {
            projects: owners,
            ..Catalog::default()
        }),
        1,
    );
    state.navigate_workspace(Route::NewRun);
    let mine = RunView::new(
        heiko_agent::tool::RunId("mine".into()),
        "Mine",
        "coder",
        "model",
    );
    state.apply_host_update(&HostUpdate::Run(Box::new(mine)), 2);
    for n in 0..MAX_RECENT_RUNS + 1 {
        let mut run = RunView::new(
            heiko_agent::tool::RunId(format!("peer-{n}").into()),
            "Agent",
            "coder",
            "model",
        );
        run.project = peer.clone();
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 3 + n as u64);
    }
    let recent = capture_new_run(&state).unwrap().recent_runs;
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].run, "mine");
    state.select_workspace_project(&peer);
    state.navigate_workspace(Route::NewRun);
    let recent = capture_new_run(&state).unwrap().recent_runs;
    assert_eq!(recent.len(), MAX_RECENT_RUNS);
    assert!(recent.iter().all(|row| row.run.starts_with("peer-")));
}

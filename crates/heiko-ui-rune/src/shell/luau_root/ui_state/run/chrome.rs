//! Client projections for starting a session and steering an open one.

use heiko_ui_client::bridge::state::run::{
    LaunchStatusView,
    NewRunLaunchRow,
    NewRunReadyIssueRow,
    NewRunRecentRow,
    NewRunState,
    PendingSteerRow,
    RunAlertView,
    RunChromeReady,
    RunChromeState,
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
    shell::luau_root::{MAX_LABEL_BYTES, display_capped as capped},
    state::SteeringDelivery,
};

const NEW_RUN_HEADLINE: &str = "What should this run do?";
const MAX_LAUNCHES: usize = 32;
const MAX_READY_ISSUES: usize = 6;
const MAX_TITLE_BYTES: usize = 8192;
const MAX_TEXT_BYTES: usize = 4096;
const MAX_ERROR_BYTES: usize = 400;

pub(super) fn insert(map: &mut Map<String, Value>, state: &RuneShellState) {
    insert_opt(map, "new_run", capture_new_run(state));
    insert_opt(map, "run_chrome", capture_run_chrome(state));
}

fn capture_new_run(state: &RuneShellState) -> Option<NewRunState> {
    let (owner, launches, recent_runs) = state.with_workspace(|workspace| {
        if !matches!(workspace.route(), Route::NewRun) {
            return None;
        }
        let owner = workspace.owner;
        let launches: Vec<NewRunLaunchRow> = workspace
            .launches
            .of_owner(&owner)
            .take(MAX_LAUNCHES)
            .map(|launch| {
                let status = match &launch.state {
                    LaunchState::Pending => LaunchStatusView::Pending,
                    LaunchState::Failed(reason) => LaunchStatusView::Failed {
                        reason: capped(reason, 320),
                    },
                };
                NewRunLaunchRow {
                    request: launch.request,
                    headline: capped(&launch.headline(), 200),
                    model: capped(&launch.ask.model.model, 120),
                    status,
                }
            })
            .collect();
        let recent_runs = workspace
            .recent_runs()
            .map(|run| NewRunRecentRow {
                run: run.id.0.to_string(),
                title: capped(&run.title, 200),
                status: RunDisplay::of(run).word(),
            })
            .collect();
        Some((owner, launches, recent_runs))
    })?;
    let ready_issues: Vec<NewRunReadyIssueRow> =
        crate::plugins::contributions_by(
            state,
            heiko_ui_plugin::points::ISSUES,
            &owner,
        )
        .into_iter()
        .next()
        .map(|(_, book)| {
            book.issues
                .iter()
                .filter(|issue| issue.column.eq_ignore_ascii_case("ready"))
                .take(MAX_READY_ISSUES)
                .map(|issue| NewRunReadyIssueRow {
                    id: capped(&issue.id, 48),
                    title: capped(&issue.title, 200),
                    priority: capped(&issue.priority, 16),
                })
                .collect()
        })
        .unwrap_or_default();

    Some(NewRunState {
        headline: NEW_RUN_HEADLINE,
        launches,
        ready_issues,
        recent_runs,
    })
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
        let branch = run
            .checkout
            .as_ref()
            .and_then(|id| catalog.repo_by_id(id))
            .and_then(|repo| repo.trunk.clone());
        let pr = workspace.synced.reviews.get(&run.id);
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
            branch,
            control: state.run_controls(run),
            pending,
            review,
            alert,
        })))
    })
}

#[test]
fn recent_sessions_are_limited_after_filtering_by_owner() {
    use heiko_ui_state::{
        catalog::{Catalog, OwnerCatalog},
        update::HostUpdate,
        view::RunView,
    };
    let mut state = RuneShellState::new_workspace(1440.);
    let peer = heiko_ui_plugin::agents::AgentId::allocate().scope();
    let owners = OwnerCatalog::new([(peer, "Reviewer")]);
    state.apply_host_update(
        &HostUpdate::catalog(Catalog {
            owners: Some(owners),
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
    for n in 0..7 {
        let mut run = RunView::new(
            heiko_agent::tool::RunId(format!("peer-{n}").into()),
            "Agent",
            "coder",
            "model",
        );
        run.owner = peer;
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 3 + n as u64);
    }
    let recent = capture_new_run(&state).unwrap().recent_runs;
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].run, "mine");
    state.select_owner(peer);
    state.navigate_workspace(Route::NewRun);
    let recent = capture_new_run(&state).unwrap().recent_runs;
    assert_eq!(recent.len(), 6);
    assert!(recent.iter().all(|row| row.run.starts_with("peer-")));

    let click = |state: &mut RuneShellState, kind: &str, run: &str| {
        let _ = crate::shell::luau_root::ui_dispatch::apply(
            state,
            serde_json::json!({"kind":kind,"run":run}),
        );
    };
    for stale in ["mine", "peer-0", "absent"] {
        click(&mut state, "new_run_open_recent_run", stale);
        assert_eq!(state.route(), Route::NewRun);
    }
    click(&mut state, "new_run_open_recent_run", &recent[0].run);
    assert_eq!(state.route(), Route::run_id(recent[0].run.clone()));

    state.navigate_workspace(Route::History);
    click(&mut state, "new_run_open_recent_run", &recent[0].run);
    click(&mut state, "history_open", "mine");
    assert_eq!(state.route(), Route::History);
    assert!(state.history_focus.is_none());

    click(&mut state, "history_open", "peer-0");
    assert_eq!(state.route(), Route::run_id("peer-0"));
    state.select_owner(heiko_ui_plugin::OwnerId::Personal);
    assert!(state.history_focus.is_none());
}

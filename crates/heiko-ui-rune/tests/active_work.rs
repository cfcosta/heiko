//! Active work (ADR 0080, #131): every project's open runs on one page,
//! by lane, with open, stop and close, on the desktop and the phone.

use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_plugin::ProjectId;
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};

fn run(id: &str, project: &str, status: RunStatus) -> RunView {
    let mut run = RunView::new(RunId(id.into()), id, "coder", "test");
    run.project = ProjectId::from(project);
    run.status = status;
    run
}

/// Two projects, `heiko` open: a failed docbert run, a working heiko run
/// and an idle docbert run.
fn state(width: f32) -> RuneShellState {
    let mut catalog = Catalog::default();
    catalog.projects.push(Project::new("heiko", "heiko", []));
    catalog
        .projects
        .push(Project::new("docbert", "docbert", []));
    let mut state = RuneShellState::new_workspace(width);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    for view in [
        run(
            "failed",
            "docbert",
            RunStatus::Finished(StopReason::Error("x".into())),
        ),
        run("working", "heiko", RunStatus::Running),
        run("idle", "docbert", RunStatus::Finished(StopReason::Stop)),
    ] {
        state.apply_host_update(&HostUpdate::Run(Box::new(view)), 2);
    }
    state.select_workspace_project(&ProjectId::from("heiko"));
    state.navigate_workspace(Route::Active);
    state.take_workspace_events();
    state
}

fn ids(runner: &RuneScreenRunner) -> Vec<String> {
    runner.probed_boxes().into_iter().map(|b| b.id).collect()
}

fn route(runner: &RuneScreenRunner) -> Route {
    runner.state().with_workspace(|ws| ws.route().clone())
}

#[test]
fn every_projects_runs_are_listed_by_lane_on_desktop_and_phone() {
    for size in [(1440.0, 900.0), (390.0, 844.0)] {
        let runner = RuneScreenRunner::new(state(size.0), size);
        assert!(runner.overflow_boxes().is_empty(), "{size:?}");
        let ids = ids(&runner);
        let at = |key: &str| {
            ids.iter()
                .position(|id| id == key)
                .unwrap_or_else(|| panic!("{key} at {size:?}"))
        };
        assert!(at("active-lane-needs-you") < at("active-run-failed"));
        assert!(at("active-run-failed") < at("active-lane-working"));
        assert!(at("active-lane-working") < at("active-run-working"));
        assert!(at("active-run-working") < at("active-lane-idle"));
        assert!(at("active-lane-idle") < at("active-run-idle"));
        // A live run is stopped; one that is not, closed.
        at("active-stop-working");
        at("active-close-failed");
        assert!(!ids.iter().any(|id| id == "active-close-working"));
    }
}

#[test]
fn a_row_opens_its_run_in_its_own_project() {
    for size in [(1440.0, 900.0), (390.0, 844.0)] {
        let mut runner = RuneScreenRunner::new(state(size.0), size);
        runner.click("active-run-failed").expect("row");
        assert_eq!(route(&runner), Route::Run(RunId("failed".into())));
        assert_eq!(
            runner.state().with_workspace(|ws| ws.project.clone()),
            Some(ProjectId::from("docbert"))
        );
    }
}

#[test]
fn stop_cancels_and_close_closes_on_every_device() {
    let mut runner = RuneScreenRunner::new(state(1440.0), (1440.0, 900.0));
    runner.click("active-stop-working").expect("Stop");
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|event| matches!(
            event,
            WorkspaceEvent::Cancel { run } if run.0.as_ref() == "working"
        )),
        "{events:?}"
    );

    runner.click("active-close-idle").expect("Close");
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|event| matches!(
            event,
            WorkspaceEvent::CloseRun { run, class_a: Some(_) }
                if run.0.as_ref() == "idle"
        )),
        "{events:?}"
    );
    assert!(!ids(&runner).iter().any(|id| id == "active-run-idle"));
    assert!(!ids(&runner).iter().any(|id| id == "active-lane-idle"));
}

#[test]
fn the_sidebar_and_more_reach_it_and_count_what_needs_you() {
    let mut desk = RuneScreenRunner::new(state(1440.0), (1440.0, 900.0));
    desk.state_mut().navigate_workspace(Route::inbox());
    desk.click("nav-active").expect("sidebar row");
    assert_eq!(route(&desk), Route::Active);
    assert_eq!(
        desk.state()
            .with_workspace(|ws| ws.active_work().needs_you()),
        1
    );

    let mut phone = RuneScreenRunner::new(state(390.0), (390.0, 844.0));
    phone.state_mut().navigate_workspace(Route::More);
    phone.click("more-active").expect("More entry");
    assert_eq!(route(&phone), Route::Active);
}

#[test]
fn nothing_open_says_so() {
    let mut catalog = Catalog::default();
    catalog.projects.push(Project::new("heiko", "heiko", []));
    let mut state = RuneShellState::new_workspace(390.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    state.navigate_workspace(Route::Active);
    let runner = RuneScreenRunner::new(state, (390.0, 844.0));
    assert!(ids(&runner).iter().any(|id| id == "active-empty"));
}

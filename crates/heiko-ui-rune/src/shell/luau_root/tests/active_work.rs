use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_plugin::ProjectId;
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
    view::{Item, RunStatus, RunView},
    workspace::WorkspaceEvent,
};

use super::*;

const ACTIVE_ROOT: &str = r#"
local ui = require("heiko").ui
local active_work = require("active-work")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.active_work then
        return active_work.render(window.active_work, window, nav)
    end
    return ui.stack({ body })
end }
"#;

const TRANSCRIPT_SECRET: &str =
    "SUPER_SECRET_TRANSCRIPT_BODY_SHOULD_NEVER_LEAK";

fn install_active_work_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), ACTIVE_ROOT.into()),
                (
                    "active-work".into(),
                    include_str!(
                        "../../../../../../client/default/src/active-work.luau"
                    )
                    .into(),
                ),
            ]
            .into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
}

fn two_project_catalog(hide_docbert: bool) -> Catalog {
    let mut catalog = Catalog::default();
    catalog.projects.push(Project::new("heiko", "heiko", []));
    let mut docbert = Project::new("docbert", "docbert", []);
    docbert.hidden = hide_docbert;
    catalog.projects.push(docbert);
    catalog
}

fn make_run(
    id: &str,
    title: &str,
    project: &str,
    issue: Option<&str>,
    status: RunStatus,
    with_unread_reply: bool,
) -> RunView {
    let mut run = RunView::new(RunId(id.into()), title, "coder", "model");
    run.project = ProjectId::from(project);
    run.issue = issue.map(str::to_owned);
    run.status = status;
    run.items.push(Item::User(TRANSCRIPT_SECRET.into()));
    if with_unread_reply {
        run.items
            .push(Item::Text(format!("reply:{TRANSCRIPT_SECRET}")));
    }
    run
}

fn active_handle(live: &Mutex<Live>, key: &str) -> Handle {
    let live = live.lock().unwrap();
    let current = live.rendered.as_ref().unwrap();
    live.registry
        .handle(
            current.mount,
            &heiko_ui_client::binding::LocalControl {
                key: NodeKey(key.to_owned()),
                entity: None,
            },
        )
        .unwrap_or_else(|| panic!("missing active work control {key:?}"))
}

fn has_control(live: &Mutex<Live>, key: &str) -> bool {
    let live = live.lock().unwrap();
    let Some(current) = live.rendered.as_ref() else {
        return false;
    };
    live.registry
        .handle(
            current.mount,
            &heiko_ui_client::binding::LocalControl {
                key: NodeKey(key.to_owned()),
                entity: None,
            },
        )
        .is_some()
}

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    runner
        .elements()
        .into_iter()
        .any(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn text_position(runner: &RuneScreenRunner, needle: &str) -> usize {
    runner
        .elements()
        .into_iter()
        .position(|el| !el.exiting && el.text.as_deref() == Some(needle))
        .unwrap_or_else(|| panic!("missing text {needle:?}"))
}

fn setup_seeded_runner(width: f32) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = RuneShellState::new_workspace(width);
    state.window_size = (width, 900.0);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(two_project_catalog(false))),
        1,
    );
    // Seed identical titles across two projects covering all three lanes:
    // NeedsYou (docbert-wait), Working (heiko-work, docbert-work), Idle (heiko-idle, docbert-idle).
    for run in [
        make_run(
            "docbert-wait",
            "Duplicate title",
            "docbert",
            Some("#42"),
            RunStatus::Finished(StopReason::Error("failed".into())),
            true,
        ),
        make_run(
            "heiko-work",
            "Duplicate title",
            "heiko",
            Some("#10"),
            RunStatus::Running,
            false,
        ),
        make_run(
            "docbert-work",
            "Duplicate title",
            "docbert",
            None,
            RunStatus::Running,
            false,
        ),
        make_run(
            "heiko-idle",
            "Duplicate title",
            "heiko",
            None,
            RunStatus::Finished(StopReason::Stop),
            false,
        ),
        make_run(
            "docbert-idle",
            "Duplicate title",
            "docbert",
            Some("#99"),
            RunStatus::Finished(StopReason::Stop),
            false,
        ),
    ] {
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
    }
    state.select_workspace_project(&ProjectId::from("heiko"));
    state.navigate_workspace(Route::Active);
    state.take_workspace_events();
    install_active_work_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("active work root should be installed")
    };
    let live = live.clone();
    (runner, live)
}

#[test]
fn client_active_work_preserves_order_owner_actions_and_cross_project_navigation_on_desktop_and_phone()
 {
    for width in [1440.0_f32, 390.0_f32] {
        let (mut runner, live) = setup_seeded_runner(width);
        assert!(runner.overflow_boxes().is_empty(), "width={width}");

        // Active contribution owner is heiko-default-root/window with body_adapter == false.
        assert!(has_key(&runner, "luau-window-root"));
        assert!(!has_key(&runner, "legacy-root-body"));
        match runner.root() {
            Choice::Installed(id) => {
                assert_eq!(id.package.as_str(), "heiko-default-root");
                assert_eq!(id.contribution.as_str(), "window");
            }
            Choice::Bundled => panic!("expected installed default root"),
        }

        // Verify waiting -> working -> idle lane order and project/issue context.
        assert!(
            text_position(&runner, "Needs you (1)")
                < text_position(&runner, "Working (2)"),
            "width={width}"
        );
        assert!(
            text_position(&runner, "Working (2)")
                < text_position(&runner, "Idle (2)"),
            "width={width}"
        );
        text_position(&runner, "docbert · #42");
        text_position(&runner, "heiko · #10");
        text_position(&runner, "docbert · #99");

        // Move heiko-work to waiting (Interrupted -> NeedsYou) and confirm order updates.
        runner.state_mut().apply_host_update(
            &HostUpdate::Run(Box::new(make_run(
                "heiko-work",
                "Duplicate title",
                "heiko",
                Some("#10"),
                RunStatus::Interrupted,
                false,
            ))),
            3,
        );
        runner.invalidate();
        runner.settle();
        assert!(
            text_position(&runner, "Needs you (2)")
                < text_position(&runner, "Working (1)"),
            "heiko-work moved to Needs you at width={width}"
        );

        // Stop the remaining live run and verify exact Cancel action.
        let stop = active_handle(&live, "active-stop-docbert-work");
        live.lock().unwrap().press(runner.state_mut(), stop);
        let stop_events = runner.state_mut().take_workspace_events();
        assert!(
            stop_events.iter().any(|ev| matches!(
                ev,
                WorkspaceEvent::Cancel { run } if run.0.as_ref() == "docbert-work"
            )),
            "expected Cancel for docbert-work, got {stop_events:?}"
        );

        // Open docbert-idle by its semantic ID (even though all titles are identical!).
        runner.invalidate();
        runner.settle();
        let open = active_handle(&live, "active-run-docbert-idle");
        live.lock().unwrap().press(runner.state_mut(), open);

        let (route, project, back_stack) =
            runner.state().with_workspace(|ws| {
                (
                    ws.route().clone(),
                    ws.project.clone(),
                    ws.back_stack().cloned().collect::<Vec<_>>(),
                )
            });
        assert_eq!(route, Route::Run(RunId("docbert-idle".into())));
        assert_eq!(project, Some(ProjectId::from("docbert")));
        assert_eq!(back_stack.last(), Some(&Route::Active));

        // Navigating to NewRun inherits the opened run's project (`docbert`).
        runner.state_mut().navigate_workspace(Route::NewRun);
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::NewRun
        );
        assert_eq!(
            runner.state().with_workspace(|ws| ws.project.clone()),
            Some(ProjectId::from("docbert"))
        );

        // Back history returns through Run -> Active.
        runner.state_mut().update_workspace(|ws| ((), ws.go_back()));
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Run(RunId("docbert-idle".into()))
        );
        runner.state_mut().update_workspace(|ws| ((), ws.go_back()));
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Active
        );
    }
}

#[test]
fn client_active_work_rejects_stale_rows_after_close_or_project_hide_and_omits_transcripts()
 {
    let (mut runner, live) = setup_seeded_runner(1440.0);

    // 1. Confirm serialized projection omits transcript items completely.
    let projected = runner.state().with_workspace(|ws| {
        crate::shell::luau_root::active_work::ActiveWork::capture(
            runner.state(),
            ws,
        )
        .expect("active work projection")
    });
    let json = serde_json::to_string(&projected.view).unwrap();
    assert!(
        !json.contains(TRANSCRIPT_SECRET),
        "projection must omit transcripts: {json}"
    );

    // 2. Capture stale handle for docbert-wait, then close it during refresh.
    let stale_closed_open = active_handle(&live, "active-run-docbert-wait");
    let close_btn = active_handle(&live, "active-close-docbert-wait");
    live.lock().unwrap().press(runner.state_mut(), close_btn);
    let close_events = runner.state_mut().take_workspace_events();
    assert!(
        close_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::CloseRun { run, class_a: Some(_) }
                if run.0.as_ref() == "docbert-wait"
        )),
        "expected CloseRun for docbert-wait, got {close_events:?}"
    );

    // Stale open handle cannot navigate or select docbert.
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_closed_open);
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Active
    );
    assert_eq!(
        runner.state().with_workspace(|ws| ws.project.clone()),
        Some(ProjectId::from("heiko"))
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // 3. A late status update cannot resurrect the closed row or emit navigation.
    runner.state_mut().apply_host_update(
        &HostUpdate::Run(Box::new(make_run(
            "docbert-wait",
            "Duplicate title",
            "docbert",
            Some("#42"),
            RunStatus::Running,
            false,
        ))),
        10,
    );
    runner.invalidate();
    runner.settle();
    assert!(
        !has_control(&live, "active-run-docbert-wait"),
        "late status update must not resurrect closed row"
    );
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Active
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // 4. Capture stale handle for docbert-idle, then hide docbert project during refresh.
    let stale_hidden_open = active_handle(&live, "active-run-docbert-idle");
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(two_project_catalog(true))),
        11,
    );
    // Pressing the stale handle before settle cannot select docbert or adjacent heiko run.
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_hidden_open);
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Active
    );
    assert_eq!(
        runner.state().with_workspace(|ws| ws.project.clone()),
        Some(ProjectId::from("heiko"))
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    runner.invalidate();
    runner.settle();
    assert!(!has_control(&live, "active-run-docbert-idle"));
    assert!(!has_control(&live, "active-run-docbert-work"));
    assert!(has_control(&live, "active-run-heiko-work"));
}

#[test]
fn client_active_work_renders_empty_state_when_no_runs_are_open() {
    let mut state = RuneShellState::new_workspace(1440.0);
    state.window_size = (1440.0, 900.0);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(two_project_catalog(false))),
        1,
    );
    state.select_workspace_project(&ProjectId::from("heiko"));
    state.navigate_workspace(Route::Active);
    state.take_workspace_events();
    install_active_work_root(&mut state);
    let runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    assert!(runner.overflow_boxes().is_empty());
    assert!(has_key(&runner, "luau-window-root"));
    assert!(!has_key(&runner, "legacy-root-body"));
    text_position(&runner, "No run is open in any project.");
}

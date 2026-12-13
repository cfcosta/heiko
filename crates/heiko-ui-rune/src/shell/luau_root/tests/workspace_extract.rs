use heiko_agent::tool::RunId;
use heiko_ui_data::diff::ChangeKind;
use heiko_ui_state::{
    project_workspace::{
        ProjectWorkspaceDirtyFile,
        ProjectWorkspaceIntent,
        ProjectWorkspaceRun,
        ProjectWorkspaceSnapshot,
        WorkspaceOperation,
        WorkspaceRunStatus,
    },
    route::Route,
    view::RunView,
};

use super::*;

const EXTRACT_ROOT: &str = r#"
local ui = require("heiko").ui
local workspace_extract = require("workspace-extract")
return ui.root { id = "window", render = function(window, nav, body, _children)
    if window.workspace_extract then
        return workspace_extract.render(window.workspace_extract, window, nav)
    end
    return ui.stack({ body })
end }
"#;

fn install_workspace_extract_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), EXTRACT_ROOT.into()),
                (
                    "workspace-extract".into(),
                    include_str!(
                        "../../../../../../client/default/src/workspace-extract.luau"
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

fn dirty_snapshot(
    project: &str,
    revision: u64,
    dirty_files: Vec<ProjectWorkspaceDirtyFile>,
) -> ProjectWorkspaceSnapshot {
    let dirty_added = dirty_files.iter().map(|f| f.added).sum();
    let dirty_removed = dirty_files.iter().map(|f| f.removed).sum();
    ProjectWorkspaceSnapshot {
        project: project.into(),
        revision,
        repo_names: vec!["api".into(), "web".into()],
        runs: vec![ProjectWorkspaceRun {
            run: RunId("run-alpha".into()),
            title: "Retry backoff".into(),
            status: WorkspaceRunStatus::InProgress,
            running: false,
            excluded: false,
            touched_repos: vec!["api".into()],
            conflicted: false,
        }],
        dirty_files,
        dirty_added,
        dirty_removed,
        ..Default::default()
    }
}

fn default_dirty_files() -> Vec<ProjectWorkspaceDirtyFile> {
    vec![ProjectWorkspaceDirtyFile {
        repo: "api".into(),
        path: "src/retry.rs".into(),
        kind: ChangeKind::Modified,
        added: 8,
        removed: 2,
        diff: None,
    }]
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

fn extract_handle(live: &Mutex<Live>, key: &str) -> Handle {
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
        .unwrap()
}

fn button_by_label(
    runner: &RuneScreenRunner,
    label: &str,
) -> Option<rune::ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting && el.role == "button" && el.label.as_deref() == Some(label)
    })
}

fn click_label(runner: &mut RuneScreenRunner, label: &str) {
    let el = button_by_label(runner, label)
        .unwrap_or_else(|| panic!("missing button {label:?}"));
    let key = el.key.expect("button key");
    runner.click(&key).unwrap();
}

fn seed_extracted_run(
    runner: &mut RuneScreenRunner,
    project: &str,
    run_id: &str,
    title: &str,
    request: &str,
    now_nanos: u64,
) {
    let mut run = RunView::new(RunId(run_id.into()), title, "coder", "model")
        .in_project(project, project);
    run.fork_request = Some(request.to_owned());
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(run)), now_nanos);
    runner.invalidate();
    runner.settle();
}

fn setup_runner(
    width: f32,
    snap: ProjectWorkspaceSnapshot,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = workspace(width);
    install_workspace_extract_root(&mut state);
    state.navigate_workspace(Route::Workspace);
    state.apply_host_update(&HostUpdate::ProjectWorkspace(Box::new(snap)), 0);
    state.take_workspace_events();
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("workspace extract root should be installed")
    };
    let live = Arc::clone(live);
    (runner, live)
}

#[test]
fn client_workspace_extract_correlates_peer_run_and_preserves_edits_on_failure()
{
    let (mut runner, live) =
        setup_runner(1440.0, dirty_snapshot("work", 1, default_dirty_files()));

    // Pure render emits zero events and owns the workspace without legacy-root-body.
    assert!(runner.state_mut().take_workspace_events().is_empty());
    let ActiveRoot::Installed { id, .. } = &runner.state().window_root else {
        panic!("expected installed Luau root");
    };
    assert_eq!(id.package.as_str(), "heiko-default-root");
    assert_eq!(id.contribution.as_str(), "window");
    {
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        assert!(
            !super::frame_has_key(
                rendered.frame.plan.root(),
                "legacy-root-body"
            ),
            "workspace extract slice should not fall back to legacy-root-body"
        );
    }

    // Seed a typed commit title so we can verify failure preserves it and local edits.
    let expected_title = "Clamp server retry-after to policy bounds";
    runner.state_mut().dispatch_project_workspace(
        ProjectWorkspaceIntent::EditCommitTitle(expected_title.into()),
    );
    runner.state_mut().take_workspace_events();
    runner.invalidate();
    runner.settle();

    let expected_model = runner.state().active_model_choice();
    assert!(has_control(&live, "ws-btn-start-new-run"));

    // Attempt 1: Start extraction, deliver an unrelated peer run, then reject.
    click_label(&mut runner, "Create run from changes");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    let first_request = match &events[0] {
        WorkspaceEvent::StartRunFromWorkspace {
            project,
            title,
            model,
            request,
        } => {
            assert_eq!(project.0, "work");
            assert_eq!(title, expected_title);
            assert_eq!(model, &expected_model);
            let req = request.clone().expect("correlated request id");
            assert!(!req.is_empty());
            req
        }
        other => panic!("expected StartRunFromWorkspace, got {other:?}"),
    };

    // Pending disables the Start button and shows handoff feedback.
    assert!(!has_control(&live, "ws-btn-start-new-run"));
    assert!(runner.elements().iter().any(|el| {
        el.text.as_deref() == Some("Creating run from changes\u{2026}")
    }));

    // Unrelated peer run must not navigate away or settle the pending extraction.
    seed_extracted_run(
        &mut runner,
        "work",
        "peer",
        expected_title,
        "foreign",
        10,
    );
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Workspace
    );
    assert!(!has_control(&live, "ws-btn-start-new-run"));
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Deliver matching rejection -> surfaces error, re-enables Start, preserves title & edits.
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspaceRejected {
            project: "work".into(),
            operation: WorkspaceOperation::Extract,
            request: first_request.clone(),
            error: "workspace locked".into(),
        },
        20,
    );
    runner.invalidate();
    runner.settle();

    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Workspace
    );
    assert!(runner.elements().iter().any(|el| {
        el.text
            .as_deref()
            .is_some_and(|t| t.contains("workspace locked"))
    }));
    assert!(has_control(&live, "ws-btn-start-new-run"));
    let vm_after_fail = crate::workspace_screen::view_model_for(runner.state());
    assert_eq!(vm_after_fail.commit_title, expected_title);
    assert_eq!(vm_after_fail.dirty_files.len(), 1);
    assert_eq!(vm_after_fail.dirty_files[0].path, "src/retry.rs");

    // Attempt 2: Retry extraction, deliver another peer run first, then matching run -> navigates.
    click_label(&mut runner, "Create run from changes");
    let retry_events = runner.state_mut().take_workspace_events();
    assert_eq!(retry_events.len(), 1);
    let second_request = match &retry_events[0] {
        WorkspaceEvent::StartRunFromWorkspace {
            project,
            title,
            model,
            request,
        } => {
            assert_eq!(project.0, "work");
            assert_eq!(title, expected_title);
            assert_eq!(model, &expected_model);
            let req = request.clone().expect("retry request id");
            assert_ne!(req, first_request, "retry must use a fresh request id");
            req
        }
        other => panic!("expected retry StartRunFromWorkspace, got {other:?}"),
    };

    // Unrelated peer run still ignored.
    seed_extracted_run(
        &mut runner,
        "work",
        "peer-2",
        expected_title,
        "foreign-2",
        30,
    );
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Workspace
    );

    // Matching run arrives -> navigates straight to Route::Run("ours") with zero extra events.
    seed_extracted_run(
        &mut runner,
        "work",
        "ours",
        expected_title,
        &second_request,
        40,
    );
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Run(RunId("ours".into()))
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Returning to Workspace shows the Created handoff strip and Open run navigates back.
    runner.state_mut().navigate_workspace(Route::Workspace);
    runner.invalidate();
    runner.settle();
    assert!(has_control(&live, "ws-extract-open-run"));
    click_label(&mut runner, "Open run");
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Run(RunId("ours".into()))
    );
}

#[test]
fn client_workspace_extract_ignores_stale_project_or_earlier_attempt_and_dedups_press()
 {
    let (mut runner, live) =
        setup_runner(1440.0, dirty_snapshot("work", 1, default_dirty_files()));

    // Capture the Start handle and press it twice -> second press is deduped.
    let start_handle = extract_handle(&live, "ws-btn-start-new-run");
    live.lock().unwrap().press(runner.state_mut(), start_handle);
    live.lock().unwrap().press(runner.state_mut(), start_handle);
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(
        events.len(),
        1,
        "repeated press on the same handle must emit only one StartRunFromWorkspace"
    );
    let first_request = match &events[0] {
        WorkspaceEvent::StartRunFromWorkspace { request, .. } => {
            request.clone().expect("first request id")
        }
        other => panic!("expected StartRunFromWorkspace, got {other:?}"),
    };
    runner.invalidate();
    runner.settle();

    // Reject attempt 1 so we can start attempt 2, then deliver attempt 1's late run.
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspaceRejected {
            project: "work".into(),
            operation: WorkspaceOperation::Extract,
            request: first_request.clone(),
            error: "timeout".into(),
        },
        10,
    );
    runner.invalidate();
    runner.settle();

    click_label(&mut runner, "Create run from changes");
    let attempt2_events = runner.state_mut().take_workspace_events();
    assert_eq!(attempt2_events.len(), 1);
    let second_request = match &attempt2_events[0] {
        WorkspaceEvent::StartRunFromWorkspace { request, .. } => {
            request.clone().expect("second request id")
        }
        other => panic!("expected StartRunFromWorkspace, got {other:?}"),
    };
    assert_ne!(second_request, first_request);

    // Late run for attempt 1 must NOT hijack navigation or settle attempt 2.
    seed_extracted_run(
        &mut runner,
        "work",
        "run-attempt-1",
        "Late attempt 1",
        &first_request,
        20,
    );
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Workspace
    );
    assert!(
        !has_control(&live, "ws-btn-start-new-run"),
        "attempt 2 must remain pending after late attempt 1 reply"
    );

    // Late rejection for attempt 1 must also NOT settle attempt 2.
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspaceRejected {
            project: "work".into(),
            operation: WorkspaceOperation::Extract,
            request: first_request,
            error: "stale failure".into(),
        },
        25,
    );
    runner.invalidate();
    runner.settle();
    assert!(
        !has_control(&live, "ws-btn-start-new-run"),
        "stale rejection for attempt 1 must not unlock attempt 2"
    );

    // Switch projects to "home" before attempt 2 returns -> attempt 2's run
    // must NOT hijack navigation while viewing "home".
    runner.state_mut().select_workspace_project(&"home".into());
    runner.state_mut().navigate_workspace(Route::Workspace);
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(ProjectWorkspaceSnapshot {
            project: "home".into(),
            revision: 1,
            repo_names: vec!["docs".into()],
            ..Default::default()
        })),
        30,
    );
    runner.state_mut().take_workspace_events();
    runner.invalidate();
    runner.settle();

    // Unavailable clean workspace on "home" has no Start button.
    assert!(!has_control(&live, "ws-btn-start-new-run"));

    // Deliver attempt 2's run for "work" while active project is "home".
    seed_extracted_run(
        &mut runner,
        "work",
        "run-attempt-2",
        "Completed on work",
        &second_request,
        40,
    );
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Workspace,
        "completed extraction for old project must not hijack navigation on new project"
    );
    assert_eq!(
        runner.state().with_workspace(|ws| ws.active_project_id()),
        Some("home".into())
    );
    assert!(
        !has_control(&live, "ws-extract-open-run"),
        "old project's Created handoff must not appear on newly selected project"
    );
}

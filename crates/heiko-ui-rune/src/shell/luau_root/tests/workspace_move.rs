use heiko_agent::tool::RunId;
use heiko_ui_data::diff::ChangeKind;
use heiko_ui_state::{
    project_workspace::{
        ProjectWorkspaceDirtyFile,
        ProjectWorkspaceIntent,
        ProjectWorkspaceRun,
        ProjectWorkspaceSnapshot,
        QueuedWorkspaceRoute,
        WorkspaceDependencyBlock,
        WorkspaceOperation,
        WorkspaceRunStatus,
    },
    route::Route,
};

use super::*;

const MOVE_ROOT: &str = r#"
local ui = require("heiko").ui
local workspace_move = require("workspace-move")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.workspace_move then
        return workspace_move.render(window.workspace_move, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

fn install_workspace_move_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), MOVE_ROOT.into()),
                (
                    "workspace-move".into(),
                    include_str!(
                        "../../../../../../client/default/src/workspace-move.luau"
                    )
                    .into(),
                ),
                (
                    "workspace-extract".into(),
                    include_str!(
                        "../../../../../../client/default/src/workspace-extract.luau"
                    )
                    .into(),
                ),
                (
                    "workspace-discard".into(),
                    include_str!(
                        "../../../../../../client/default/src/workspace-discard.luau"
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
    runs: Vec<ProjectWorkspaceRun>,
    dirty_files: Vec<ProjectWorkspaceDirtyFile>,
) -> ProjectWorkspaceSnapshot {
    let dirty_added = dirty_files.iter().map(|f| f.added).sum();
    let dirty_removed = dirty_files.iter().map(|f| f.removed).sum();
    ProjectWorkspaceSnapshot {
        project: project.into(),
        revision,
        repo_names: vec!["api".into(), "web".into()],
        runs,
        dirty_files,
        dirty_added,
        dirty_removed,
        ..Default::default()
    }
}

fn default_runs() -> Vec<ProjectWorkspaceRun> {
    vec![
        ProjectWorkspaceRun {
            run: RunId("run-alpha".into()),
            title: "Retry backoff".into(),
            status: WorkspaceRunStatus::InProgress,
            running: false,
            excluded: false,
            touched_repos: vec!["api".into()],
            conflicted: false,
        },
        ProjectWorkspaceRun {
            run: RunId("run-beta".into()),
            title: "Web header".into(),
            status: WorkspaceRunStatus::InReview,
            running: false,
            excluded: false,
            touched_repos: vec!["web".into()],
            conflicted: false,
        },
    ]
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

fn move_handle(live: &Mutex<Live>, key: &str) -> Handle {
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

fn setup_runner(
    width: f32,
    snap: ProjectWorkspaceSnapshot,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = workspace(width);
    install_workspace_move_root(&mut state);
    state.navigate_workspace(Route::Workspace);
    state.apply_host_update(&HostUpdate::ProjectWorkspace(Box::new(snap)), 0);
    state.dispatch_project_workspace(ProjectWorkspaceIntent::PickTargetRun(
        RunId("run-alpha".into()),
    ));
    state.dispatch_project_workspace(ProjectWorkspaceIntent::EditCommitTitle(
        "Clamp retry backoff".into(),
    ));
    state.take_workspace_events();
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("workspace move root should be installed")
    };
    let live = Arc::clone(live);
    (runner, live)
}

#[test]
fn client_workspace_move_emits_exact_move_extract_dependency_and_discard_payloads()
 {
    let (mut runner, live) = setup_runner(
        1440.0,
        dirty_snapshot("work", 1, default_runs(), default_dirty_files()),
    );

    // Active owner is heiko-default-root/window with zero legacy fallback and zero initial events.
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
            "workspace move route should not fall back to legacy-root-body"
        );
    }

    assert!(has_control(&live, "ws-pick-target-run-beta"));
    assert!(has_control(&live, "ws-btn-move-to-run"));
    assert!(has_control(&live, "ws-btn-start-new-run"));
    assert!(has_control(&live, "ws-btn-discard"));
    assert!(has_control(&live, "ws-dirty-open-api/src/retry.rs"));

    // Pick second target and click Move to run -> exact MoveWorkspaceToRun payload.
    click_label(&mut runner, "Target Web header");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    click_label(&mut runner, "Move to Web header");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    let request = match &events[0] {
        WorkspaceEvent::MoveWorkspaceToRun {
            project,
            target_run,
            title,
            request,
        } => {
            assert_eq!(project.0, "work");
            assert_eq!(target_run.0.as_ref(), "run-beta");
            assert_eq!(title, "Clamp retry backoff");
            request.clone().expect("correlated request id")
        }
        other => panic!("expected MoveWorkspaceToRun, got {other:?}"),
    };

    // Reject move, then StartNewRun -> exact StartRunFromWorkspace payload.
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspaceRejected {
            project: "work".into(),
            operation: WorkspaceOperation::Move,
            request,
            error: "busy".into(),
        },
        0,
    );
    runner.invalidate();
    runner.settle();

    click_label(&mut runner, "Create run from changes");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    let extract_req = match &events[0] {
        WorkspaceEvent::StartRunFromWorkspace {
            project,
            title,
            request,
            ..
        } => {
            assert_eq!(project.0, "work");
            assert_eq!(title, "Clamp retry backoff");
            request.clone().expect("correlated extract request id")
        }
        other => panic!("expected StartRunFromWorkspace, got {other:?}"),
    };

    // Reject extract and surface a dependency block -> Fork emits ForkRunFromWorkspaceDependency.
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspaceRejected {
            project: "work".into(),
            operation: WorkspaceOperation::Extract,
            request: extract_req,
            error: "blocked".into(),
        },
        0,
    );
    let mut dep_snap =
        dirty_snapshot("work", 2, default_runs(), default_dirty_files());
    dep_snap.dependency_block = Some(WorkspaceDependencyBlock {
        blocking_runs: vec![RunId("run-alpha".into())],
        paths: vec!["api/src/retry.rs".into()],
        commit_title: "Fallback title".into(),
    });
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(dep_snap)),
        0,
    );
    runner.invalidate();
    runner.settle();

    click_label(&mut runner, "Fork from Retry backoff");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    match &events[0] {
        WorkspaceEvent::ForkRunFromWorkspaceDependency {
            project,
            parent_run,
            title,
            ..
        } => {
            assert_eq!(project.0, "work");
            assert_eq!(parent_run.0.as_ref(), "run-alpha");
            assert_eq!(title, "Clamp retry backoff");
        }
        other => {
            panic!("expected ForkRunFromWorkspaceDependency, got {other:?}")
        }
    }

    // Discard confirmation flow -> exact DiscardWorkspaceEdits payload.
    click_label(&mut runner, "Discard");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    click_label(&mut runner, "Confirm discard");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    match &events[0] {
        WorkspaceEvent::DiscardWorkspaceEdits { project, expected } => {
            assert_eq!(project.0, "work");
            let scope = expected.as_ref().expect("discard scope");
            assert_eq!(scope.dirty_files.len(), 1);
            assert_eq!(scope.dirty_files[0].1, "src/retry.rs");
        }
        other => panic!("expected DiscardWorkspaceEdits, got {other:?}"),
    }
}

#[test]
fn client_workspace_move_rejects_dropped_target_stale_discard_and_resize_emits_zero()
 {
    let (mut runner, live) = setup_runner(
        1440.0,
        dirty_snapshot("work", 1, default_runs(), default_dirty_files()),
    );

    // Capture handle for Move to run-alpha before run-alpha is dropped.
    let stale_move = move_handle(&live, "ws-btn-move-to-run");
    let remaining_runs = vec![default_runs().pop().unwrap()];
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(dirty_snapshot(
            "work",
            2,
            remaining_runs.clone(),
            default_dirty_files(),
        ))),
        0,
    );
    live.lock().unwrap().press(runner.state_mut(), stale_move);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale MoveToRun binding must be rejected after target is dropped"
    );

    // Confirm discard invalidates when dirty files change before confirm press.
    runner.invalidate();
    runner.settle();
    click_label(&mut runner, "Discard");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(button_by_label(&runner, "Confirm discard").is_some());
    let changed_files = vec![ProjectWorkspaceDirtyFile {
        repo: "api".into(),
        path: "src/newer.rs".into(),
        kind: ChangeKind::Added,
        added: 3,
        removed: 0,
        diff: None,
    }];
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(dirty_snapshot(
            "work",
            3,
            remaining_runs.clone(),
            changed_files.clone(),
        ))),
        0,
    );
    let _ = runner.click("ws-btn-confirm-discard");
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale ConfirmDiscard must be rejected after dirty files change"
    );

    // Resize desktop <-> phone emits zero events, preserves commit title, and
    // exposes phone queued slip cancel without editor actions.
    let mut queued_snap =
        dirty_snapshot("work", 4, remaining_runs, changed_files);
    queued_snap.queued_route = Some(QueuedWorkspaceRoute {
        target_run: RunId("run-beta".into()),
        commit_title: "Clamp retry backoff".into(),
        file_count: 1,
    });
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(queued_snap)),
        0,
    );
    runner.state_mut().take_workspace_events();

    runner.resize(390.0, 844.0);
    runner.settle();
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "resizing desktop -> phone must emit zero events"
    );
    assert_eq!(
        runner.state().workspace_commit_title.edit.text,
        "Clamp retry backoff"
    );
    assert!(!has_control(&live, "ws-dirty-open-api/src/newer.rs"));
    assert!(has_control(&live, "ws-routing-cancel-queued"));

    runner.resize(1440.0, 900.0);
    runner.settle();
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "resizing phone -> desktop must emit zero events"
    );
    assert_eq!(
        runner.state().workspace_commit_title.edit.text,
        "Clamp retry backoff"
    );
    assert!(has_control(&live, "ws-dirty-open-api/src/newer.rs"));
}

use heiko_agent::tool::RunId;
use heiko_ui_state::{
    models::Effort,
    project_workspace::{
        ConflictResolutionState,
        ManualConflictChoice,
        ProjectWorkspaceConflict,
        ProjectWorkspaceRun,
        ProjectWorkspaceSnapshot,
        WorkspaceRunStatus,
    },
    route::Route,
};

use super::*;

const CONFLICTS_ROOT: &str = r#"
local ui = require("heiko").ui
local workspace_conflicts = require("workspace-conflicts")
return ui.root { id = "window", render = function(window, nav, body)
    if window.workspace_conflicts then
        return workspace_conflicts.render(window.workspace_conflicts, window, nav)
    end
    return ui.stack({ body })
end }
"#;

fn install_workspace_conflicts_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), CONFLICTS_ROOT.into()),
                (
                    "workspace-conflicts".into(),
                    include_str!(
                        "../../../../../../client/default/src/workspace-conflicts.luau"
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

fn two_repo_conflicts_snapshot(
    project: &str,
    revision: u64,
    resolving_with_agent: bool,
    last_notice: Option<&str>,
) -> ProjectWorkspaceSnapshot {
    ProjectWorkspaceSnapshot {
        project: project.into(),
        revision,
        repo_names: vec!["api".into(), "web".into()],
        runs: vec![
            ProjectWorkspaceRun {
                run: RunId("run-alpha".into()),
                title: "Retry backoff".into(),
                status: WorkspaceRunStatus::InProgress,
                running: false,
                excluded: false,
                touched_repos: vec!["api".into(), "web".into()],
                conflicted: true,
            },
            ProjectWorkspaceRun {
                run: RunId("run-beta".into()),
                title: "Rotation jitter".into(),
                status: WorkspaceRunStatus::InReview,
                running: false,
                excluded: false,
                touched_repos: vec!["api".into(), "web".into()],
                conflicted: true,
            },
        ],
        conflicts: vec![
            ProjectWorkspaceConflict {
                repo: "api".into(),
                path: "src/retry.rs".into(),
                colliding_runs: vec![
                    RunId("run-alpha".into()),
                    RunId("run-beta".into()),
                ],
                resolution_state: ConflictResolutionState::ReadyToApply,
                diff: None,
            },
            ProjectWorkspaceConflict {
                repo: "web".into(),
                path: "src/retry.rs".into(),
                colliding_runs: vec![RunId("run-beta".into())],
                resolution_state:
                    ConflictResolutionState::MarkerlessNeedsChoice,
                diff: None,
            },
        ],
        resolving_with_agent,
        last_notice: last_notice.map(str::to_owned),
        ..Default::default()
    }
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

fn conflict_handle(live: &Mutex<Live>, key: &str) -> Handle {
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

fn setup_runner(
    width: f32,
    snap: ProjectWorkspaceSnapshot,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = workspace(width);
    install_workspace_conflicts_root(&mut state);
    state.navigate_workspace(Route::Workspace);
    state.apply_host_update(&HostUpdate::ProjectWorkspace(Box::new(snap)), 0);
    state.take_workspace_events();
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("workspace conflicts root should be installed")
    };
    let live = Arc::clone(live);
    (runner, live)
}

#[test]
fn client_workspace_conflicts_binds_matching_paths_across_repos_and_model() {
    let (mut runner, live) = setup_runner(
        1440.0,
        two_repo_conflicts_snapshot("work", 1, false, None),
    );

    // Pure render emits zero commands and owns the conflicts surface without legacy fallback.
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
            "workspace conflicts should not fall back to legacy-root-body"
        );
    }

    // Matching filenames in two repos get distinct keyed controls.
    assert!(has_control(&live, "ws-conflict-apply-api:src/retry.rs"));
    assert!(has_control(&live, "ws-conflict-keep-web:src/retry.rs"));
    assert!(has_control(&live, "ws-conflict-delete-web:src/retry.rs"));
    assert!(has_control(&live, "ws-conflict-open-api:src/retry.rs"));
    assert!(has_control(&live, "ws-conflict-open-web:src/retry.rs"));
    assert!(has_control(&live, "ws-conflicts-resolve-agent"));

    // Apply working copy resolution on api/src/retry.rs -> exact payload, never optimistically removed.
    let apply_api =
        conflict_handle(&live, "ws-conflict-apply-api:src/retry.rs");
    live.lock().unwrap().press(runner.state_mut(), apply_api);
    assert_eq!(
        runner.state_mut().take_workspace_events(),
        vec![WorkspaceEvent::ApplyManualWorkspaceResolution {
            project: "work".into(),
            repo: "api".into(),
            path: "src/retry.rs".into(),
            choice: ManualConflictChoice::WorkingCopy,
        }]
    );
    runner.invalidate();
    runner.settle();
    assert!(
        has_control(&live, "ws-conflict-apply-api:src/retry.rs"),
        "conflict must remain visible until host snapshot resolves it"
    );

    // Markerless KeepPresent and Delete on web/src/retry.rs bind exact repo, path, and choice.
    let keep_web = conflict_handle(&live, "ws-conflict-keep-web:src/retry.rs");
    live.lock().unwrap().press(runner.state_mut(), keep_web);
    assert_eq!(
        runner.state_mut().take_workspace_events(),
        vec![WorkspaceEvent::ApplyManualWorkspaceResolution {
            project: "work".into(),
            repo: "web".into(),
            path: "src/retry.rs".into(),
            choice: ManualConflictChoice::KeepPresent,
        }]
    );

    runner.invalidate();
    runner.settle();
    let delete_web =
        conflict_handle(&live, "ws-conflict-delete-web:src/retry.rs");
    live.lock().unwrap().press(runner.state_mut(), delete_web);
    assert_eq!(
        runner.state_mut().take_workspace_events(),
        vec![WorkspaceEvent::ApplyManualWorkspaceResolution {
            project: "work".into(),
            repo: "web".into(),
            path: "src/retry.rs".into(),
            choice: ManualConflictChoice::Delete,
        }]
    );

    // Open in editor binds the exact repo + path.
    runner.invalidate();
    runner.settle();
    let open_web = conflict_handle(&live, "ws-conflict-open-web:src/retry.rs");
    live.lock().unwrap().press(runner.state_mut(), open_web);
    assert_eq!(
        runner.state_mut().take_workspace_events(),
        vec![WorkspaceEvent::OpenProjectInEditor {
            project: "work".into(),
            file: Some(("web".into(), "src/retry.rs".into())),
        }]
    );

    // Resolve with agent binds the active model choice.
    runner.invalidate();
    runner.settle();
    let expected_model = runner.state().active_model_choice();
    let resolve_agent = conflict_handle(&live, "ws-conflicts-resolve-agent");
    live.lock()
        .unwrap()
        .press(runner.state_mut(), resolve_agent);
    assert_eq!(
        runner.state_mut().take_workspace_events(),
        vec![WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
            project: "work".into(),
            model: expected_model,
        }]
    );

    // Phone layout hides desktop-only editor launch controls.
    let (_phone_runner, phone_live) = setup_runner(
        390.0,
        two_repo_conflicts_snapshot("work", 2, false, None),
    );
    assert!(!has_control(
        &phone_live,
        "ws-conflict-open-api:src/retry.rs"
    ));
    assert!(!has_control(
        &phone_live,
        "ws-conflict-open-web:src/retry.rs"
    ));
    assert!(has_control(
        &phone_live,
        "ws-conflict-apply-api:src/retry.rs"
    ));
}

#[test]
fn client_workspace_conflicts_rejects_stale_choices_after_refresh_resolution_or_model_change()
 {
    let (mut runner, live) = setup_runner(
        1440.0,
        two_repo_conflicts_snapshot("work", 1, false, None),
    );

    let stale_apply =
        conflict_handle(&live, "ws-conflict-apply-api:src/retry.rs");
    let stale_keep =
        conflict_handle(&live, "ws-conflict-keep-web:src/retry.rs");
    let stale_agent = conflict_handle(&live, "ws-conflicts-resolve-agent");

    // Changing selected model/effort invalidates the captured agent-resolve binding.
    runner.state_mut().selected_effort = Effort::High;
    live.lock().unwrap().press(runner.state_mut(), stale_agent);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale agent-resolve binding must be rejected after model choice changes"
    );

    // Refreshing the snapshot to a newer revision with a denial notice rejects stale handles
    // and keeps both the conflict and the local error visible.
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(two_repo_conflicts_snapshot(
            "work",
            2,
            true,
            Some("Could not apply resolution: conflict markers still present."),
        ))),
        0,
    );
    live.lock().unwrap().press(runner.state_mut(), stale_apply);
    live.lock().unwrap().press(runner.state_mut(), stale_keep);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale manual choices must be rejected after snapshot refresh"
    );

    runner.invalidate();
    runner.settle();
    assert!(
        !has_control(&live, "ws-conflicts-resolve-agent"),
        "resolve button must be disabled/absent while resolving_with_agent is true"
    );
    assert!(
        has_control(&live, "ws-conflict-apply-api:src/retry.rs"),
        "conflict must remain visible after host denial"
    );
    assert!(runner.elements().iter().any(|el| {
        el.text
            .as_deref()
            .is_some_and(|text| text.contains("conflict markers still present"))
    }));

    // Once the host resolves all conflicts, a previously captured handle is rejected.
    let stale_after_denial =
        conflict_handle(&live, "ws-conflict-apply-api:src/retry.rs");
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(ProjectWorkspaceSnapshot {
            project: "work".into(),
            revision: 3,
            repo_names: vec!["api".into(), "web".into()],
            ..Default::default()
        })),
        0,
    );
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_after_denial);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale choice must be rejected once host resolves conflicts"
    );
}

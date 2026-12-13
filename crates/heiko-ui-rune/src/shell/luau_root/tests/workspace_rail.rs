use heiko_agent::tool::RunId;
use heiko_ui_state::{
    project_workspace::{
        ProjectWorkspaceRun,
        ProjectWorkspaceSnapshot,
        WorkspaceOriginSync,
        WorkspaceRunStatus,
    },
    route::Route,
};

use super::*;

const RAIL_ROOT: &str = r#"
local ui = require("heiko").ui
local workspace_rail = require("workspace-rail")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.workspace_rail then
        return workspace_rail.render(window.workspace_rail, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

fn install_workspace_rail_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), RAIL_ROOT.into()),
                (
                    "workspace-rail".into(),
                    include_str!(
                        "../../../../../../client/default/src/workspace-rail.luau"
                    )
                    .into(),
                ),
                (
                    "workspace-diff".into(),
                    include_str!(
                        "../../../../../../client/default/src/workspace-diff.luau"
                    )
                    .into(),
                ),
                (
                    "workspace-conflicts".into(),
                    include_str!(
                        "../../../../../../client/default/src/workspace-conflicts.luau"
                    )
                    .into(),
                ),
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

fn multi_repo_snapshot(
    project: &str,
    revision: u64,
    repos: &[&str],
) -> ProjectWorkspaceSnapshot {
    ProjectWorkspaceSnapshot {
        project: project.into(),
        revision,
        repo_names: repos.iter().map(|name| (*name).to_owned()).collect(),
        runs: vec![
            ProjectWorkspaceRun {
                run: RunId("run-alpha".into()),
                title: "Retry backoff".into(),
                status: WorkspaceRunStatus::InProgress,
                running: true,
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
        ],
        repo_errors: vec![("web".into(), "fetch timed out".into())],
        origin_sync: WorkspaceOriginSync {
            up_to_date: false,
            behind_commits: 2,
            ..Default::default()
        },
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

fn rail_handle(live: &Mutex<Live>, key: &str) -> Handle {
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

#[derive(Default)]
struct FakeNativeAdapter {
    terminals: Vec<(String, Option<String>)>,
    editors: Vec<(String, Option<(String, String)>)>,
}

impl FakeNativeAdapter {
    fn drain(&mut self, runner: &mut RuneScreenRunner) -> Vec<WorkspaceEvent> {
        let events = runner.state_mut().take_workspace_events();
        for event in &events {
            match event {
                WorkspaceEvent::OpenProjectTerminal { project, repo } => {
                    self.terminals.push((project.0.clone(), repo.clone()));
                }
                WorkspaceEvent::OpenProjectInEditor { project, file } => {
                    self.editors.push((project.0.clone(), file.clone()));
                }
                _ => {}
            }
        }
        events
    }
}

fn setup_runner(
    width: f32,
    snap: ProjectWorkspaceSnapshot,
    remote: bool,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = workspace(width);
    if remote {
        state.use_remote_legacy_pages();
    }
    install_workspace_rail_root(&mut state);
    state.navigate_workspace(Route::Workspace);
    state.apply_host_update(&HostUpdate::ProjectWorkspace(Box::new(snap)), 0);
    state.take_workspace_events();
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("workspace rail root should be installed")
    };
    let live = Arc::clone(live);
    (runner, live)
}

#[test]
fn client_workspace_rail_multi_repo_exclude_refresh_and_terminal_adapter() {
    let (mut runner, live) = setup_runner(
        1440.0,
        multi_repo_snapshot("work", 1, &["api", "web"]),
        false,
    );
    let mut adapter = FakeNativeAdapter::default();

    // Pure render emits zero commands and owns the workspace without legacy-root-body.
    assert!(adapter.drain(&mut runner).is_empty());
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
            "workspace route should not fall back to legacy-root-body"
        );
    }

    // Selected project and IDs are present.
    assert_eq!(
        runner.state().with_workspace(|ws| ws.active_project_id()),
        Some("work".into())
    );
    assert!(has_control(&live, "ws-toggle-run-run-alpha"));
    assert!(has_control(&live, "ws-open-run-run-alpha"));
    assert!(has_control(&live, "ws-btn-retry-refresh"));
    assert!(has_control(&live, "ws-primary-terminal"));
    assert!(has_control(&live, "ws-btn-open-editor"));

    // Exclude a run -> exact SetRunWorkspaceExcluded event + optimistic pending state.
    click_label(&mut runner, "Exclude Retry backoff");
    let events = adapter.drain(&mut runner);
    assert_eq!(
        events,
        vec![WorkspaceEvent::SetRunWorkspaceExcluded {
            project: "work".into(),
            run: RunId("run-alpha".into()),
            excluded: true,
        }]
    );
    assert!(runner.elements().iter().any(|el| {
        el.text
            .as_deref()
            .is_some_and(|t| t.contains("excluded") && t.contains("updating"))
    }));

    // Refresh a failed repository -> exact RefreshProjectWorkspace event.
    click_label(&mut runner, "Retry");
    let events = adapter.drain(&mut runner);
    assert_eq!(
        events,
        vec![WorkspaceEvent::RefreshProjectWorkspace {
            project: "work".into(),
        }]
    );

    // Choose a terminal target using the picker -> fake native adapter records exact target.
    click_label(&mut runner, "Open terminal");
    assert!(adapter.drain(&mut runner).is_empty());
    assert!(has_control(&live, "ws-terminal-repo-web"));
    click_label(&mut runner, "web");
    let events = adapter.drain(&mut runner);
    assert_eq!(
        events,
        vec![WorkspaceEvent::OpenProjectTerminal {
            project: "work".into(),
            repo: Some("web".into()),
        }]
    );
    assert_eq!(adapter.terminals, vec![("work".into(), Some("web".into()))]);

    // Open in editor -> fake native adapter records exact event.
    click_label(&mut runner, "Open in editor");
    let events = adapter.drain(&mut runner);
    assert_eq!(
        events,
        vec![WorkspaceEvent::OpenProjectInEditor {
            project: "work".into(),
            file: None,
        }]
    );
    assert_eq!(adapter.editors, vec![("work".into(), None)]);

    // Repeat with no repositories: empty destination, no launch controls, zero commands.
    let (mut empty_runner, empty_live) = setup_runner(
        1440.0,
        ProjectWorkspaceSnapshot {
            project: "work".into(),
            revision: 2,
            repo_names: Vec::new(),
            ..Default::default()
        },
        false,
    );
    assert!(adapter.drain(&mut empty_runner).is_empty());
    assert!(empty_runner.elements().iter().any(|el| {
        el.text.as_deref() == Some("No repositories in this project yet.")
    }));
    assert!(!has_control(&empty_live, "ws-primary-terminal"));
    assert!(!has_control(&empty_live, "ws-btn-open-editor"));
    assert!(has_control(&empty_live, "ws-empty-add-repos"));
    click_label(&mut empty_runner, "Add repositories");
    assert_eq!(
        empty_runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Repositories
    );
    assert_eq!(
        empty_runner
            .state()
            .with_workspace(|ws| ws.active_project_id()),
        Some("work".into())
    );
    assert!(adapter.drain(&mut empty_runner).is_empty());

    // Repeat with unsupported devices (phone and remote): no terminal/editor launch controls.
    for (width, remote) in [(390.0, false), (1440.0, true)] {
        let (mut unsupported, unsupported_live) = setup_runner(
            width,
            multi_repo_snapshot("work", 3, &["api", "web"]),
            remote,
        );
        assert!(adapter.drain(&mut unsupported).is_empty());
        assert!(!has_control(&unsupported_live, "ws-primary-terminal"));
        assert!(!has_control(&unsupported_live, "ws-btn-open-editor"));
    }
}

#[test]
fn client_workspace_rail_rejects_stale_picker_targets_and_isolates_project_notices()
 {
    let (mut runner, live) = setup_runner(
        1440.0,
        multi_repo_snapshot("work", 1, &["api", "web"]),
        false,
    );
    let mut adapter = FakeNativeAdapter::default();

    // Open terminal picker and capture handles for both terminal target and editor.
    click_label(&mut runner, "Open terminal");
    assert!(adapter.drain(&mut runner).is_empty());
    let stale_web = rail_handle(&live, "ws-terminal-repo-web");
    let stale_editor = rail_handle(&live, "ws-btn-open-editor");

    // Reorder targets while the picker is open -> stale handles are rejected.
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(multi_repo_snapshot(
            "work",
            2,
            &["web", "api"],
        ))),
        0,
    );
    live.lock().unwrap().press(runner.state_mut(), stale_web);
    live.lock().unwrap().press(runner.state_mut(), stale_editor);
    assert!(adapter.drain(&mut runner).is_empty());
    assert!(adapter.terminals.is_empty());
    assert!(adapter.editors.is_empty());

    // Re-settle, capture again, then remove a target -> stale handle is rejected.
    runner.invalidate();
    runner.settle();
    let stale_removed = rail_handle(&live, "ws-terminal-repo-web");
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(multi_repo_snapshot(
            "work",
            3,
            &["api", "tools"],
        ))),
        0,
    );
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_removed);
    assert!(adapter.drain(&mut runner).is_empty());
    assert!(adapter.terminals.is_empty());

    // Switch projects before an update returns: a late notice for "work" cannot
    // appear on "home".
    runner.state_mut().select_workspace_project(&"home".into());
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(ProjectWorkspaceSnapshot {
            project: "home".into(),
            revision: 1,
            repo_names: vec!["docs".into()],
            ..Default::default()
        })),
        0,
    );
    runner.state_mut().take_workspace_events();
    runner.invalidate();
    runner.settle();

    // Late update with notice arrives for the old project "work".
    let mut late_work = multi_repo_snapshot("work", 4, &["api", "tools"]);
    late_work.last_notice = Some("Updated work from main".into());
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(late_work)),
        0,
    );
    runner.invalidate();
    runner.settle();

    assert_eq!(
        runner.state().with_workspace(|ws| ws.active_project_id()),
        Some("home".into())
    );
    assert!(
        !runner.elements().iter().any(|el| {
            el.text
                .as_deref()
                .is_some_and(|t| t.contains("Updated work from main"))
        }),
        "late notice for old project must not appear on newly selected project"
    );
}

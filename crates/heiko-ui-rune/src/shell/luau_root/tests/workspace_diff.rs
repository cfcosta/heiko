use heiko_agent::tool::RunId;
use heiko_ui_data::diff::{ChangeKind, DiffKind, FileDiff, Hunk, HunkLine};
use heiko_ui_state::{
    project_workspace::{
        ProjectWorkspaceCombinedFile,
        ProjectWorkspaceRun,
        ProjectWorkspaceSnapshot,
        WorkspaceRunStatus,
    },
    route::Route,
};

use super::*;

const DIFF_ROOT: &str = r#"
local ui = require("heiko").ui
local workspace_diff = require("workspace-diff")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.workspace_diff then
        local surface = workspace_diff.render(window.workspace_diff, window, nav, children)
        if window.viewport.width < 720 then
            return ui.stack({ ui.text("Rail"), surface })
        end
        return ui.split(ui.text("Rail"), surface, 252)
    end
    return ui.stack({ body })
end }
"#;

fn install_workspace_diff_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), DIFF_ROOT.into()),
                (
                    "workspace-diff".into(),
                    include_str!(
                        "../../../../../../client/default/src/workspace-diff.luau"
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

fn diff_key(repo: &str, rev: u64) -> (String, String) {
    (format!("base-{repo}"), format!("merge-{repo}-{rev}"))
}

fn multi_repo_diff_snapshot(
    project: &str,
    revision: u64,
    lines_count: usize,
) -> ProjectWorkspaceSnapshot {
    ProjectWorkspaceSnapshot {
        project: project.into(),
        revision,
        repo_names: vec!["api".into(), "web".into()],
        repo_revisions: [
            ("api".into(), diff_key("api", revision)),
            ("web".into(), diff_key("web", revision)),
        ]
        .into(),
        runs: vec![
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
        ],
        combined_files: vec![
            ProjectWorkspaceCombinedFile {
                repo: "api".into(),
                path: "src/lib.rs".into(),
                kind: ChangeKind::Added,
                added: lines_count,
                removed: 0,
                touched_by: vec![RunId("run-alpha".into())],
            },
            ProjectWorkspaceCombinedFile {
                repo: "web".into(),
                path: "src/lib.rs".into(),
                kind: ChangeKind::Added,
                added: lines_count,
                removed: 0,
                touched_by: vec![RunId("run-beta".into())],
            },
        ],
        ..Default::default()
    }
}

fn deliver_diff(
    state: &mut RuneShellState,
    repo: &str,
    path: &str,
    key: (String, String),
    lines_count: usize,
    tag: &str,
) {
    let lines = (1..=lines_count)
        .map(|n| HunkLine {
            kind: DiffKind::Added,
            old: None,
            new: Some(n as u32),
            text: format!("{tag} line {n:03}"),
        })
        .collect::<Vec<_>>();
    state.apply_host_update(
        &HostUpdate::ProjectWorkspaceFileDiff {
            project: "work".into(),
            repo: repo.into(),
            path: path.into(),
            diff_key: key,
            diff: Some(FileDiff {
                path: path.into(),
                kind: ChangeKind::Added,
                added: lines_count,
                removed: 0,
                binary: false,
                old_mode: None,
                new_mode: None,
                truncated: false,
                hunks: vec![Hunk {
                    header: format!("@@ -0,0 +1,{lines_count} @@"),
                    lines,
                }],
            }),
            error: None,
        },
        0,
    );
}

fn setup_runner(
    width: f32,
    snap: ProjectWorkspaceSnapshot,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = workspace(width);
    install_workspace_diff_root(&mut state);
    state.navigate_workspace(Route::Workspace);
    state.apply_host_update(&HostUpdate::ProjectWorkspace(Box::new(snap)), 0);
    state.take_workspace_events();
    let mut runner = RuneScreenRunner::new(state, (width, 844.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("workspace diff root should be installed")
    };
    let live = Arc::clone(live);
    (runner, live)
}

fn control_handle(live: &Mutex<Live>, key: &str) -> Handle {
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

fn region(runner: &RuneScreenRunner, path: &str) -> ElementInfo {
    let expected = format!("Diff for {path}");
    let matches = runner
        .elements()
        .into_iter()
        .filter(|el| {
            !el.exiting
                && el.role == "region"
                && el.label.as_deref() == Some(expected.as_str())
        })
        .collect::<Vec<_>>();
    let [region] = matches
        .try_into()
        .ok()
        .expect("exactly one native diff region");
    region
}

fn diff_line(runner: &RuneScreenRunner, value: &str) -> ElementInfo {
    runner
        .elements()
        .into_iter()
        .find(|el| !el.exiting && el.text.as_deref() == Some(value))
        .unwrap_or_else(|| panic!("diff's native text {value:?} missing"))
}

fn keypress(runner: &mut RuneScreenRunner, key: Key) {
    runner.send_key(KeyEvent {
        key,
        mods: Mods::default(),
    });
}

#[test]
fn client_workspace_diff_selects_by_repo_and_path_filters_retries_and_rejects_stale()
 {
    let (mut runner, live) =
        setup_runner(1200.0, multi_repo_diff_snapshot("work", 1, 4));

    // Active owner is heiko-default-root/window, zero legacy fallback, zero events on render.
    assert!(runner.state_mut().take_workspace_events().is_empty());
    let ActiveRoot::Installed { id, .. } = &runner.state().window_root else {
        panic!("expected installed Luau root");
    };
    assert_eq!(id.package.as_str(), "heiko-default-root");
    assert_eq!(id.contribution.as_str(), "window");
    {
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        assert!(!super::frame_has_key(
            rendered.frame.plan.root(),
            "legacy-root-body"
        ));
    }

    // Both repos have src/lib.rs; selecting web/src/lib.rs emits exactly 1 load for web.
    click_label(&mut runner, "web/src/lib.rs");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(
        events,
        vec![WorkspaceEvent::LoadProjectWorkspaceFileDiff {
            project: "work".into(),
            repo: "web".into(),
            path: "src/lib.rs".into(),
            diff_key: diff_key("web", 1),
        }]
    );

    // Fail the load and verify retry emits exact LoadProjectWorkspaceFileDiff.
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspaceFileDiff {
            project: "work".into(),
            repo: "web".into(),
            path: "src/lib.rs".into(),
            diff_key: diff_key("web", 1),
            diff: None,
            error: Some("disk timeout".into()),
        },
        0,
    );
    runner.invalidate();
    runner.settle();
    assert!(runner.elements().iter().any(|el| {
        el.text
            .as_deref()
            .is_some_and(|t| t.contains("Could not load diff: disk timeout"))
    }));

    click_label(&mut runner, "Retry");
    let retry_events = runner.state_mut().take_workspace_events();
    assert_eq!(
        retry_events,
        vec![WorkspaceEvent::LoadProjectWorkspaceFileDiff {
            project: "work".into(),
            repo: "web".into(),
            path: "src/lib.rs".into(),
            diff_key: diff_key("web", 1),
        }]
    );

    // Unavailable renders distinct copy (never empty patch) and also supports Retry.
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspaceFileDiff {
            project: "work".into(),
            repo: "web".into(),
            path: "src/lib.rs".into(),
            diff_key: diff_key("web", 1),
            diff: None,
            error: None,
        },
        0,
    );
    runner.invalidate();
    runner.settle();
    assert!(runner.elements().iter().any(|el| {
        el.text.as_deref().is_some_and(|t| {
            t.contains("Diff preview is unavailable for this file.")
        })
    }));

    // Capture a stale handle for web/src/lib.rs and retry, then filter to api so web is hidden.
    let stale_web_row =
        control_handle(&live, "ws-combined-file-web/src/lib.rs");
    let stale_retry = control_handle(&live, "ws-combined-diff-retry");
    click_label(&mut runner, "api");
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Pressing the captured hidden row or stale retry emits zero events.
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_web_row);
    live.lock().unwrap().press(runner.state_mut(), stale_retry);
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Selecting api's src/lib.rs under the api filter requests repo "api" exactly once.
    click_label(&mut runner, "src/lib.rs");
    let api_events = runner.state_mut().take_workspace_events();
    assert_eq!(
        api_events,
        vec![WorkspaceEvent::LoadProjectWorkspaceFileDiff {
            project: "work".into(),
            repo: "api".into(),
            path: "src/lib.rs".into(),
            diff_key: diff_key("api", 1),
        }]
    );
}

#[test]
fn client_workspace_diff_preserves_native_diff_scroll_anchor_across_width_change()
 {
    let (mut runner, _live) =
        setup_runner(1200.0, multi_repo_diff_snapshot("work", 1, 240));

    click_label(&mut runner, "api/src/lib.rs");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    deliver_diff(
        runner.state_mut(),
        "api",
        "src/lib.rs",
        diff_key("api", 1),
        240,
        "api-receipt",
    );
    runner.invalidate();
    runner.settle();

    let original = region(&runner, "src/lib.rs");
    let region_key = original.key.clone().expect("native diff region key");
    assert!(runner.accessibility_action(
        &region_key,
        rune::accesskit::Action::Focus,
        None,
    ));
    assert!(region(&runner, "src/lib.rs").focused);
    keypress(&mut runner, Key::PageDown);
    let after_key = diff_line(&runner, "api-receipt line 001");
    assert!(
        after_key.scrolled[1] > 50.0,
        "PageDown should scroll the mounted native diff"
    );

    // Resize from desktop split to phone stack: scroll anchor and mount identity survive.
    runner.resize(390.0, 844.0);
    let moved = region(&runner, "src/lib.rs");
    assert_eq!(moved.key, original.key);
    assert_ne!(moved.path, original.path);
    assert!(moved.focused);
    let after_move = diff_line(&runner, "api-receipt line 001");
    assert!((after_move.scrolled[1] - after_key.scrolled[1]).abs() < 1.0);
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

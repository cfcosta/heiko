use heiko_agent::event::StopReason;
use heiko_ui_client_luau::bundle::Approval;
use heiko_ui_state::{
    pull_request::{PrCommit, PrState, PullRequest},
    view::{Item, Origin, RunStatus},
    workspace::WorkspaceEvent,
};

use super::{harness::*, *};

const ROOT: &str = r#"
local ui = require("heiko").ui
local run_header = require("run-header")
return ui.root { id = "window", render = function(window, nav, _, children)
    if window.run_chrome then
        return run_header.render(window.run_chrome, window, nav, ui.stack({}), children)
    end
    return ui.stack({})
end }
"#;

const STATUS_PROVIDER: &str = r#"
local ui = require("heiko").ui
return ui.contributions({
    ui.run_status {
        id = "optional-status",
        render = function(run)
            if run.issue == "broken-status" then
                error("optional status exploded")
            end
            return ui.status_line("CI green", run.issue or "clean")
        end,
    },
})
"#;

fn mount_status_provider(state: &mut RuneShellState, package: &str) {
    let archive = verified_bundle(package, STATUS_PROVIDER);
    state
        .mount_client_child_package(
            &archive,
            &Approval {
                package: &archive.metadata().package,
                digest: archive.digest(),
                pins: &BTreeMap::new(),
            },
        )
        .unwrap();
}

fn install_run_header_root(state: &mut RuneShellState) {
    install_default_root_with(state, ROOT, &["run-header"]);
}

fn draft_pr(title: &str, branch: &str) -> Box<PullRequest> {
    Box::new(PullRequest {
        repo: "owner/work".into(),
        repo_name: "work".into(),
        head: branch.into(),
        base: "main".into(),
        mergeable: true,
        summary: "1 file changed".into(),
        tests: None,
        title: title.into(),
        body: "Summary".into(),
        commits: Vec::new(),
        draft: true,
        keep_pushing: false,
        push_error: None,
        state: PrState::Draft,
        revisions: Default::default(),
        siblings: Vec::new(),
        local_bookmarks: Vec::new(),
    })
}

fn seeded_state() -> RuneShellState {
    let mut state = workspace(1280.0);
    let mut repo = heiko_ui_state::catalog::Repo::new("work", "/work");
    repo.trunk = Some("feat/run-header-port".into());
    let repo_id = repo.id.clone();
    state.apply_host_update(
        &HostUpdate::catalog(heiko_ui_state::catalog::Catalog {
            repos: vec![repo],
            projects: vec![heiko_ui_state::catalog::Project::new(
                "work",
                "Work",
                [repo_id],
            )],
            ..Default::default()
        }),
        0,
    );
    let mut run_a =
        RunView::new(RunId("run-a".into()), "Initial title", "coder", "model")
            .in_project("work", "work");
    for i in 0..500 {
        run_a
            .items
            .push(Item::Text(format!("LONG-TRANSCRIPT-LINE-{i}")));
    }
    let run_b =
        RunView::new(RunId("run-b".into()), "Unrelated run", "coder", "model")
            .in_project("work", "work");
    state.apply_host_update(&HostUpdate::Run(Box::new(run_a)), 1);
    state.apply_host_update(&HostUpdate::Run(Box::new(run_b)), 2);
    state.navigate_workspace(Route::inbox());
    state.navigate_workspace(Route::Run(RunId("run-a".into())));
    install_run_header_root(&mut state);
    state.take_workspace_events();
    state
}

fn count_text(runner: &RuneScreenRunner, expected: &str) -> usize {
    runner
        .elements()
        .iter()
        .filter(|el| !el.exiting && el.text.as_deref() == Some(expected))
        .count()
}

fn review_handle(runner: &RuneScreenRunner) -> Handle {
    let live = live_root(runner);
    let live = live.lock().unwrap();
    let current = live.rendered.as_ref().unwrap();
    let control = current
        .frame
        .targets
        .iter()
        .find_map(|(control, effect)| {
            matches!(
                effect,
                Effect::RunHeader(heiko_ui_client::run_header::Binding {
                    action: heiko_ui_client::run_header::Action::OpenReview {},
                    ..
                })
            )
            .then_some(control)
        })
        .expect("Review & ship binding");
    live.registry.handle(current.mount, control).unwrap()
}

#[test]
fn client_run_header_updates_title_review_and_isolates_unrelated_runs() {
    let state = seeded_state();
    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));

    // Active contribution owner is the installed root package.
    assert!(matches!(
        &runner.state().window_root,
        ActiveRoot::Installed { id, .. }
            if id.package.as_str() == "heiko-default-root"
                && id.contribution.as_str() == "window"
    ));

    // Exact project breadcrumb and title rendered once (no duplicate header from body).
    assert_eq!(count_text(&runner, "Work"), 1);
    assert_eq!(count_text(&runner, "Initial title"), 1);
    assert!(!has_text(&runner, "Push"));
    assert!(has_text(&runner, "Fork"));
    assert!(has_text(&runner, "Cancel the run"));

    // Confirm run_chrome props never include transcript lines.
    {
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected installed root");
        };
        let props = live.lock().unwrap().input.as_ref().unwrap().props();
        let serialized = serde_json::to_string(&props["run_chrome"]).unwrap();
        assert!(!serialized.contains("LONG-TRANSCRIPT-LINE"));
    }

    // Unrelated run update changes no displayed header.
    let before_chrome = {
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected installed root");
        };
        live.lock()
            .unwrap()
            .input
            .as_ref()
            .unwrap()
            .run_chrome
            .as_ref()
            .unwrap()
            .chrome
            .clone()
    };
    runner.state_mut().apply_host_update(
        &HostUpdate::Titled {
            run: RunId("run-b".into()),
            title: "Unrelated changed".into(),
        },
        3,
    );
    runner.invalidate();
    runner.settle();
    assert_eq!(count_text(&runner, "Initial title"), 1);
    assert!(!has_text(&runner, "Unrelated changed"));
    {
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected installed root");
        };
        let guard = live.lock().unwrap();
        let after = &guard
            .input
            .as_ref()
            .unwrap()
            .run_chrome
            .as_ref()
            .unwrap()
            .chrome;
        assert_eq!(after, &before_chrome);
    }

    // Deliver Titled update + finished status + PullRequest draft review state.
    runner.state_mut().apply_host_update(
        &HostUpdate::Titled {
            run: RunId("run-a".into()),
            title: "Updated header title".into(),
        },
        4,
    );
    runner.state_mut().update_workspace(|ws| {
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id.0.as_ref() == "run-a")
            .unwrap();
        run.status = RunStatus::Finished(StopReason::Stop);
        ((), vec![])
    });
    let mut pr = draft_pr("Port run header", "feat/run-header-port");
    pr.commits = vec![
        PrCommit {
            title: "feat: one".into(),
            added: 10,
            removed: 2,
        },
        PrCommit {
            title: "feat: two".into(),
            added: 5,
            removed: 1,
        },
        PrCommit {
            title: "test: three".into(),
            added: 8,
            removed: 0,
        },
    ];
    runner.state_mut().apply_host_update(
        &HostUpdate::PullRequest {
            run: RunId("run-a".into()),
            pr,
        },
        5,
    );
    runner.invalidate();
    runner.settle();

    assert_eq!(count_text(&runner, "Work"), 1);
    assert_eq!(count_text(&runner, "Updated header title"), 1);
    assert!(!has_text(&runner, "Initial title"));
    assert!(has_text(&runner, "Push"));
    assert!(has_text(&runner, "3"));
    assert!(has_text(&runner, "Fork"));
    assert!(!has_text(&runner, "Cancel the run"));

    // Activate Push -> navigates to exact PullRequest(run-a) with no stray events.
    runner.state_mut().take_workspace_events();
    let review_key = button(&runner, "Push").key.unwrap();
    runner.click(&review_key).unwrap();
    assert_eq!(
        route(runner.state()),
        Route::PullRequest(RunId("run-a".into()))
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_run_header_rejects_stale_review_and_preserves_back_on_missing_or_broken_status()
 {
    let mut state = seeded_state();
    mount_status_provider(&mut state, "status-ext");
    state.update_workspace(|ws| {
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id.0.as_ref() == "run-a")
            .unwrap();
        run.status = RunStatus::Finished(StopReason::Stop);
        run.origin = Origin::Fork {
            from: RunId("parent-run".into()),
            turn: 4,
        };
        ((), vec![])
    });
    state.apply_host_update(
        &HostUpdate::PullRequest {
            run: RunId("run-a".into()),
            pr: draft_pr("Forked PR", "feat/run-header-port"),
        },
        3,
    );

    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));
    assert!(has_text(&runner, "Forked from turn 4"));
    assert!(has_text(&runner, "CI green"));
    assert!(has_text(&runner, "Push"));
    let stale_review = review_handle(&runner);

    // Delete the run while the review control is visible.
    runner.state_mut().update_workspace(|ws| {
        ws.synced.runs.retain(|r| r.id.0.as_ref() != "run-a");
        ((), vec![])
    });

    // Activating the stale review handle BEFORE re-render must be refused.
    let live = match &runner.state().window_root {
        ActiveRoot::Installed {
            client: Some(live), ..
        } => Arc::clone(live),
        _ => panic!("expected installed root"),
    };
    live.lock().unwrap().press(runner.state_mut(), stale_review);
    assert_eq!(route(runner.state()), Route::Run(RunId("run-a".into())));
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // After settle: no stale title, no review offer, missing-run fallback + usable Back.
    runner.invalidate();
    runner.settle();
    assert!(!has_text(&runner, "Initial title"));
    assert!(!has_text(&runner, "Push"));
    assert!(has_text(&runner, "Run not found"));
    assert!(has_text(
        &runner,
        "Select a run from the sidebar or start a new run."
    ));
    let back_key = button(&runner, "Back").key.unwrap();
    runner.click(&back_key).unwrap();
    assert_eq!(route(runner.state()), Route::inbox());

    // Broken optional status contribution isolates failure while keeping header and Back usable.
    let mut broken = RunView::new(
        RunId("run-broken".into()),
        "Broken status run",
        "coder",
        "model",
    )
    .in_project("work", "work");
    broken.issue = Some("broken-status".into());
    broken.status = RunStatus::Finished(StopReason::Stop);
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(broken)), 10);
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-broken".into())));
    runner.invalidate();
    runner.settle();

    assert!(has_text(&runner, "Broken status run"));
    assert!(has_text(&runner, "Push"));
    assert!(runner.elements().iter().any(|el| {
        el.text.as_deref().is_some_and(|message| {
            message.contains("status-ext") && message.contains("(View)")
        })
    }));
    // Back navigation still works even with a broken optional status contribution.
    runner.state_mut().apply(crate::ShellAction::GoBack);
    assert_eq!(route(runner.state()), Route::inbox());
}

#[test]
fn client_run_header_dismisses_alert_and_keeps_legacy_opt_in_boundary() {
    let mut state = seeded_state();
    state.run_alert = Some(crate::state::RunAlert {
        run: "run-a".into(),
        title: "Message failed".into(),
        message: "Connection lost".into(),
    });
    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));
    assert!(has_text(&runner, "Message failed"));
    assert!(has_text(&runner, "Connection lost"));
    let dismiss = button(&runner, "Dismiss").key.unwrap();
    runner.click(&dismiss).unwrap();
    assert!(runner.state().run_alert.is_none());
    assert!(!has_text(&runner, "Message failed"));

    // Without opting into an installed Luau root, the minimal recovery shell renders.
    let mut native = workspace(1280.0);
    let mut run = RunView::new(
        RunId("legacy-run".into()),
        "Legacy title",
        "coder",
        "model",
    )
    .in_project("work", "work");
    run.status = RunStatus::Finished(StopReason::Stop);
    native.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    native.navigate_workspace(Route::Run(RunId("legacy-run".into())));
    let native_runner = RuneScreenRunner::new(native, (1280.0, 844.0));
    assert!(matches!(
        native_runner.state().window_root,
        ActiveRoot::Bundled
    ));
    assert!(has_key(&native_runner, "recovery-shell"));
}

#[test]
fn client_run_header_cancel_and_fork_actions_dispatch_cleanly() {
    let state = seeded_state();
    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));
    runner.state_mut().take_workspace_events();

    let cancel_key = button(&runner, "Cancel the run").key.unwrap();
    runner.click(&cancel_key).unwrap();
    let events = runner.state_mut().take_workspace_events();
    assert!(events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::Cancel { run } if run.0.as_ref() == "run-a"
    )));
    assert!(has_text(&runner, "Cancelling…"));
    assert!(!has_text(&runner, "Cancel the run"));

    let fork_key = button(&runner, "Fork").key.unwrap();
    runner.click(&fork_key).unwrap();
    let fork_events = runner.state_mut().take_workspace_events();
    assert!(fork_events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::Fork { run, .. } if run.0.as_ref() == "run-a"
    )));
}

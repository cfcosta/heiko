use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{Ending, Origin, RunStatus as ViewRunStatus, RunView},
    workspace::WorkspaceEvent,
};

use super::*;
use crate::state::SteeringDelivery;

const STEER_ROOT: &str = r#"
local ui = require("heiko").ui
local run_steer = require("run-steer")
return ui.root { id = "window", render = function(window, nav, body)
    if window.run_steer then
        local steer_ui = run_steer.render(window.run_steer, nav)
        if steer_ui ~= nil then
            return ui.stack({ steer_ui })
        end
    end
    return ui.stack({ body })
end }
"#;

fn install_run_steer_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), STEER_ROOT.into()),
                (
                    "run-steer".into(),
                    include_str!(
                        "../../../../../../client/default/src/run-steer.luau"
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

fn live_root(runner: &RuneScreenRunner) -> Arc<Mutex<Live>> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("expected installed run-steer Luau root");
    };
    Arc::clone(live)
}

fn control_handle(live: &Mutex<Live>, key: &str) -> Handle {
    let guard = live.lock().unwrap();
    let current = guard.rendered.as_ref().unwrap();
    guard
        .registry
        .handle(
            current.mount,
            &LocalControl {
                key: NodeKey(key.to_owned()),
                entity: None,
            },
        )
        .unwrap_or_else(|| panic!("missing control handle {key:?}"))
}

fn has_control(live: &Mutex<Live>, key: &str) -> bool {
    let guard = live.lock().unwrap();
    let Some(current) = guard.rendered.as_ref() else {
        return false;
    };
    guard
        .registry
        .handle(
            current.mount,
            &LocalControl {
                key: NodeKey(key.to_owned()),
                entity: None,
            },
        )
        .is_some()
}

fn has_text(runner: &RuneScreenRunner, expected: &str) -> bool {
    runner
        .elements()
        .into_iter()
        .any(|el| !el.exiting && el.text.as_deref() == Some(expected))
}

fn button_by_label(
    runner: &RuneScreenRunner,
    label: &str,
) -> Option<ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting && el.role == "button" && el.label.as_deref() == Some(label)
    })
}

fn click_label(runner: &mut RuneScreenRunner, label: &str) {
    let key = button_by_label(runner, label)
        .unwrap_or_else(|| panic!("missing button {label:?}"))
        .key
        .expect("button key");
    runner.click(&key).unwrap();
}

fn submit_steer(state: &mut RuneShellState, text: &str) -> String {
    state.set_composer_text(text.to_owned());
    state.apply(ShellAction::SubmitPrompt);
    let events = state.take_workspace_events();
    events
        .into_iter()
        .find_map(|event| match event {
            WorkspaceEvent::Say { request, .. } => request,
            _ => None,
        })
        .expect("expected Say event with request id")
}

fn seeded_live_state() -> RuneShellState {
    let mut state = workspace(1280.0);
    let mut repo_a = heiko_ui_state::catalog::Repo::new("work", "/work");
    repo_a.trunk = Some("main".into());
    let mut repo_b = heiko_ui_state::catalog::Repo::new("other", "/other");
    repo_b.trunk = Some("main".into());
    let repo_a_id = repo_a.id.clone();
    let repo_b_id = repo_b.id.clone();
    state.apply_host_update(
        &HostUpdate::catalog(Catalog {
            repos: vec![repo_a, repo_b],
            projects: vec![
                Project::new("work", "Work", [repo_a_id]),
                Project::new("other", "Other", [repo_b_id]),
            ],
            ..Default::default()
        }),
        0,
    );

    let mut run_a = RunView::new(
        RunId("run-alpha".into()),
        "Alpha run",
        "coder",
        "gpt-5.4",
    )
    .in_project("work", "work");
    run_a.status = ViewRunStatus::Running;

    let mut run_b =
        RunView::new(RunId("run-beta".into()), "Beta run", "coder", "gpt-5.4")
            .in_project("other", "other");
    run_b.status = ViewRunStatus::Running;

    state.apply_host_update(&HostUpdate::Run(Box::new(run_a)), 1);
    state.apply_host_update(&HostUpdate::Run(Box::new(run_b)), 1);
    state.navigate_workspace(Route::Run(RunId("run-alpha".into())));
    install_run_steer_root(&mut state);
    state.take_workspace_events();
    state
}

#[test]
fn client_run_steer_send_fail_recover_dismiss_and_cancel_active_turn() {
    let mut state = seeded_live_state();
    let req_recover = submit_steer(&mut state, "check edge cases");
    let mut runner = RuneScreenRunner::new(state, (1280.0, 900.0));
    runner.settle();

    let live = live_root(&runner);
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
            "run_steer route should not fall back to legacy-root-body"
        );
    }

    assert!(has_text(&runner, "check edge cases"));
    assert!(has_text(&runner, "Sending…"));
    assert!(has_control(&live, "run-steer-cancel"));

    // Fail the first steer -> user types a newer draft -> Restore appends without clobbering.
    runner.state_mut().apply_host_update(
        &HostUpdate::SayFinished {
            run: RunId("run-alpha".into()),
            request: req_recover,
            error: Some("denied".into()),
        },
        2,
    );
    runner.state_mut().set_composer_text("newer draft");
    runner.invalidate();
    runner.settle();

    assert!(has_text(&runner, "denied"));
    click_label(&mut runner, "Restore to composer");
    assert_eq!(
        runner.state().composer.text,
        "newer draft\ncheck edge cases"
    );
    assert!(runner.state().pending_steers_for("run-alpha").is_empty());

    // Send a second steer, fail it, and dismiss -> newer draft stays intact.
    let req_dismiss = submit_steer(runner.state_mut(), "drop this one");
    runner.state_mut().set_composer_text("keep this draft");
    runner.state_mut().apply_host_update(
        &HostUpdate::SayFinished {
            run: RunId("run-alpha".into()),
            request: req_dismiss,
            error: Some("timeout".into()),
        },
        3,
    );
    runner.invalidate();
    runner.settle();

    assert!(has_text(&runner, "timeout"));
    click_label(&mut runner, "Dismiss");
    assert_eq!(runner.state().composer.text, "keep this draft");
    assert!(runner.state().pending_steers_for("run-alpha").is_empty());

    // Cancel active turn once; double-press with the same handle emits zero extra Cancel events.
    runner.state_mut().take_workspace_events();
    let cancel_handle = control_handle(&live, "run-steer-cancel");
    click_label(&mut runner, "Cancel run");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        &events[0],
        WorkspaceEvent::Cancel { run } if run.0.as_ref() == "run-alpha"
    ));
    assert!(runner.state().is_cancelling_active_run());

    runner.invalidate();
    runner.settle();
    assert!(has_text(&runner, "Cancelling…"));
    assert!(!has_control(&live, "run-steer-cancel"));

    live.lock()
        .unwrap()
        .press(runner.state_mut(), cancel_handle);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "double-press on stale cancel handle must emit zero events"
    );
}

#[test]
fn client_run_steer_two_runs_reversed_completions_project_switch_and_stale_rejection()
 {
    let mut state = seeded_live_state();
    let req_alpha = submit_steer(&mut state, "steer alpha");
    state.navigate_workspace(Route::Run(RunId("run-beta".into())));
    let req_beta = submit_steer(&mut state, "steer beta");

    let mut runner = RuneScreenRunner::new(state, (1280.0, 900.0));
    runner.settle();
    let live = live_root(&runner);

    // Reversed completions: beta acks first, alpha fails while beta is active.
    runner.state_mut().apply_host_update(
        &HostUpdate::Steered {
            run: RunId("run-beta".into()),
            text: "steer beta".into(),
            request: Some(req_beta),
        },
        2,
    );
    runner.state_mut().apply_host_update(
        &HostUpdate::SayFinished {
            run: RunId("run-alpha".into()),
            request: req_alpha,
            error: Some("alpha rejected".into()),
        },
        3,
    );
    runner.invalidate();
    runner.settle();

    assert!(has_text(&runner, "Queued · waiting for agent"));
    assert!(
        !has_text(&runner, "alpha rejected"),
        "failure for prior run must not render on active run-beta"
    );

    // Capture beta's cancel handle, switch back to alpha, and replay beta's handle -> rejected.
    let stale_beta_cancel = control_handle(&live, "run-steer-cancel");
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-alpha".into())));
    runner.invalidate();
    runner.settle();

    assert!(has_text(&runner, "alpha rejected"));
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_beta_cancel);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale cancel handle from run-beta must not cancel run-alpha or run-beta"
    );

    // Capture alpha's cancel handle, end the run, and replay -> rejected.
    let stale_alpha_cancel = control_handle(&live, "run-steer-cancel");
    runner.state_mut().apply_run_event(
        &RunEvent::RunEnd {
            run: RunId("run-alpha".into()),
            parent: None,
            stop: StopReason::Cancelled,
            cost: 0.0,
        },
        4,
    );
    runner.invalidate();
    runner.settle();

    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_alpha_cancel);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale cancel handle must be rejected once run ended"
    );
    assert_eq!(
        runner.state().pending_steers_for("run-alpha")[0].delivery,
        SteeringDelivery::Failed
    );
}

#[test]
fn client_run_steer_offline_unavailable_and_ended_run_bars() {
    let state = seeded_live_state();
    let mut runner = RuneScreenRunner::new(state, (390.0, 844.0));
    runner.settle();
    let live = live_root(&runner);

    let online_cancel = control_handle(&live, "run-steer-cancel");
    runner.state_mut().use_remote_legacy_pages();
    runner.state_mut().set_legacy_page_connection(false);
    runner.invalidate();
    runner.settle();

    assert!(has_text(
        &runner,
        "Offline · steering and cancel unavailable"
    ));
    assert!(!has_control(&live, "run-steer-cancel"));

    live.lock()
        .unwrap()
        .press(runner.state_mut(), online_cancel);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "cancel must be rejected while offline"
    );

    // Reconnect and check Ended bars: Merged, Landed, Dropped.
    runner.state_mut().set_legacy_page_connection(true);

    let mut merged = RunView::new(
        RunId("run-merged".into()),
        "Merged run",
        "coder",
        "gpt-5.4",
    )
    .in_project("work", "work");
    merged.ending = Some(Ending::Merged { prs: 1 });
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(merged)), 5);
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-merged".into())));
    runner.invalidate();
    runner.settle();

    assert!(has_text(
        &runner,
        "Merged. This run takes no more messages."
    ));
    assert!(!has_control(&live, "run-ended-open-parent-btn"));
    assert!(has_control(&live, "run-ended-new-run-btn"));

    let mut landed = RunView::new(
        RunId("run-landed".into()),
        "Landed run",
        "coder",
        "gpt-5.4",
    )
    .in_project("work", "work");
    landed.ending = Some(Ending::Landed {
        on: RunId("run-alpha".into()),
        changes: 2,
    });
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(landed)), 6);
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-landed".into())));
    runner.invalidate();
    runner.settle();

    assert!(has_text(
        &runner,
        "Landed on its parent. This run takes no more messages."
    ));
    click_label(&mut runner, "Open parent run");
    runner.state().with_workspace(|ws| {
        assert_eq!(ws.route(), &Route::Run(RunId("run-alpha".into())));
    });

    let mut dropped = RunView::new(
        RunId("run-dropped".into()),
        "Dropped run",
        "coder",
        "gpt-5.4",
    )
    .in_project("work", "work");
    dropped.origin = Origin::Fork {
        from: RunId("run-alpha".into()),
        turn: 1,
    };
    dropped.ending = Some(Ending::Dropped);
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(dropped)), 7);
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-dropped".into())));
    runner.invalidate();
    runner.settle();

    assert!(has_text(
        &runner,
        "Dropped. This run takes no more messages."
    ));
    assert!(has_control(&live, "run-ended-open-parent-btn"));
    click_label(&mut runner, "New run");
    runner.state().with_workspace(|ws| {
        assert_eq!(ws.route(), &Route::NewRun);
    });
}

use heiko_agent::tool::RunId;
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};
use rune::Ime;
use serde_json::json;

use super::{harness::*, *};
use crate::shell::root::{Catalog as Roots, Choice};

fn seeded_run_state(width: f32, height: f32, phone: bool) -> RuneShellState {
    let mut state = workspace(width);
    state.window_size = (width, height);
    state.phone_preview = phone;
    let mut run_a = RunView::new(
        RunId("run-a".into()),
        "Inbox item A",
        "coder",
        "gpt-6-luna",
    )
    .in_project("work", "heiko");
    run_a.status = RunStatus::Running;
    let mut run_b = RunView::new(
        RunId("run-b".into()),
        "Inbox item B",
        "coder",
        "gpt-6-luna",
    )
    .in_project("work", "heiko");
    run_b.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
    state.apply_host_update(&HostUpdate::History(vec![run_a, run_b]), 0);
    state.select_workspace_project(&"work".into());
    state.take_workspace_events();
    state
}

#[test]
fn client_run_ownership_shared_composer_single_dispatch_and_draft_isolation() {
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    let mut state = seeded_run_state(1280.0, 800.0, false);
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(installed),
    )
    .expect("mount installed default root");
    runner.settle();

    // Type draft on run-b, resize desktop -> phone -> desktop, and submit once.
    runner.click("composer-input").expect("focus composer");
    runner.ime(Ime::Commit("Steer run B once".into()));
    runner.state_mut().take_workspace_events();

    runner.resize(390.0, 844.0);
    runner.settle();
    assert_eq!(runner.state().composer_text(), "Steer run B once");

    runner.resize(1280.0, 800.0);
    runner.settle();

    // Single submit through ui_dispatch::apply produces exactly 1 Say;
    // re-applying with the same draft_version is rejected as stale.
    let capture_submit = |state: &RuneShellState| {
        let nav = state
            .with_workspace(|ws| {
                ws.client_navigation(
                    std::num::NonZeroUsize::new(MAX_RUN_PAGE).unwrap(),
                    None,
                )
            })
            .expect("nav");
        let ui_state = super::super::ui_state::capture(
            state,
            &nav,
            (1280.0, 800.0),
            false,
        );
        let submit =
            ui_state.domain("composer_submit").expect("composer_submit");
        (
            submit["draft_key"].as_str().expect("draft_key").to_owned(),
            submit["draft_version"]
                .as_str()
                .expect("draft_version")
                .to_owned(),
        )
    };
    let (draft_key, draft_version) = capture_submit(runner.state());
    let send_payload = json!({
        "kind": "composer_submit_send",
        "draft_key": draft_key,
        "draft_version": draft_version,
    });
    super::super::ui_dispatch::apply(
        runner.state_mut(),
        None,
        send_payload.clone(),
    );
    super::super::ui_dispatch::apply(runner.state_mut(), None, send_payload);
    let say_events: Vec<_> = runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter(|ev| {
            matches!(
                ev,
                WorkspaceEvent::Say { run, text, .. }
                    if run == &RunId("run-b".into())
                        && text == "Steer run B once"
            )
        })
        .collect();
    assert_eq!(
        say_events.len(),
        1,
        "1 submit on Run must emit exactly 1 Say targeting run-b"
    );

    // Switch to NewRun: Enter emits exactly 1 NewRun.
    runner.state_mut().navigate_workspace(Route::NewRun);
    runner.invalidate();
    runner.settle();
    runner
        .state_mut()
        .set_composer_text("Launch from shared composer");
    runner.state_mut().take_workspace_events();
    let (draft_key, draft_version) = capture_submit(runner.state());
    super::super::ui_dispatch::apply(
        runner.state_mut(),
        None,
        json!({
            "kind": "composer_submit_send",
            "draft_key": draft_key,
            "draft_version": draft_version,
        }),
    );
    let new_run_events: Vec<_> = runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter(|ev| {
            matches!(
                ev,
                WorkspaceEvent::NewRun { prompt, .. }
                    if prompt == "Launch from shared composer"
            )
        })
        .collect();
    assert_eq!(
        new_run_events.len(),
        1,
        "1 Enter on NewRun must emit exactly 1 NewRun"
    );
}

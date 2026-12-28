use heiko_agent::tool::RunId;
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};
use rune::Ime;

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
    .in_project(heiko_ui_plugin::OwnerId::Personal, "heiko");
    run_a.status = RunStatus::Running;
    let mut run_b = RunView::new(
        RunId("run-b".into()),
        "Inbox item B",
        "coder",
        "gpt-6-luna",
    )
    .in_project(heiko_ui_plugin::OwnerId::Personal, "heiko");
    run_b.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
    state.apply_host_update(&HostUpdate::History(vec![run_a, run_b]), 0);
    state.select_workspace_project(&heiko_ui_plugin::OwnerId::Personal);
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

    // Dispatch through the mounted composer twice. The first click
    // consumes the draft and the second must be a no-op.
    runner.click("composer-submit").unwrap();
    runner.click("composer-submit").unwrap();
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

    // Switch to NewRun: Submit emits exactly 1 NewRun.
    runner.state_mut().navigate_workspace(Route::NewRun);
    runner.invalidate();
    runner.settle();
    runner
        .state_mut()
        .set_composer_text("Launch from shared composer");
    runner.state_mut().take_workspace_events();
    runner.invalidate();
    runner.settle();
    runner.click("composer-submit").unwrap();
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
        "1 click on NewRun must emit exactly 1 NewRun"
    );
}

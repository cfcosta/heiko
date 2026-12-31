//! The search palette's keyboard: Up and Down move the active result
//! while the field keeps focus, and Enter opens exactly it (issue #107).

use heiko_crdt::dot::ReplicaId;
use heiko_ui_rune::{RuneScreenRunner, RuneShellState, ShellAction};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::RunStatus,
    workspace::headless::HeadlessWorkspace,
};
use rune::Key;

use crate::common::{
    DESKTOP,
    install_default_root,
    key,
    make_owner_catalog,
    make_run,
    route,
    type_str,
};

/// A palette open over a workspace with the run `retry-run`.
fn palette() -> RuneScreenRunner {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([8; 16]));
    ws.apply(
        &HostUpdate::Catalog(Box::new(make_owner_catalog(
            "agent-0199b283-f06a-722b-8c75-476700ee1000",
            "heiko",
            &["org/heiko", "org/docbert"],
        ))),
        1,
    );
    ws.apply(
        &HostUpdate::Run(Box::new(make_run(
            "retry-run",
            "Retry agent",
            "agent-0199b283-f06a-722b-8c75-476700ee1000",
            RunStatus::Running,
        ))),
        2,
    );
    ws.navigate(Route::board());
    let mut state = RuneShellState::from_workspace(ws, DESKTOP.0);
    install_default_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, DESKTOP);
    runner.state_mut().apply(ShellAction::OpenSearch);
    runner.settle();
    runner
}

/// The label of the result marked selected, and whether the field still
/// has focus.
fn active(runner: &RuneScreenRunner) -> (Option<String>, bool) {
    let elements = runner.elements();
    let selected = elements
        .iter()
        .filter(|el| {
            !el.exiting
                && el.item_selected
                && el.role == "button"
                && el.path.contains("search-results")
        })
        .find_map(|el| el.label.clone());
    let focused = elements.iter().any(|el| {
        !el.exiting && el.key.as_deref() == Some("search-input") && el.focused
    });
    (selected, focused)
}

#[test]
fn down_then_enter_opens_the_second_result_not_the_first() {
    let mut runner = palette();
    type_str(&mut runner, "agent");
    assert_eq!(
        active(&runner),
        (Some("Message your agent".to_owned()), true)
    );
    runner.send_key(key(Key::Down));
    assert_eq!(
        active(&runner),
        (Some("Retry agent".to_owned()), true),
        "the field keeps focus while the active result moves"
    );
    runner.send_key(key(Key::Down));
    assert_eq!(
        active(&runner).0.as_deref(),
        Some("Retry agent"),
        "stops at the last"
    );
    runner.send_key(key(Key::Enter));
    assert!(
        matches!(route(&runner), Route::Run(ref id) if &*id.0 == "retry-run"),
        "{:?}",
        route(&runner)
    );
}

#[test]
fn typing_restarts_at_the_first_and_escape_still_closes() {
    let mut runner = palette();
    type_str(&mut runner, "agent");
    runner.send_key(key(Key::Down));
    runner.send_key(key(Key::Up));
    assert_eq!(active(&runner).0.as_deref(), Some("Message your agent"));
    runner.send_key(key(Key::Down));
    type_str(&mut runner, "zzz");
    assert_eq!(active(&runner).0, None, "no results, nothing active");
    runner.send_key(key(Key::Down));
    runner.send_key(key(Key::Enter));
    assert!(runner.state().overlay.is_search(), "nothing to open");
    for _ in 0..3 {
        runner.send_key(key(Key::Backspace));
    }
    assert_eq!(
        active(&runner).0.as_deref(),
        Some("Message your agent"),
        "an edit starts over"
    );
    runner.send_key(key(Key::Escape));
    assert!(!runner.state().overlay.is_search());
}

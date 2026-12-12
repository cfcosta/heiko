//! The search palette's keyboard: Up and Down move the active result
//! while the field keeps focus, and Enter opens exactly it (issue #107).

use heiko_crdt::dot::ReplicaId;
use heiko_ui_rune::{RuneScreenRunner, RuneShellState, ShellAction};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    workspace::headless::HeadlessWorkspace,
};
use rune::{Key, KeyEvent, Mods};

use crate::launch::{catalog, started};

fn key(key: Key) -> KeyEvent {
    KeyEvent {
        key,
        mods: Mods::default(),
    }
}

/// A palette open over a workspace with the run `retry-run`.
fn palette() -> RuneScreenRunner {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([8; 16]));
    ws.apply(&HostUpdate::Catalog(Box::new(catalog())), 1);
    ws.apply(&started("retry-run", "heiko", None), 2);
    ws.navigate(Route::inbox());
    let mut runner = RuneScreenRunner::new(
        RuneShellState::from_workspace(ws, 1440.0),
        (1440.0, 900.0),
    );
    runner.state_mut().apply(ShellAction::OpenSearch);
    runner.settle();
    runner
}

fn type_str(runner: &mut RuneScreenRunner, text: &str) {
    for ch in text.chars() {
        runner.send_key(key(Key::Text(ch.to_string())));
    }
}

/// The key of the result marked selected, and whether the field still
/// has focus.
fn active(runner: &RuneScreenRunner) -> (Option<String>, bool) {
    let elements = runner.elements();
    let selected = elements
        .iter()
        .filter(|el| el.item_selected)
        .filter_map(|el| el.key.clone())
        .find(|key| key.starts_with("search-"));
    let focused = elements
        .iter()
        .any(|el| el.key.as_deref() == Some("search-input") && el.focused);
    (selected, focused)
}

fn route(runner: &RuneScreenRunner) -> Route {
    runner.state().with_workspace(|ws| ws.route().clone())
}

#[test]
fn down_then_enter_opens_the_second_result_not_the_first() {
    let mut runner = palette();
    type_str(&mut runner, "run");
    assert_eq!(
        active(&runner),
        (Some("search-route-new-run".to_owned()), true)
    );
    runner.send_key(key(Key::Down));
    assert_eq!(
        active(&runner),
        (Some("search-run-retry-run".to_owned()), true),
        "the field keeps focus while the active result moves"
    );
    runner.send_key(key(Key::Down));
    assert_eq!(
        active(&runner).0.as_deref(),
        Some("search-run-retry-run"),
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
    type_str(&mut runner, "run");
    runner.send_key(key(Key::Down));
    runner.send_key(key(Key::Up));
    assert_eq!(active(&runner).0.as_deref(), Some("search-route-new-run"));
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
        Some("search-route-new-run"),
        "an edit starts over"
    );
    runner.send_key(key(Key::Escape));
    assert!(!runner.state().overlay.is_search());
}

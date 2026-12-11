//! The phone's Outbox (ADR 0081, #134): what waits for the computer is
//! listed on the paired and unreachable screens, with Send now and a
//! Discard for each, and the phone's header marks it.

use heiko_agent::tool::RunId;
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    pairing::{PairRequest, PairStep, PairingUpdate, Waiting},
    route::Route,
    workspace::WorkspaceEvent,
};

fn waiting() -> Vec<Waiting> {
    vec![
        Waiting {
            id: 7,
            what: "Message “ship it”".into(),
            run: Some(RunId("r".into())),
            sends: 3,
        },
        Waiting {
            id: 8,
            what: "Close the run".into(),
            run: None,
            sends: 0,
        },
    ]
}

fn phone(route: Route, unsent: Vec<Waiting>) -> RuneScreenRunner {
    let mut state = RuneShellState::new_workspace(390.0);
    state.update_workspace(|ws| {
        ws.pairing.update(PairingUpdate::Unsent(unsent));
        ((), Vec::new())
    });
    state.navigate_workspace(route);
    state.take_workspace_events();
    RuneScreenRunner::new(state, (390.0, 844.0))
}

fn ids(runner: &RuneScreenRunner) -> Vec<String> {
    runner.probed_boxes().into_iter().map(|b| b.id).collect()
}

#[test]
fn the_unreachable_and_paired_screens_list_what_waits() {
    for step in [PairStep::Unreachable, PairStep::Paired] {
        let runner = phone(Route::Pair(step), waiting());
        let ids = ids(&runner);
        for key in [
            "outbox",
            "outbox-entry-7",
            "outbox-entry-8",
            "outbox-discard-7",
            "outbox-send-now",
        ] {
            assert!(ids.iter().any(|id| id == key), "{key} on {step:?}");
        }
        assert!(runner.overflow_boxes().is_empty(), "{step:?}");
    }
    // Nothing waits: no list.
    let runner = phone(Route::Pair(PairStep::Paired), Vec::new());
    assert!(!ids(&runner).iter().any(|id| id == "outbox"));
}

#[test]
fn discard_and_send_now_ask_the_remote() {
    let mut runner = phone(Route::Pair(PairStep::Unreachable), waiting());
    runner.click("outbox-discard-7").expect("Discard");
    assert_eq!(
        runner.state_mut().take_workspace_events(),
        vec![WorkspaceEvent::Pair(PairRequest::Discard(7))]
    );
    runner.click("outbox-send-now").expect("Send now");
    assert_eq!(
        runner.state_mut().take_workspace_events(),
        vec![WorkspaceEvent::Pair(PairRequest::Retry)]
    );
}

#[test]
fn the_header_marks_what_waits_and_opens_it() {
    let mut runner = phone(Route::inbox(), waiting());
    assert!(ids(&runner).iter().any(|id| id == "phone-unsent"));
    runner.click("phone-unsent").expect("header mark");
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Pair(PairStep::Paired)
    );

    let runner = phone(Route::inbox(), Vec::new());
    assert!(!ids(&runner).iter().any(|id| id == "phone-unsent"));
}

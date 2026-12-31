//! Active work (ADR 0080, #131): every workspace's open runs on one page,
//! by lane, with open, stop and close, on the desktop and the phone.

use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::RunStatus,
    workspace::{HostCommand, WorkspaceEvent},
};

use crate::common::{
    DESKTOP,
    PHONE,
    click_label,
    has_live_text,
    install_default_root,
    make_catalog,
    make_run,
    make_runner,
    route,
};

/// Two workspaces, `heiko` open: a failed docbert run, a working heiko run
/// and an idle docbert run.
fn state(width: f32) -> RuneShellState {
    let catalog = make_catalog(&[
        ("agent-0199b283-f06a-722b-8c75-476700ee1000", "heiko"),
        ("agent-0199b283-f06a-722b-8c75-476700ee1001", "docbert"),
    ]);
    let mut state = RuneShellState::new_workspace(width);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    for view in [
        make_run(
            "failed",
            "failed",
            "agent-0199b283-f06a-722b-8c75-476700ee1001",
            RunStatus::Finished(StopReason::Error("x".into())),
        ),
        make_run(
            "working",
            "working",
            "agent-0199b283-f06a-722b-8c75-476700ee1000",
            RunStatus::Running,
        ),
        make_run(
            "idle",
            "idle",
            "agent-0199b283-f06a-722b-8c75-476700ee1001",
            RunStatus::Finished(StopReason::Stop),
        ),
    ] {
        state.apply_host_update(&HostUpdate::Run(Box::new(view)), 2);
    }
    state.select_owner(heiko_ui_plugin::sample::CEO);
    state.navigate_workspace(Route::Active);
    state.take_workspace_events();
    install_default_root(&mut state);
    state
}

fn text_position(runner: &RuneScreenRunner, needle: &str) -> usize {
    runner
        .elements()
        .into_iter()
        .rposition(|el| {
            !el.exiting
                && (el.text.as_deref() == Some(needle)
                    || el.label.as_deref() == Some(needle))
        })
        .unwrap_or_else(|| panic!("missing {needle:?}"))
}

#[test]
fn every_owners_runs_are_listed_by_lane_on_desktop_and_phone() {
    for size in [DESKTOP, PHONE] {
        let runner = RuneScreenRunner::new(state(size.0), size);
        assert!(runner.overflow_boxes().is_empty(), "{size:?}");
        let at = |needle: &str| text_position(&runner, needle);
        assert!(at("Needs you 1") < at("failed"));
        assert!(at("failed") < at("Working 1"));
        assert!(at("Working 1") < at("working"));
        assert!(at("working") < at("Idle 1"));
        assert!(at("Idle 1") < at("idle"));
        // A live run is stopped; one that is not, closed.
        let buttons: Vec<String> = runner
            .elements()
            .into_iter()
            .filter(|el| !el.exiting && el.role == "button")
            .filter_map(|el| el.label)
            .collect();
        assert_eq!(
            buttons.iter().filter(|l| l.as_str() == "Stop").count(),
            1,
            "{size:?}: {buttons:?}"
        );
        assert_eq!(
            buttons.iter().filter(|l| l.as_str() == "Close").count(),
            2,
            "{size:?}: {buttons:?}"
        );
    }
}

#[test]
fn a_row_opens_its_run_in_its_own_owner() {
    for size in [DESKTOP, PHONE] {
        let mut runner = RuneScreenRunner::new(state(size.0), size);
        click_label(&mut runner, "failed");
        assert_eq!(route(&runner), Route::Run(RunId("failed".into())));
        assert_eq!(
            runner.state().with_workspace(|ws| ws.owner),
            "agent-0199b283-f06a-722b-8c75-476700ee1001"
                .parse()
                .unwrap()
        );
    }
}

#[test]
fn stop_cancels_and_close_closes_on_every_device() {
    let mut runner = RuneScreenRunner::new(state(DESKTOP.0), DESKTOP);
    click_label(&mut runner, "Stop");
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|event| matches!(
            event,
            WorkspaceEvent::Command(HostCommand::Cancel { run }) if run.0.as_ref() == "working"
        )),
        "{events:?}"
    );

    let close_idle_key = runner
        .elements()
        .into_iter()
        .filter(|el| {
            !el.exiting
                && el.role == "button"
                && el.label.as_deref() == Some("Close")
        })
        .nth(1)
        .and_then(|el| el.key)
        .expect("Close button for idle run");
    runner.click(&close_idle_key).expect("Close");
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|event| matches!(
            event,
            WorkspaceEvent::Command(HostCommand::CloseRun { run, class_a: Some(_) })
                if run.0.as_ref() == "idle"
        )),
        "{events:?}"
    );
    assert!(!has_live_text(&runner, "idle"));
    assert!(!has_live_text(&runner, "Idle 1"));
}

#[test]
fn the_sidebar_and_more_reach_it_and_count_what_needs_you() {
    let mut desk = RuneScreenRunner::new(state(DESKTOP.0), DESKTOP);
    desk.state_mut().navigate_workspace(Route::board());
    desk.invalidate();
    desk.settle();
    click_label(&mut desk, "Active work");
    assert_eq!(route(&desk), Route::Active);
    assert!(has_live_text(&desk, "Needs you 1"));

    let mut phone = RuneScreenRunner::new(state(PHONE.0), PHONE);
    phone.state_mut().navigate_workspace(Route::More);
    phone.invalidate();
    phone.settle();
    click_label(&mut phone, "Active work");
    assert_eq!(route(&phone), Route::Active);
}

#[test]
fn nothing_open_says_so() {
    let catalog = make_catalog(&[(
        "agent-0199b283-f06a-722b-8c75-476700ee1000",
        "heiko",
    )]);
    let runner = make_runner(PHONE, &catalog, None, Route::Active);
    assert!(has_live_text(&runner, "No sessions are open."));
}

#[test]
fn sidebar_active_work_badge_excludes_finished_and_stopped_runs() {
    let catalog = make_catalog(&[(
        "agent-0199b283-f06a-722b-8c75-476700ee1000",
        "heiko",
    )]);
    let mut state = RuneShellState::new_workspace(DESKTOP.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    for (id, reason) in [
        ("done-run", StopReason::Stop),
        ("stopped-run", StopReason::Cancelled),
    ] {
        let run = make_run(
            id,
            id,
            "agent-0199b283-f06a-722b-8c75-476700ee1000",
            RunStatus::Finished(reason),
        );
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
        // Mark as viewed so unread == 0 (Idle lane, not NeedsYou).
        state.navigate_workspace(Route::Run(RunId(id.into())));
    }
    state.navigate_workspace(Route::board());
    state.take_workspace_events();
    install_default_root(&mut state);

    let runner = RuneScreenRunner::new(state, DESKTOP);
    assert!(
        !has_live_text(&runner, "2"),
        "finished/stopped runs must not increment the Active work sidebar badge"
    );
}

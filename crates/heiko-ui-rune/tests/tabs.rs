//! The open apps and runs as tabs (ADR 0093), in the real window.

use heiko_ui_plugin::agents::NAME;
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    route::Route,
    tabs::{DESKTOP as DESKTOP_TABS, PHONE as PHONE_TABS, TABS},
    update::HostUpdate,
    view::RunStatus,
    workspace::{HostCommand, WorkspaceEvent},
};
use serde_json::{Value, json};

use crate::common::{
    DESKTOP,
    PHONE,
    button_by_label,
    click_label,
    install_default_root,
    make_catalog,
    make_run,
    route,
};

const SIZES: [&str; 3] = ["App only", "App and chat", "Chat only"];
const COMPOSER: &str = "Message in the chat of customers";
const SALES: &str = "agent-0199b283-f06a-722b-8c75-476700ee1003";

fn app(id: &str) -> Value {
    let body = json!({"piece": "stack", "children": []});
    json!({
        "target": {"app": id, "version": "0199b283-f06a-722b-8c75-476700ee2001"},
        "installation": "0199b283-f06a-722b-8c75-476700ee2002",
        "can_revert": false,
        "made_by": SALES.strip_prefix("agent-"),
        "edited": {"at": 0, "by": {
            "kind": "agent", "agent": SALES.strip_prefix("agent-"),
        }},
        "view": {"title": id, "pages": [
            {"title": "All", "body": body}, {"title": "Due", "body": body},
        ]},
    })
}

fn catalog(apps: &[&str]) -> HostUpdate {
    let mut catalog = make_catalog(&[
        ("agent-0199b283-f06a-722b-8c75-476700ee1000", "heiko"),
        (SALES, "sales"),
    ]);
    let chats: Vec<_> = apps
        .iter()
        .map(|id| {
            json!({
                "app": id, "messages": [],
                "answers": SALES.strip_prefix("agent-"),
            })
        })
        .collect();
    let apps: Vec<_> = apps.iter().map(|id| app(id)).collect();
    catalog.plugin_data.insert(
        NAME.into(),
        json!({"agents": [{
            "id": SALES.strip_prefix("agent-"), "name": "sales",
            "purpose": "Knows every customer", "status": {"state": "waiting"},
            "triggers": [], "used_today": 0, "queued": 0,
            "grant": {"since": 0, "tokens": 0},
        }], "apps": apps, "chats": chats})
        .into(),
    );
    HostUpdate::catalog(catalog)
}

fn runner(size: (f32, f32), runs: usize) -> RuneScreenRunner {
    heiko_ui_state::plugins::install_if_unset(|| {
        heiko_ui_plugin::Registry::new().with(heiko_agents::AgentsUi)
    });
    let mut state = RuneShellState::new_workspace(size.0);
    state.apply_host_update(&catalog(&["customers"]), 1);
    for n in 0..runs {
        let title = format!("A run with a long title {n}");
        let run = make_run(
            &format!("run-{n}"),
            &title,
            "agent-0199b283-f06a-722b-8c75-476700ee1000",
            RunStatus::Running,
        );
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
    }
    state.select_owner(heiko_ui_plugin::sample::CEO);
    state.navigate_workspace(Route::Active);
    state.take_workspace_events();
    install_default_root(&mut state);
    RuneScreenRunner::new(state, size)
}

fn go(runner: &mut RuneScreenRunner, to: Route) {
    runner.state_mut().navigate_workspace(to);
    runner.invalidate();
    runner.settle();
}

/// The titles in the strip, from the left.
fn strip(runner: &RuneScreenRunner) -> Vec<String> {
    tabs(runner)
        .into_iter()
        .map(|tab| tab.label.unwrap())
        .collect()
}

/// The tabs at the top of the window, beside the sidebar.
fn tabs(runner: &RuneScreenRunner) -> Vec<rune::ElementInfo> {
    let mut tabs: Vec<_> = runner
        .elements()
        .into_iter()
        .filter(|el| {
            let [x, y, ..] = el.rect;
            !el.exiting
                && el.role == "button"
                && x > 244.
                && y < 40.
                && !el.label.as_ref().is_some_and(|l| {
                    l.starts_with("Close ") || SIZES.contains(&l.as_str())
                })
        })
        .collect();
    tabs.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]));
    tabs
}

fn saved_tabs(runner: &mut RuneScreenRunner) -> usize {
    let events = runner.state_mut().take_workspace_events();
    let saved = |event: &&WorkspaceEvent| {
        matches!(event, WorkspaceEvent::Command(HostCommand::Ui { event, .. })
            if event.plugin == TABS)
    };
    events.iter().filter(saved).count()
}

#[test]
fn an_agents_app_opens_from_any_workspace_in_a_tab_that_can_close() {
    let mut runner = runner(DESKTOP, 1);
    assert!(strip(&runner).is_empty());
    go(&mut runner, Route::run_id("run-0"));
    click_label(&mut runner, "customers");
    assert_eq!(strip(&runner), ["A run with a long title 0", "customers"]);
    assert!(
        matches!(route(&runner), Route::Plugin { page, .. } if page == "app")
    );
    assert_eq!(saved_tabs(&mut runner), 2);

    let run = tabs(&runner)[0].key.clone().unwrap();
    runner.click(&run).unwrap();
    assert_eq!(route(&runner), Route::run_id("run-0"));
    assert_eq!(runner.state().active_owner(), heiko_ui_plugin::sample::CEO);
    assert_eq!(saved_tabs(&mut runner), 0);

    click_label(&mut runner, "Close A run with a long title 0");
    assert_eq!(strip(&runner), ["customers"]);
    assert!(
        matches!(route(&runner), Route::Plugin { page, .. } if page == "app")
    );
}

#[test]
fn a_removed_app_hides_its_tab_until_it_comes_back() {
    let mut runner = runner(DESKTOP, 1);
    click_label(&mut runner, "customers");
    go(&mut runner, Route::run_id("run-0"));
    for (apps, shown) in [(&[][..], 1), (&["customers"][..], 2)] {
        runner.state_mut().apply_host_update(&catalog(apps), 3);
        runner.invalidate();
        runner.settle();
        assert_eq!(tabs(&runner).len(), shown);
    }
}

#[test]
fn a_crowded_strip_keeps_every_tab_in_the_window_without_overlap() {
    let mut runner = runner(DESKTOP, 20);
    for n in 0..20 {
        go(&mut runner, Route::run_id(format!("run-{n}")));
    }
    let tabs = tabs(&runner);
    assert_eq!(tabs.len(), 20);
    for pair in tabs.windows(2) {
        let ([x, y, w, _], next) = (pair[0].rect, pair[1].rect);
        assert!(w > 0. && x + w <= next[0] + 0.5, "{pair:?}");
        assert_eq!(y, next[1]);
    }
    let [x, _, w, _] = tabs[19].rect;
    assert!(x + w <= DESKTOP.0, "{x} + {w}");
    assert!(
        button_by_label(&runner, "Close A run with a long title 19").is_some()
    );
    let overflow = runner.overflow_boxes();
    assert!(overflow.is_empty(), "{overflow:?}");
}

/// An app's tab shows the app, its chat, or both, and each tab
/// comes back at the size it had.
#[test]
fn an_app_and_its_chat_share_the_tab_in_three_sizes() {
    let mut runner = runner(DESKTOP, 1);
    let shows = |runner: &RuneScreenRunner| {
        let has = |label: &str| {
            runner
                .elements()
                .iter()
                .any(|el| !el.exiting && el.label.as_deref() == Some(label))
        };
        (has("Due"), has(COMPOSER))
    };
    click_label(&mut runner, "customers");
    assert_eq!(shows(&runner), (true, true));
    click_label(&mut runner, "Chat only");
    assert_eq!(shows(&runner), (false, true));
    assert_eq!(saved_tabs(&mut runner), 2);

    go(&mut runner, Route::run_id("run-0"));
    assert!(button_by_label(&runner, "Chat only").is_none());
    click_label(&mut runner, "customers");
    assert_eq!(shows(&runner), (false, true));
    click_label(&mut runner, "App only");
    assert_eq!(shows(&runner), (true, false));
}

/// A window too narrow for two halves shows the app first and offers the
/// chat in its place.
#[test]
fn a_narrow_window_shows_one_half_of_a_tab() {
    let mut runner = runner((1000., 800.), 0);
    click_label(&mut runner, "customers");
    assert!(button_by_label(&runner, "App and chat").is_none());
    click_label(&mut runner, "Chat only");
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| { !el.exiting && el.label.as_deref() == Some(COMPOSER) })
    );
}

/// Which device's tabs were saved.
fn saved_for(runner: &mut RuneScreenRunner) -> Vec<String> {
    let events = runner.state_mut().take_workspace_events();
    events
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::Command(HostCommand::Ui { event, .. })
                if event.plugin == TABS =>
            {
                Some(event.key)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_paired_phone_never_writes_the_computers_tabs() {
    let mut narrow = runner(PHONE, 1);
    go(&mut narrow, Route::run_id("run-0"));
    assert_eq!(saved_for(&mut narrow), [DESKTOP_TABS]);
    let mut paired = runner(PHONE, 1);
    paired.state_mut().use_remote_shell();
    go(&mut paired, Route::run_id("run-0"));
    assert_eq!(saved_for(&mut paired), [PHONE_TABS]);
}

#[test]
fn a_phone_shows_an_app_or_its_chat() {
    let mut runner = runner(PHONE, 1);
    click_label(&mut runner, "More");
    click_label(&mut runner, "customers");
    let shown = route(&runner);
    assert!(matches!(&shown, Route::Plugin { page, .. } if page == "app"));
    assert!(button_by_label(&runner, "App and chat").is_none());
    let composer = |runner: &RuneScreenRunner| {
        runner
            .elements()
            .iter()
            .any(|el| !el.exiting && el.label.as_deref() == Some(COMPOSER))
    };
    assert!(!composer(&runner));
    click_label(&mut runner, "Chat only");
    assert!(composer(&runner));
    assert_eq!(route(&runner), shown);
    click_label(&mut runner, "App only");
    assert!(!composer(&runner));
}

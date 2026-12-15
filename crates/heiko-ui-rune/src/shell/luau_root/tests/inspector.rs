use std::sync::{LazyLock, Mutex};

use heiko_ui_client::inspector::{ContributionPoint, Placement};
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    UiPlugin,
    ViewCx,
    points::{self, AtRun, PaneView},
    tree::{ButtonSize, Kind, Node},
};
use heiko_ui_state::{route::Route, view::Item, workspace::WorkspaceEvent};
use serde_json::{Value, json};

use super::{harness::*, *};
use crate::shell::luau_root::inspector::FETCH_PREFIX;

const INSPECTOR_ROOT: &str = r#"
local ui = require("heiko").ui
local run_header = require("run-header")
local transcript_page = require("transcript-page")
local inspector = require("inspector")
local phone_navigation = require("phone-navigation")
return ui.root { id = "window", render = function(window, nav, _, children)
    local content = ui.stack({})
    if window.run_chrome then
        local run_body = if window.transcript_page and window.run_chrome.available
            then transcript_page.render(window.transcript_page, window, nav, children)
            else ui.stack({})
        local insp = window.inspector
        local details_toggle = if insp and window.phone_navigation == nil
            then inspector.render_toggle(insp, nav)
            else nil
        local run_view = run_header.render(window.run_chrome, window, nav, run_body, children, details_toggle)
        if insp and insp.placement == "pane" and insp.open then
            content = ui.split(inspector.render_panel(insp, window, nav, children), run_view, 280)
        else
            content = run_view
        end
    end
    local overlays = {}
    local insp = window.inspector
    local inspector_drawer_id = nil
    if insp and insp.placement == "drawer" then
        local anchor = if window.phone_navigation then "phone-details" else "inspector-toggle"
        table.insert(overlays, inspector.render_drawer(insp, window, nav, children, anchor))
        if window.phone_navigation then
            inspector_drawer_id = inspector.DRAWER
        end
    end
    if window.phone_navigation and window.phone_drawer then
        local drawer
        content, drawer = phone_navigation.render(window, nav, content, nil, inspector_drawer_id)
        table.insert(overlays, drawer)
    end
    if #overlays > 0 then
        return ui.window(content, overlays)
    end
    return content
end }
"#;

const INSPECTOR_PLUGIN: &str = "test-inspector-plugin";
const PANE_PLUGIN: &str = "test-pane-plugin";

#[derive(Default)]
struct PluginFixtures {
    show_inspector: bool,
    show_pane: bool,
    broken_inspector: bool,
}

static FIXTURES: LazyLock<Mutex<PluginFixtures>> =
    LazyLock::new(|| Mutex::new(PluginFixtures::default()));

struct TestInspectorPlugin;

impl UiPlugin for TestInspectorPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        INSPECTOR_PLUGIN
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::INSPECTOR.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::INSPECTOR,
            |at: &AtRun, _view: &mut ViewCx<'_, Self>| {
                let cfg = FIXTURES.lock().unwrap();
                if !cfg.show_inspector {
                    return None;
                }
                if cfg.broken_inspector {
                    return Some(Node::stack([
                        Node::heading("Inspector Panel"),
                        Node::text("Broken panel error state"),
                    ]));
                }
                Some(Node::stack([
                    Node::heading("Inspector Panel"),
                    Node::text(format!("Private output for {}", at.run.id.0)),
                    Node::Fetched {
                        key: format!("inspect-fetch-{}", at.run.id.0),
                        fetch: json!({
                            "action": "load_inspector",
                            "run": at.run.id.0.as_ref(),
                        }),
                    },
                    Node::button(
                        "Inspect Action",
                        Kind::Primary,
                        ButtonSize::Medium,
                        "inspect_act",
                        json!({ "run": at.run.id.0.as_ref() }),
                    ),
                ]))
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle
            .act(json!({ "owner": INSPECTOR_PLUGIN, "action": action, "args": args }));
    }
}

struct TestPanePlugin;

impl UiPlugin for TestPanePlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        PANE_PLUGIN
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::PANE.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::PANE,
            |at: &AtRun, _view: &mut ViewCx<'_, Self>| {
                let cfg = FIXTURES.lock().unwrap();
                if !cfg.show_pane {
                    return None;
                }
                Some(PaneView {
                    title: "Goal Pane".into(),
                    body: Node::stack([
                        Node::text(format!("Pane body for {}", at.run.id.0)),
                        Node::Fetched {
                            key: format!("pane-fetch-{}", at.run.id.0),
                            fetch: json!({
                                "action": "load_pane",
                                "run": at.run.id.0.as_ref(),
                            }),
                        },
                        Node::button(
                            "Pane Action",
                            Kind::Primary,
                            ButtonSize::Medium,
                            "pane_act",
                            json!({ "run": at.run.id.0.as_ref() }),
                        ),
                    ]),
                    fresh: 0,
                })
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle.act(
            json!({ "owner": PANE_PLUGIN, "action": action, "args": args }),
        );
    }
}

fn install_test_plugins(show_inspector: bool, show_pane: bool) {
    heiko_ui_state::plugins::install_if_unset(|| {
        heiko_ui_plugin::Registry::new()
            .with(TestInspectorPlugin)
            .with(TestPanePlugin)
    });
    *FIXTURES.lock().unwrap() = PluginFixtures {
        show_inspector,
        show_pane,
        broken_inspector: false,
    };
}

fn inspector_state(width: f32) -> RuneShellState {
    let mut state = workspace(width);
    state.window_size = (width, 900.0);
    let mut run_one = RunView::new(
        RunId("run-1".into()),
        "Alpha Run",
        "coder",
        "gpt-6.2-sol",
    )
    .in_project("work", "work");
    run_one.items = vec![
        Item::User("private-run-1-secret".into()),
        Item::Text("Run one assistant answer".into()),
    ];
    let mut run_two =
        RunView::new(RunId("run-2".into()), "Beta Run", "coder", "gpt-6.2-sol")
            .in_project("work", "work");
    run_two.items = vec![
        Item::User("run-2-only-prompt".into()),
        Item::Text("Run two assistant answer".into()),
    ];
    state.apply_host_update(&HostUpdate::Run(Box::new(run_one)), 0);
    state.apply_host_update(&HostUpdate::Run(Box::new(run_two)), 0);
    state.navigate_workspace(Route::Run(RunId("run-1".into())));
    install_default_root_with(
        &mut state,
        INSPECTOR_ROOT,
        &[
            "run-header",
            "transcript-page",
            "inspector",
            "phone-navigation",
            "sidebar",
        ],
    );
    state.take_workspace_events();
    state
}

fn find_button(runner: &RuneScreenRunner, label: &str) -> Option<ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting
            && el.role == "button"
            && (el.label.as_deref() == Some(label)
                || el.text.as_deref() == Some(label))
    })
}

fn focused_key(runner: &RuneScreenRunner) -> Option<String> {
    runner
        .elements()
        .into_iter()
        .find(|el| !el.exiting && el.focused)
        .and_then(|el| el.key)
}

#[test]
fn client_inspector_desktop_pane_events_plugin_panels_resize_and_drawer_focus_restore()
 {
    install_test_plugins(true, true);
    let mut runner =
        RuneScreenRunner::new(inspector_state(1440.0), (1440.0, 900.0));
    let live = live_root(&runner);

    // 1. Desktop pane starts open on Details; Events collapsed; hidden plugin sections NOT fetched.
    {
        let guard = live.lock().unwrap();
        let insp = guard.input.as_ref().unwrap().inspector.as_ref().unwrap();
        assert_eq!(insp.view.placement, Placement::Pane);
        assert!(insp.view.open);
        assert_eq!(insp.view.selected, "details");
        assert!(!insp.view.events_open);
        assert!(insp.view.events.is_empty());
        assert!(!insp.view.has_panel_body);
        assert_eq!(insp.view.tabs.len(), 2);
        assert_eq!(insp.view.tabs[0].owner, INSPECTOR_PLUGIN);
        assert_eq!(insp.view.tabs[0].point, ContributionPoint::Inspector);
        assert_eq!(insp.view.tabs[1].owner, PANE_PLUGIN);
        assert_eq!(insp.view.tabs[1].point, ContributionPoint::Pane);
        assert!(guard.inspector_panel.is_none());
    }
    assert!(
        runner.state().pending_fetches.lock().unwrap().is_empty(),
        "hidden plugin panels must not queue fetches"
    );

    // 2. Expand Events and verify bounded event summaries render; collapse back.
    let events_btn = find_button(&runner, "Events (2)")
        .expect("Events toggle button")
        .key
        .unwrap();
    runner.click(&events_btn).unwrap();
    assert!(has_text_substr(&runner, "private-run-1-secret"));
    let events_btn = find_button(&runner, "Events (2)")
        .expect("Events toggle button")
        .key
        .unwrap();
    runner.click(&events_btn).unwrap();
    {
        let guard = live.lock().unwrap();
        let insp = guard.input.as_ref().unwrap().inspector.as_ref().unwrap();
        assert!(!insp.view.events_open);
        assert!(insp.view.events.is_empty());
    }

    // 3. Select INSPECTOR plugin panel -> verifies owner, scoped fetch ONLY for selected owner, and authorized action.
    let insp_tab = find_button(&runner, "Inspector Panel")
        .expect("Inspector Panel tab")
        .key
        .unwrap();
    runner.click(&insp_tab).unwrap();
    {
        let guard = live.lock().unwrap();
        let insp = guard.input.as_ref().unwrap().inspector.as_ref().unwrap();
        assert_eq!(insp.view.selected, format!("inspector:{INSPECTOR_PLUGIN}"));
        assert_eq!(insp.view.run, "run-1");
        assert!(insp.view.has_panel_body);
        let (panel_id, _) = guard.inspector_panel.as_ref().unwrap();
        assert_eq!(panel_id, &format!("inspector:{INSPECTOR_PLUGIN}"));
    }
    {
        let fetches = runner.state().pending_fetches.lock().unwrap();
        assert!(
            fetches.iter().any(|(p, k, _)| {
                p == INSPECTOR_PLUGIN && k.starts_with(FETCH_PREFIX)
            }),
            "selected INSPECTOR panel should queue its scoped fetch"
        );
        assert!(
            !fetches.iter().any(|(p, _, _)| p == PANE_PLUGIN),
            "unselected PANE panel must not queue a fetch"
        );
    }
    runner.state_mut().take_workspace_events();
    let act_btn = find_button(&runner, "Inspect Action")
        .expect("Inspect Action button")
        .key
        .unwrap();
    runner.click(&act_btn).unwrap();
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    match &events[0] {
        WorkspaceEvent::PluginAct { plugin, action, .. } => {
            assert_eq!(plugin, INSPECTOR_PLUGIN);
            assert_eq!(
                action,
                &json!({
                    "owner": INSPECTOR_PLUGIN,
                    "action": "inspect_act",
                    "args": { "run": "run-1" },
                })
            );
        }
        other => panic!("expected PluginAct, got {other:?}"),
    }

    // 4. Select PANE plugin panel -> verifies owner and authorized action.
    let pane_tab = find_button(&runner, "Goal Pane")
        .expect("Goal Pane tab")
        .key
        .unwrap();
    runner.click(&pane_tab).unwrap();
    {
        let guard = live.lock().unwrap();
        let insp = guard.input.as_ref().unwrap().inspector.as_ref().unwrap();
        assert_eq!(insp.view.selected, format!("pane:{PANE_PLUGIN}"));
        assert!(insp.view.has_panel_body);
    }
    runner.state_mut().take_workspace_events();
    let pane_btn = find_button(&runner, "Pane Action")
        .expect("Pane Action button")
        .key
        .unwrap();
    runner.click(&pane_btn).unwrap();
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    match &events[0] {
        WorkspaceEvent::PluginAct { plugin, action, .. } => {
            assert_eq!(plugin, PANE_PLUGIN);
            assert_eq!(
                action,
                &json!({
                    "owner": PANE_PLUGIN,
                    "action": "pane_act",
                    "args": { "run": "run-1" },
                })
            );
        }
        other => panic!("expected PluginAct, got {other:?}"),
    }

    // 5. Resize desktop -> phone: inspector pane closes, drawer does NOT unexpectedly open.
    runner.resize(390.0, 844.0);
    runner.state_mut().window_size = (390.0, 844.0);
    runner.invalidate();
    runner.settle();
    {
        let guard = live.lock().unwrap();
        let insp = guard.input.as_ref().unwrap().inspector.as_ref().unwrap();
        assert_eq!(insp.view.placement, Placement::Drawer);
        assert!(!insp.view.open);
        assert!(guard.inspector_panel.is_none());
    }

    // 6. Focus opener on phone, open drawer, verify dialog, dismiss drawer, verify focus restored to opener.
    let opener = find_button(&runner, "Details")
        .expect("phone Details opener")
        .key
        .unwrap();
    assert!(runner.accessibility_action(
        &opener,
        rune::accesskit::Action::Focus,
        None
    ));
    runner.click(&opener).unwrap();
    assert!(
        runner.elements().iter().any(|el| {
            !el.exiting
                && el.key.as_deref() == Some("client-overlay-inspector-drawer")
        }),
        "inspector drawer overlay must mount"
    );
    let close = find_button(&runner, "Close")
        .expect("drawer Close button")
        .key
        .unwrap();
    runner.click(&close).unwrap();
    assert!(
        !runner.elements().iter().any(|el| {
            !el.exiting
                && el.key.as_deref() == Some("client-overlay-inspector-drawer")
        }),
        "dismissed drawer must unmount"
    );
    assert_eq!(
        focused_key(&runner).as_deref(),
        Some(opener.as_str()),
        "dismissing drawer must restore focus to the exact opener"
    );

    // 7. Re-open drawer on phone, then resize back to desktop: drawer reconciles away cleanly.
    runner.click(&opener).unwrap();
    runner.resize(1440.0, 900.0);
    runner.state_mut().window_size = (1440.0, 900.0);
    runner.invalidate();
    runner.settle();
    assert!(!runner.elements().iter().any(|el| {
        !el.exiting
            && el.key.as_deref() == Some("client-overlay-inspector-drawer")
    }));
    {
        let guard = live.lock().unwrap();
        let insp = guard.input.as_ref().unwrap().inspector.as_ref().unwrap();
        assert_eq!(insp.view.placement, Placement::Pane);
        assert!(insp.view.open);
    }
}

#[test]
fn client_inspector_two_windows_independent_state() {
    install_test_plugins(true, true);
    let mut win_a =
        RuneScreenRunner::new(inspector_state(1440.0), (1440.0, 900.0));
    let mut state_b = inspector_state(1440.0);
    state_b.navigate_workspace(Route::Run(RunId("run-2".into())));
    let mut win_b = RuneScreenRunner::new(state_b, (1440.0, 900.0));

    // Window A selects Inspector Panel on run-1 and emits an action.
    let tab_a = find_button(&win_a, "Inspector Panel")
        .expect("win A Inspector Panel tab")
        .key
        .unwrap();
    win_a.click(&tab_a).unwrap();

    // Window B expands Events on run-2 while staying on Details.
    let events_b = find_button(&win_b, "Events (2)")
        .expect("win B Events toggle")
        .key
        .unwrap();
    win_b.click(&events_b).unwrap();

    {
        let live_a = live_root(&win_a);
        let guard_a = live_a.lock().unwrap();
        let insp_a =
            guard_a.input.as_ref().unwrap().inspector.as_ref().unwrap();
        assert_eq!(insp_a.view.run, "run-1");
        assert_eq!(
            insp_a.view.selected,
            format!("inspector:{INSPECTOR_PLUGIN}")
        );
        assert!(!insp_a.view.events_open);
    }
    {
        let live_b = live_root(&win_b);
        let guard_b = live_b.lock().unwrap();
        let insp_b =
            guard_b.input.as_ref().unwrap().inspector.as_ref().unwrap();
        assert_eq!(insp_b.view.run, "run-2");
        assert_eq!(insp_b.view.selected, "details");
        assert!(insp_b.view.events_open);
    }

    // Window A emits PluginAct for run-1; Window B emits nothing.
    win_a.state_mut().take_workspace_events();
    win_b.state_mut().take_workspace_events();
    let act_a = find_button(&win_a, "Inspect Action")
        .expect("win A Inspect Action")
        .key
        .unwrap();
    win_a.click(&act_a).unwrap();
    assert_eq!(win_a.state_mut().take_workspace_events().len(), 1);
    assert!(win_b.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_inspector_removed_panel_run_switch_and_broken_panel_recovery() {
    install_test_plugins(true, true);
    let mut runner =
        RuneScreenRunner::new(inspector_state(1440.0), (1440.0, 900.0));
    let live = live_root(&runner);

    // Focus composer before interacting with inspector.
    assert!(runner.accessibility_action(
        "composer-input",
        rune::accesskit::Action::Focus,
        None
    ));
    assert_eq!(focused_key(&runner).as_deref(), Some("composer-input"));

    // Select Inspector Panel and capture its tab handle before removing the panel.
    let insp_tab = find_button(&runner, "Inspector Panel")
        .expect("Inspector Panel tab")
        .key
        .unwrap();
    let stale_handle = {
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        let control = rendered
            .frame
            .targets
            .iter()
            .find_map(|(control, effect)| match effect {
                Effect::Dispatch(value)
                    if value.get("kind").and_then(|v| v.as_str())
                        == Some("inspector_select")
                        && value.get("section").and_then(|v| v.as_str())
                            == Some(&format!(
                                "inspector:{INSPECTOR_PLUGIN}"
                            )) =>
                {
                    Some(control.clone())
                }
                _ => None,
            })
            .expect("select handle");
        guard.registry.handle(rendered.mount, &control).unwrap()
    };
    runner.click(&insp_tab).unwrap();

    // Remove the selected panel -> inspector falls back to Details; stale handle is rejected.
    FIXTURES.lock().unwrap().show_inspector = false;
    runner.invalidate();
    runner.settle();
    {
        let guard = live.lock().unwrap();
        let insp = guard.input.as_ref().unwrap().inspector.as_ref().unwrap();
        assert_eq!(insp.view.selected, "details");
        assert!(!insp.view.has_panel_body);
        assert!(guard.inspector_panel.is_none());
    }
    runner.state_mut().take_workspace_events();
    {
        let mut guard = live.lock().unwrap();
        guard.activate(runner.state_mut(), stale_handle, Source::Pointer);
    }
    runner.invalidate();
    runner.settle();
    assert!(runner.state_mut().take_workspace_events().is_empty());
    {
        let guard = live.lock().unwrap();
        let insp = guard.input.as_ref().unwrap().inspector.as_ref().unwrap();
        assert_eq!(insp.view.selected, "details");
    }

    // Switch runs from run-1 to run-2: no private output from run-1 leaks.
    runner.state_mut().inspector_events_open = true;
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-2".into())));
    runner.invalidate();
    runner.settle();
    assert!(
        !has_text_substr(&runner, "private-run-1-secret"),
        "private output from run-1 must never appear in run-2 inspector"
    );
    assert!(has_text_substr(&runner, "run-2-only-prompt"));

    // Broken panel on phone drawer cannot trap Back or prevent recovery.
    {
        let mut cfg = FIXTURES.lock().unwrap();
        cfg.show_inspector = true;
        cfg.broken_inspector = true;
    }
    runner.resize(390.0, 844.0);
    runner.state_mut().window_size = (390.0, 844.0);
    runner.invalidate();
    runner.settle();
    let opener = find_button(&runner, "Details")
        .expect("phone Details opener")
        .key
        .unwrap();
    runner.click(&opener).unwrap();
    let broken_tab = find_button(&runner, "Inspector Panel")
        .expect("broken Inspector Panel tab")
        .key
        .unwrap();
    runner.click(&broken_tab).unwrap();
    assert!(has_text_substr(&runner, "Broken panel error state"));
    runner.state_mut().apply(ShellAction::GoBack);
    runner.invalidate();
    runner.settle();
    assert!(
        !runner.elements().iter().any(|el| {
            !el.exiting
                && el.key.as_deref() == Some("client-overlay-inspector-drawer")
        }),
        "Back must dismiss drawer even when a broken panel is selected"
    );
}

#[test]
fn client_inspector_hides_duplicate_details_tab_and_renders_limits_meters() {
    install_test_plugins(false, false);
    let mut state = inspector_state(1440.0);
    state.update_workspace(|ws| {
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id.0.as_ref() == "run-1")
            .unwrap();
        run.turn = 5;
        run.usage.tokens = 81_000;
        run.limits = heiko_ui_state::view::Limits {
            max_turns: Some(20),
            max_tokens: Some(1_000_000),
            timeout: Some(std::time::Duration::from_secs(600)),
            elapsed: std::time::Duration::from_secs(0),
        };
        ((), vec![])
    });
    let runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    let live = live_root(&runner);

    // No plugin tabs => no redundant "Details" tab pill inside the inspector panel.
    {
        let guard = live.lock().unwrap();
        let insp = guard.input.as_ref().unwrap().inspector.as_ref().unwrap();
        assert!(insp.view.tabs.is_empty());
        let details = insp.view.details.as_ref().expect("details projected");
        assert_eq!(details.limits.len(), 3);
        assert_eq!(details.limits[0].label, "Turns");
        assert_eq!(details.limits[0].value, "5 / 20");
        assert_eq!(details.limits[0].meter, "6/24");
        assert_eq!(details.limits[1].label, "Tokens");
        assert_eq!(details.limits[1].value, "81k / 1.0M");
        assert_eq!(details.limits[1].meter, "2/24");
        assert_eq!(details.limits[2].label, "Time");
        assert_eq!(details.limits[2].value, "0:00 / 10:00");
        assert_eq!(details.limits[2].meter, "0/24");
    }
    assert!(
        !runner.elements().iter().any(|el| {
            !el.exiting && el.key.as_deref() == Some("inspector-tab-details")
        }),
        "single-tab inspector must not render duplicate Details pill tab"
    );
    assert!(has_text(&runner, "Limits"));
    assert!(has_text(&runner, "Turns  5 / 20"));
    assert!(has_text(&runner, "Tokens  81k / 1.0M"));
    assert!(has_text(&runner, "Time  0:00 / 10:00"));
}

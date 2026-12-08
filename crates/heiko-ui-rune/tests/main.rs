//! Integration and property-based state-machine tests for `heiko-ui-rune`.

use hegel::{TestCase, generators as gs};
use heiko_ui_data::theme::{NARROW_MAX_PX, PHONE_MAX_PX};
use heiko_ui_rune::{
    MAX_BACK_STACK,
    RuneScreenRunner,
    RuneShellState,
    RunnerCommand,
    RunnerResponse,
    ShellAction,
    ShellCommand,
    ShellLayout,
    ShellRoute,
};
use rune::{Key, KeyEvent, Mods};

const ALL_ROUTES: &[&str] = &[
    "inbox",
    "new_run",
    "run:run-1",
    "history",
    "models",
    "plugins",
    "repositories",
    "setup",
    "pairing",
];

#[test]
fn desktop_narrow_and_phone_render_every_route_without_horizontal_overflow() {
    let viewports = [
        ("desktop", (1440.0, 900.0), ShellLayout::Desktop),
        ("narrow", (900.0, 800.0), ShellLayout::Narrow),
        ("phone", (390.0, 844.0), ShellLayout::Phone),
    ];

    for (name, viewport, expected_layout) in viewports {
        let mut runner = RuneScreenRunner::sample(viewport);
        assert_eq!(runner.state().layout, expected_layout, "{name} layout");

        for slug in ALL_ROUTES {
            let route = ShellRoute::parse(slug).expect("valid route slug");
            runner.open(route.clone());
            let overflows = runner.overflow_boxes();
            assert!(
                overflows.is_empty(),
                "{name} ({viewport:?}) route {slug} had horizontal overflows: {overflows:#?}"
            );
        }
    }
}

#[test]
fn phone_drawer_and_search_palette_render_without_horizontal_overflow() {
    let mut runner = RuneScreenRunner::sample((390.0, 844.0));
    runner.click("tab-more").expect("click More tab on phone");
    assert!(runner.state().overlay.is_phone_drawer());
    let drawer_overflows = runner.overflow_boxes();
    assert!(
        drawer_overflows.is_empty(),
        "phone drawer overflowed: {drawer_overflows:#?}"
    );

    runner
        .click("drawer-nav-models")
        .expect("click Models in phone drawer");
    assert_eq!(runner.state().route, ShellRoute::Models);
    assert!(!runner.state().overlay.is_phone_drawer());

    runner.click("btn-search").expect("open search on phone");
    assert!(runner.state().overlay.is_search());
    let search_overflows = runner.overflow_boxes();
    assert!(
        search_overflows.is_empty(),
        "phone search palette overflowed: {search_overflows:#?}"
    );
}

#[test]
fn sidebar_nav_and_back_button_navigate_between_routes() {
    let mut runner = RuneScreenRunner::sample((1440.0, 900.0));
    assert_eq!(runner.state().route, ShellRoute::Inbox);

    runner.click("nav-history").expect("click History");
    assert_eq!(runner.state().route, ShellRoute::History);
    assert_eq!(runner.state().back_stack, vec![ShellRoute::Inbox]);

    runner.click("nav-plugins").expect("click Plugins");
    assert_eq!(runner.state().route, ShellRoute::Plugins);

    runner.send_key(KeyEvent {
        key: Key::Left,
        mods: Mods {
            alt: true,
            ..Mods::default()
        },
    });
    assert_eq!(runner.state().route, ShellRoute::History);

    runner.click("btn-inspector").expect("toggle inspector off");
    assert!(!runner.state().inspector_open);
    assert!(!runner.state().inspector_visible());
}

#[test]
fn submitting_new_run_emits_new_run_command_and_opens_run() {
    let mut runner = RuneScreenRunner::sample((1440.0, 900.0));
    runner.open(ShellRoute::NewRun);
    runner.state_mut().drain_commands();

    runner.set_composer("Add keyboard shortcuts for search");
    runner.click("composer-submit").expect("click Start run");

    let commands = runner.state_mut().drain_commands();
    assert!(
        commands.iter().any(|cmd| matches!(
            cmd,
            ShellCommand::NewRun { prompt, .. }
                if prompt == "Add keyboard shortcuts for search"
        )),
        "expected ShellCommand::NewRun, got {commands:?}"
    );
    assert!(matches!(runner.state().route, ShellRoute::Run(_)));
}

#[test]
fn slash_popover_appears_and_applies_command() {
    let mut runner = RuneScreenRunner::sample((1440.0, 900.0));
    runner.open(ShellRoute::NewRun);
    runner.set_composer("/g");

    let elements = runner.probed_boxes();
    assert!(
        elements.iter().any(|b| b.id == "slash-popover"),
        "expected slash-popover in elements"
    );

    runner.click("slash-goal").expect("click /goal suggestion");
    assert_eq!(runner.state().composer_text(), "/goal ");
}

#[test]
fn ctrl_k_and_escape_toggle_search_palette() {
    let mut runner = RuneScreenRunner::sample((1440.0, 900.0));
    assert!(!runner.state().overlay.is_search());

    runner.send_key(KeyEvent {
        key: Key::Command('k'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    assert!(runner.state().overlay.is_search());

    runner.send_key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    assert!(!runner.state().overlay.is_search());
}

#[test]
fn screen_runner_json_protocol_handles_all_commands() {
    let mut runner = RuneScreenRunner::sample((1440.0, 900.0));

    let open = runner
        .execute_json(r#"{"cmd":"open","route":"run:run-1"}"#)
        .expect("open json");
    assert_eq!(open["kind"], "ok");
    assert_eq!(open["state"]["route"]["screen"], "run");
    assert_eq!(open["state"]["route"]["id"], "run-1");

    let resize = runner
        .execute_json(r#"{"cmd":"resize","width":900,"height":800}"#)
        .expect("resize json");
    assert_eq!(resize["state"]["layout"], "narrow");
    assert_eq!(resize["state"]["inspector_visible"], false);

    let elements = runner
        .execute_json(r#"{"cmd":"elements"}"#)
        .expect("elements json");
    assert_eq!(elements["kind"], "elements");
    assert_eq!(elements["overflow_ids"], serde_json::json!([]));

    let events = runner
        .execute_json(r#"{"cmd":"events"}"#)
        .expect("events json");
    assert_eq!(events["kind"], "events");
    assert!(!events["events"].as_array().unwrap().is_empty());

    let state = runner
        .execute_json(r#"{"cmd":"state"}"#)
        .expect("state json");
    assert_eq!(state["kind"], "state");

    let resp = runner.execute(RunnerCommand::Open {
        route: "unknown".to_owned(),
    });
    assert!(matches!(resp, RunnerResponse::Error { .. }));
}

/// Model-based state machine verifying responsive breakpoints, back stack cap,
/// phone drawer, inspector visibility, and search palette invariants across
/// arbitrary sequences of resizes and navigation actions.
struct ShellStateMachine {
    state: RuneShellState,
    expected_route: ShellRoute,
    expected_back_stack: Vec<ShellRoute>,
    expected_layout: ShellLayout,
}

impl ShellStateMachine {
    fn new() -> Self {
        let state = RuneShellState::sample();
        Self {
            expected_route: state.route.clone(),
            expected_back_stack: state.back_stack.clone(),
            expected_layout: state.layout,
            state,
        }
    }
}

#[hegel::state_machine]
impl ShellStateMachine {
    #[rule]
    fn navigate(&mut self, tc: TestCase) {
        let slug = tc.draw(gs::sampled_from(ALL_ROUTES));
        let target = ShellRoute::parse(slug).expect("valid route");
        if self.expected_route != target {
            self.expected_back_stack.push(self.expected_route.clone());
            if self.expected_back_stack.len() > MAX_BACK_STACK {
                let excess = self.expected_back_stack.len() - MAX_BACK_STACK;
                self.expected_back_stack.drain(0..excess);
            }
            self.expected_route = target.clone();
        }
        self.state.apply(ShellAction::Navigate(target));
        assert!(!self.state.overlay.is_phone_drawer());
        assert!(!self.state.overlay.is_search());
    }

    #[rule]
    fn go_back(&mut self, _tc: TestCase) {
        if let Some(prev) = self.expected_back_stack.pop() {
            self.expected_route = prev;
        }
        self.state.apply(ShellAction::GoBack);
    }

    #[rule]
    fn resize(&mut self, tc: TestCase) {
        let width_px: u32 =
            tc.draw(gs::integers::<u32>().min_value(320).max_value(1920));
        let width = width_px as f32;
        self.expected_layout = if width < PHONE_MAX_PX {
            ShellLayout::Phone
        } else if width < NARROW_MAX_PX {
            ShellLayout::Narrow
        } else {
            ShellLayout::Desktop
        };
        self.state.apply(ShellAction::Resize(width));
    }

    #[rule]
    fn toggle_phone_drawer(&mut self, _tc: TestCase) {
        self.state.apply(ShellAction::TogglePhoneDrawer);
    }

    #[rule]
    fn toggle_inspector(&mut self, _tc: TestCase) {
        self.state.apply(ShellAction::ToggleInspector);
    }

    #[rule]
    fn toggle_search(&mut self, _tc: TestCase) {
        self.state.apply(ShellAction::ToggleSearch);
    }

    #[invariant(always_run)]
    fn invariants_hold(&self, _tc: TestCase) {
        assert_eq!(self.state.route, self.expected_route);
        assert_eq!(self.state.back_stack, self.expected_back_stack);
        assert_eq!(self.state.layout, self.expected_layout);
        assert!(self.state.back_stack.len() <= MAX_BACK_STACK);

        // Phone drawer can never remain open outside Phone layout.
        if !self.state.layout.is_phone() {
            assert!(!self.state.overlay.is_phone_drawer());
            assert!(!self.state.phone_drawer_visible());
        }

        // Inspector is only visible in Desktop layout.
        if !self.state.layout.allows_inspector() {
            assert!(!self.state.inspector_visible());
        }
    }
}

#[hegel::test(test_cases = 64)]
fn shell_state_machine_invariants(tc: TestCase) {
    hegel::stateful::machine(ShellStateMachine::new())
        .steps(80)
        .run(tc);
}

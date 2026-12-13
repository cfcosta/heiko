//! Integration and property-based state-machine tests for `heiko-ui-rune`.

mod active_work;
mod client_registry_comparison;
mod draft_sync;
mod issue_triage;
mod launch;
mod live_text_selection;
mod outbox;
mod pull_request;
mod search;
mod shell_observation;
mod slash_submission;

use hegel::{TestCase, generators as gs};
use heiko_ui_data::theme::{NARROW_MAX_PX, PHONE_MAX_PX};
use heiko_ui_rune::{
    MAX_BACK_STACK,
    RuneScreenRunner,
    RuneShellState,
    ShellAction,
    ShellLayout,
    ShellRoute,
};
use rune::{Key, KeyEvent, Mods};

const ALL_ROUTES: &[&str] = &[
    "inbox",
    "issues",
    "runs",
    "more",
    "new_run",
    "run:run-1",
    "history",
    "models",
    "plugins",
    "repositories",
    "workspace",
    "setup",
    "pairing",
];

fn move_request(
    events: &[heiko_ui_state::workspace::WorkspaceEvent],
    project: &heiko_ui_plugin::ProjectId,
    target: &heiko_agent::tool::RunId,
    title: &str,
) -> String {
    use heiko_ui_state::workspace::WorkspaceEvent;
    let [
        WorkspaceEvent::MoveWorkspaceToRun {
            project: actual_project,
            target_run,
            title: actual_title,
            request: Some(request),
        },
    ] = events
    else {
        panic!("expected one identified Move, got {events:?}");
    };
    assert_eq!(actual_project, project);
    assert_eq!(target_run, target);
    assert_eq!(actual_title, title);
    assert!(!request.is_empty());
    request.clone()
}

#[test]
fn chat_text_can_be_drag_selected_and_copied() {
    use heiko_ui_state::{
        route::Route,
        update::HostUpdate,
        view::{Item, RunView},
        workspace::headless::HeadlessWorkspace,
    };

    let mut ws =
        HeadlessWorkspace::new(heiko_crdt::dot::ReplicaId::from_bytes([7; 16]));
    let id = heiko_agent::tool::RunId("copy-chat".into());
    let mut run = RunView::new(id.clone(), "Copy chat", "coder", "test");
    run.items = vec![
        Item::User("Copy the user prompt".into()),
        Item::Text(
            "Copy plain prose\n\nCopy **styled** prose\n\n```rust\nlet n = 42;\n```".into(),
        ),
    ];
    ws.apply(&HostUpdate::Run(Box::new(run)), 1);
    ws.navigate(Route::Run(id));
    let mut runner = RuneScreenRunner::new(
        RuneShellState::from_workspace(ws, 1440.0),
        (1440.0, 900.0),
    );
    let clipboard = rune::clipboard::memory();
    runner.use_clipboard(&clipboard);

    for expected in [
        "Copy the user prompt",
        "Copy plain prose",
        "Copy styled prose",
        "let n = 42;",
    ] {
        let node = runner
            .elements()
            .into_iter()
            .find(|el| el.text.as_deref() == Some(expected))
            .unwrap_or_else(|| panic!("missing chat text {expected:?}"));
        let [x, y, _, _] = node.rect;
        let [width, height] = node.text_size.expect("laid out text");
        let [left, top, _, _] = node.inset;
        let start = x + left;
        let midline = y + top + height / 2.0;
        clipboard.set_text("not copied");
        runner.drag_xy((start + 0.5, midline), (start + width - 0.5, midline));
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.selected.as_deref() == Some(expected)),
            "drag did not select {expected:?} in {:?}",
            node.rect,
        );
        runner.send_key(KeyEvent {
            key: Key::Command('c'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        assert_eq!(clipboard.content().unwrap().text(), expected);
    }
}

#[test]
fn fork_button_opens_only_the_requested_fork_and_hides_an_empty_prompt() {
    use heiko_agent::tool::RunId;
    use heiko_ui_state::{
        WorkspaceEvent,
        route::Route,
        update::HostUpdate,
        view::{Item, Origin, RunView},
    };

    let source = RunId("source".into());
    let mut parent = RunView::new(source.clone(), "Source", "coder", "test");
    parent.push_user("Inherited prompt");
    parent.items.push(Item::TurnEnd { turn: 1 });
    let mut state = RuneShellState::new_workspace(1440.0);
    state.apply_host_update(&HostUpdate::Run(Box::new(parent)), 1);
    state.navigate_workspace(Route::Run(source.clone()));
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    let request_fork = |runner: &mut RuneScreenRunner| {
        runner.click("btn-fork").expect("Fork button");
        runner
            .state_mut()
            .take_workspace_events()
            .into_iter()
            .find_map(|event| match event {
                WorkspaceEvent::Fork {
                    run,
                    prompt,
                    request,
                    ..
                } => {
                    assert_eq!(run, source);
                    assert!(prompt.is_empty());
                    request
                }
                _ => None,
            })
            .expect("correlated fork request")
    };
    let arrival = |name: &str, request: String| {
        let mut view = RunView::new(RunId(name.into()), name, "coder", "test")
            .with_origin(Origin::Fork {
                from: source.clone(),
                turn: 1,
            });
        view.fork_request = Some(request);
        // Old clients can still send an empty row in the run view.
        view.push_user("  ");
        HostUpdate::Run(Box::new(view))
    };
    let on = |runner: &RuneScreenRunner, route| {
        assert!(runner.state().with_workspace(|ws| ws.route() == &route));
    };

    let request = request_fork(&mut runner);
    runner
        .state_mut()
        .apply_host_update(&arrival("other-fork", "another request".into()), 2);
    on(&runner, Route::Run(source.clone()));
    runner
        .state_mut()
        .apply_host_update(&arrival("requested-fork", request), 3);
    on(&runner, Route::Run(RunId("requested-fork".into())));
    runner.settle();
    let elements = runner.elements();
    assert!(
        elements
            .iter()
            .any(|el| el.text.as_deref() == Some("Inherited prompt"))
    );
    assert_eq!(
        elements
            .iter()
            .filter(|el| el.text.as_deref() == Some("C"))
            .count(),
        1
    );

    runner.state_mut().apply(ShellAction::GoBack);
    on(&runner, Route::Run(source.clone()));
    runner.settle();
    let request = request_fork(&mut runner);
    runner.state_mut().navigate_workspace(Route::Inbox {
        done: false,
        item: None,
    });
    runner
        .state_mut()
        .navigate_workspace(Route::Run(source.clone()));
    runner
        .state_mut()
        .apply_host_update(&arrival("late-fork", request), 4);
    on(&runner, Route::Run(source.clone()));

    let request = request_fork(&mut runner);
    runner.state_mut().set_composer_text("still editing");
    for clock in [5, 6] {
        runner.state_mut().apply_host_update(
            &arrival("fork-during-edit", request.clone()),
            clock,
        );
        on(&runner, Route::Run(source.clone()));
        assert_eq!(runner.state().composer.text, "still editing");
    }
    assert!(runner.state().with_workspace(|ws| {
        ws.synced
            .runs
            .iter()
            .any(|run| run.id.0.as_ref() == "fork-during-edit")
    }));
}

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

    runner.open(ShellRoute::Run("run-1".into()));
    runner.click("btn-inspector").expect("toggle inspector off");
    assert!(!runner.state().inspector_open);
    assert!(!runner.state().inspector_visible());
}

#[test]
fn submitting_new_run_from_sample_workspace_opens_only_the_matching_reply() {
    for viewport in [(1440.0, 900.0), (900.0, 800.0), (390.0, 844.0)] {
        let mut runner = RuneScreenRunner::sample(viewport);
        assert_eq!(runner.state().with_workspace(|ws| ws.synced.runs.len()), 3);
        runner.open(ShellRoute::NewRun);
        runner.state_mut().take_workspace_events();

        let request =
            launch::submit(&mut runner, "Add keyboard shortcuts for search");
        assert!(runner.state_mut().take_workspace_events().is_empty());
        assert_eq!(runner.state().route, ShellRoute::NewRun);
        assert_eq!(runner.state().runs.len(), 3);

        runner.state_mut().apply_host_update(
            &launch::started("unrelated", "heiko", Some("other-request")),
            1,
        );
        assert_eq!(runner.state().route, ShellRoute::NewRun);

        let success = launch::started("from-host", "heiko", Some(&request));
        runner.state_mut().apply_host_update(&success, 2);
        assert_eq!(runner.state().route, ShellRoute::Run("from-host".into()));
        runner.open(ShellRoute::History);
        runner.state_mut().apply_host_update(&success, 3);
        assert_eq!(runner.state().route, ShellRoute::History);
    }
}

#[hegel::test(test_cases = 24)]
fn sample_workspace_replies_preserve_drafts_and_decide_navigation_at_delivery(
    tc: TestCase,
) {
    use heiko_ui_state::update::HostUpdate;

    let viewport =
        tc.draw(gs::sampled_from(vec![(1440, 900), (900, 800), (390, 844)]));
    let away = tc.draw(gs::booleans());
    let fail_first = tc.draw(gs::booleans());
    let unrelated = tc.draw(gs::vecs(gs::booleans()).max_size(5));
    let mut runner =
        RuneScreenRunner::sample((viewport.0 as f32, viewport.1 as f32));
    runner.open(ShellRoute::NewRun);
    runner.state_mut().take_workspace_events();
    let request = launch::submit(&mut runner, "Keep this draft");
    for (i, reply) in unrelated.into_iter().enumerate() {
        let update = if reply {
            launch::started(
                &format!("unrelated-{i}"),
                "heiko",
                Some("another-launch"),
            )
        } else {
            HostUpdate::LaunchFailed {
                request: "another-launch".into(),
                error: "unrelated refusal".into(),
            }
        };
        runner.state_mut().apply_host_update(&update, i as u64 + 1);
        assert_eq!(runner.state().route, ShellRoute::NewRun);
    }
    if fail_first {
        let update = HostUpdate::LaunchFailed {
            request: request.clone(),
            error: "no model access".into(),
        };
        runner.state_mut().apply_host_update(&update, 10);
        runner.state_mut().apply_host_update(&update, 11);
        runner.invalidate();
        runner.settle();
        assert!(launch::has_key(
            &runner,
            &format!("launch-reason-{request}")
        ));
        runner.click(&format!("launch-edit-{request}")).unwrap();
        assert_eq!(runner.state().composer_text(), "Keep this draft");
        assert!(runner.state().with_workspace(|ws| ws.launches.is_empty()));
        assert!(runner.state_mut().take_workspace_events().iter().all(
            |event| !matches!(
                event,
                heiko_ui_state::workspace::WorkspaceEvent::NewRun { .. }
            )
        ));
        let retry = launch::submit(&mut runner, "Keep this draft");
        assert_ne!(request, retry);
        runner.state_mut().apply_host_update(
            &launch::started("superseded", "heiko", Some(&request)),
            12,
        );
        assert_eq!(runner.state().route, ShellRoute::NewRun);
        finish_sample_launch(&mut runner, &retry, away);
    } else {
        finish_sample_launch(&mut runner, &request, away);
    }
}

fn finish_sample_launch(
    runner: &mut RuneScreenRunner,
    request: &str,
    away: bool,
) {
    if away {
        runner.open(ShellRoute::History);
    }
    let success = launch::started("from-host", "heiko", Some(request));
    runner.state_mut().apply_host_update(&success, 20);
    let expected = if away {
        ShellRoute::History
    } else {
        ShellRoute::Run("from-host".into())
    };
    assert_eq!(runner.state().route, expected);
    runner.open(ShellRoute::History);
    runner.state_mut().apply_host_update(&success, 21);
    assert_eq!(runner.state().route, ShellRoute::History);
    assert!(runner.state().with_workspace(|ws| ws.launches.is_empty()));
    assert_eq!(
        runner
            .state()
            .runs
            .iter()
            .filter(|run| run.id == "from-host")
            .count(),
        1
    );
}

#[test]
fn always_workspace_keeps_empty_and_restored_targets_authoritative() {
    use heiko_agent::tool::RunId;
    use heiko_ui_state::{
        route::Route,
        update::HostUpdate,
        workspace::WorkspaceEvent,
    };

    let snapshot =
        RuneShellState::sample().with_workspace(|ws| ws.synced.clone());
    for width in [1440.0, 900.0, 390.0] {
        let mut state = RuneShellState::new(width);
        assert!(state.projects.is_empty());
        assert!(state.runs.is_empty());
        assert!(state.active_workspace_project_id().is_none());
        assert!(state.active_model_choice().model.is_empty());

        state.navigate_workspace(Route::NewRun);
        state.set_composer_text("before the catalog arrives");
        state.take_workspace_events();
        state.apply(ShellAction::SubmitPrompt);
        assert!(state.take_workspace_events().is_empty());
        assert_eq!(state.composer_text(), "before the catalog arrives");
        assert!(state.runs.is_empty());

        let missing = RunId("missing-run".into());
        state.navigate_workspace(Route::Run(missing));
        state.set_composer_text("keep this draft");
        state.take_workspace_events();
        state.apply(ShellAction::SubmitPrompt);
        assert!(state.take_workspace_events().is_empty());
        assert_eq!(state.composer_text(), "keep this draft");
        assert!(state.active_run().is_none());

        state.apply_host_update(
            &HostUpdate::Snapshot(Box::new(snapshot.clone())),
            1,
        );
        assert_eq!(state.route, ShellRoute::Inbox);
        assert!(state.active_run().is_none());
        let own = RunId("run-2".into());
        state.navigate_workspace(Route::Run(own.clone()));
        state.set_composer_text("send to the restored run");
        state.take_workspace_events();
        state.apply_host_update(
            &HostUpdate::LaunchFailed {
                request: "old-launch".into(),
                error: "stale refusal".into(),
            },
            2,
        );
        assert_eq!(state.composer_text(), "send to the restored run");
        state.apply(ShellAction::SubmitPrompt);
        let events = state.take_workspace_events();
        let sends = events
            .iter()
            .filter(|event| matches!(event, WorkspaceEvent::Say { .. }))
            .collect::<Vec<_>>();
        assert!(
            matches!(
                sends.as_slice(),
                [WorkspaceEvent::Say { run, text, request: Some(_), .. }]
                    if run == &own && text == "send to the restored run"
            ),
            "{events:?}"
        );
        assert!(state.take_workspace_events().is_empty());
    }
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
fn direct_screen_inspection_keeps_route_parameters_and_reads_without_delivery()
{
    use heiko_agent::tool::RunId;
    use heiko_ui_rune::ShellEvent;
    use heiko_ui_state::{route::Route, workspace::WorkspaceEvent};

    let mut runner = RuneScreenRunner::sample((1440.0, 900.0));
    let target = Route::Inbox {
        done: false,
        item: Some("inbox-run-2".to_owned()),
    };
    runner.state_mut().navigate_workspace(target.clone());
    runner.resize(900.0, 800.0);
    assert_eq!(runner.viewport(), (900.0, 800.0));
    assert_eq!(runner.state().layout, ShellLayout::Narrow);
    assert!(!runner.state().inspector_visible());
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        target
    );
    assert!(runner.overflow_boxes().is_empty());
    assert!(
        runner
            .elements()
            .iter()
            .any(|entry| entry.key.as_deref() == Some("composer-input")
                && !entry.exiting)
    );
    assert!(runner.click("missing-control").is_err());

    runner.state_mut().take_workspace_events();
    runner.state_mut().take_events();
    runner.click("composer-input").unwrap();
    runner.send_key(KeyEvent {
        key: Key::Text("Répondre au deuxième run".into()),
        mods: Mods::default(),
    });
    assert_eq!(runner.state().composer_text(), "Répondre au deuxième run");
    runner.click("composer-submit").unwrap();

    let queued = runner.state().peek_workspace_events();
    let actions = runner.state_mut().take_events();
    assert_eq!(
        actions,
        [ShellEvent::PromptSubmitted {
            route: ShellRoute::Inbox,
            prompt: "Répondre au deuxième run".into()
        }]
    );
    assert!(runner.state_mut().take_events().is_empty());
    assert_eq!(runner.state().peek_workspace_events(), queued);
    let sent = queued
        .iter()
        .filter(|event| matches!(event, WorkspaceEvent::Say { .. }))
        .collect::<Vec<_>>();
    assert!(
        matches!(
            sent.as_slice(),
            [WorkspaceEvent::Say { run, request: Some(_), text, .. }]
                if run == &RunId("run-2".into()) && text == "Répondre au deuxième run"
        ),
        "{queued:?}"
    );
    assert_eq!(runner.state_mut().take_workspace_events(), queued);

    assert!(ShellRoute::parse("missing-route").is_none());
    runner.open(ShellRoute::Run("missing-run".into()));
    assert!(
        runner
            .probed_boxes()
            .iter()
            .any(|item| item.text == "Run not found")
    );
    assert!(runner.click("composer-submit").is_err());
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[derive(Debug, Clone, Copy, hegel::PrettyPrintable)]
enum InspectionStep {
    SwitchRun,
    Resize,
    Type,
    Submit,
    Inspect,
}

#[hegel::test(test_cases = 32)]
fn direct_screen_inspection_observes_generated_actions_without_consuming_operations(
    tc: TestCase,
) {
    use InspectionStep::*;
    use heiko_ui_rune::ShellEvent;
    use heiko_ui_state::workspace::WorkspaceEvent;

    let steps = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            SwitchRun, Resize, Type, Submit, Inspect,
        ]))
        .max_size(24),
    );
    let mut runner = RuneScreenRunner::sample((1440.0, 900.0));
    let mut current = 0;
    let mut viewport = 0;
    let runs = ["run-1", "run-2"];
    let mut drafts = [String::new(), String::new()];
    let mut expected = Vec::new();
    let mut observed = Vec::new();
    runner.open(ShellRoute::Run(runs[current].into()));
    runner.state_mut().take_events();
    runner.state_mut().take_workspace_events();

    for (index, step) in steps.into_iter().enumerate() {
        match step {
            SwitchRun => {
                current = 1 - current;
                runner.open(ShellRoute::Run(runs[current].into()));
            }
            Resize => {
                viewport = (viewport + 1) % 3;
                let (width, height) =
                    [(1440.0, 900.0), (900.0, 800.0), (390.0, 844.0)][viewport];
                runner.resize(width, height);
                assert_eq!(runner.viewport(), (width, height));
            }
            Type => {
                let prompt = format!("résumé for {}", index + 1);
                runner.set_composer(&prompt);
                drafts[current] = prompt;
            }
            Submit if !drafts[current].is_empty() => {
                let prompt = std::mem::take(&mut drafts[current]);
                runner.click("composer-submit").unwrap();
                expected.push((runs[current].to_owned(), prompt));
            }
            Submit | Inspect => {
                let pending = runner.state().peek_workspace_events();
                assert!(
                    runner.elements().iter().any(|element| element
                        .key
                        .as_deref()
                        == Some("composer-input")
                        && !element.exiting)
                );
                assert!(runner.overflow_boxes().is_empty());
                observed.extend(runner.state_mut().take_events());
                assert!(runner.state_mut().take_events().is_empty());
                assert_eq!(runner.state().peek_workspace_events(), pending);
            }
        }
        assert_eq!(runner.state().route, ShellRoute::Run(runs[current].into()));
        assert_eq!(runner.state().composer_text(), drafts[current]);
    }
    observed.extend(runner.state_mut().take_events());
    let inspected: Vec<_> = observed
        .into_iter()
        .filter_map(|event| match event {
            ShellEvent::PromptSubmitted {
                route: ShellRoute::Run(run),
                prompt,
            } => Some((run, prompt)),
            _ => None,
        })
        .collect();
    assert_eq!(inspected, expected);

    let sent: Vec<_> = runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::Say {
                run,
                text,
                request: Some(_),
                ..
            } => Some((run.0.to_string(), text)),
            _ => None,
        })
        .collect();
    assert_eq!(sent, expected);
    assert!(runner.state_mut().take_workspace_events().is_empty());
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

        // Inspector visibility matches embedded panel on Desktop and drawer overlay on Narrow/Phone.
        if self.state.layout.allows_inspector() {
            assert_eq!(
                self.state.inspector_visible(),
                self.state.inspector_open
            );
            assert!(!self.state.overlay.is_inspector());
        } else {
            assert_eq!(
                self.state.inspector_visible(),
                self.state.overlay.is_inspector()
            );
        }
    }
}

#[hegel::test(test_cases = 64)]
fn shell_state_machine_invariants(tc: TestCase) {
    hegel::stateful::machine(ShellStateMachine::new())
        .steps(80)
        .run(tc);
}

#[test]
fn plugins_screen_shows_individual_luau_plugins_and_toggles_them() {
    use heiko_ui_plugin::{PluginInfo, PluginValue};
    use heiko_ui_state::{
        catalog::Catalog,
        route::Route,
        update::HostUpdate,
        workspace::WorkspaceEvent,
    };
    use serde_json::json;

    let mut catalog = Catalog::default();
    catalog.plugins.push(PluginInfo {
        name: "heiko-tools".to_owned(),
        description: "Core shell and file tools".to_owned(),
        ..Default::default()
    });
    catalog.plugins.push(PluginInfo {
        name: "heiko-luau-plugins".to_owned(),
        description: "Plugins written in Luau: 2 active".to_owned(),
        ..Default::default()
    });
    catalog.plugin_data.insert(
        "heiko-luau-plugins".to_owned(),
        PluginValue::from_json(json!({
            "plugins": [
                {
                    "name": "heiko-memory",
                    "description": "Keeps notes across runs",
                    "standing": { "state": "active" },
                    "declaration": { "accent": "purple" },
                    "built_in": true
                },
                {
                    "name": "heiko-goal",
                    "description": "Runs until checks pass",
                    "standing": { "state": "disabled" },
                    "built_in": true
                },
                {
                    "name": "custom-checker",
                    "description": "Checks API contracts",
                    "standing": { "state": "waiting", "grown": ["the `bash` tool"] },
                    "built_in": false
                }
            ]
        })),
    );

    for (label, viewport) in
        [("desktop", (1440.0, 900.0)), ("phone", (390.0, 844.0))]
    {
        let mut state = RuneShellState::new_workspace(viewport.0);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(catalog.clone())),
            0,
        );
        state.navigate_workspace(Route::Plugins);
        state.take_workspace_events();

        let mut runner = RuneScreenRunner::new(state, viewport);
        let boxes = runner.probed_boxes();

        // Individual Luau plugins appear and the wrapper summary row is hidden.
        assert!(
            boxes.iter().any(|b| b.id == "plugin-heiko-tools"),
            "{label}: Rust plugin should appear"
        );
        assert!(
            boxes.iter().any(|b| b.id == "plugin-heiko-memory"),
            "{label}: Luau plugin heiko-memory should appear"
        );
        assert!(
            boxes.iter().any(|b| b.id == "plugin-heiko-goal"),
            "{label}: disabled Luau plugin heiko-goal should appear"
        );
        assert!(
            boxes.iter().any(|b| b.id == "plugin-custom-checker"),
            "{label}: waiting Luau plugin custom-checker should appear"
        );
        assert!(
            !boxes.iter().any(|b| b.id == "plugin-heiko-luau-plugins"),
            "{label}: wrapper heiko-luau-plugins row should be hidden when individual Luau plugins are listed"
        );
        assert!(
            boxes.iter().any(|b| b.text.contains("waiting for you")),
            "{label}: waiting status note should be shown"
        );

        let overflows = runner.overflow_boxes();
        assert!(
            overflows.is_empty(),
            "{label}: Plugins screen had horizontal overflow: {overflows:#?}"
        );

        // Toggling an active Luau plugin disables it and dispatches SetEnabled(false).
        runner
            .click("plugin-toggle-heiko-memory")
            .expect("toggle heiko-memory off");
        let events = runner.state_mut().take_workspace_events();
        assert!(
            events.iter().any(|ev| matches!(
                ev,
                WorkspaceEvent::PluginAct { plugin, action, .. }
                    if plugin == "heiko-luau-plugins"
                        && action["act"] == "set_enabled"
                        && action["plugin"] == "heiko-memory"
                        && action["enabled"] == false
            )),
            "{label}: expected PluginAct set_enabled=false for heiko-memory, got {events:?}"
        );
        assert!(
            !runner
                .state()
                .plugins
                .iter()
                .find(|p| p.name == "heiko-memory")
                .expect("heiko-memory entry")
                .enabled,
            "{label}: heiko-memory should optimistically flip to off"
        );

        // Toggling a disabled Luau plugin enables it and dispatches SetEnabled(true).
        runner
            .click("plugin-toggle-heiko-goal")
            .expect("toggle heiko-goal on");
        let events = runner.state_mut().take_workspace_events();
        assert!(
            events.iter().any(|ev| matches!(
                ev,
                WorkspaceEvent::PluginAct { plugin, action, .. }
                    if plugin == "heiko-luau-plugins"
                        && action["act"] == "set_enabled"
                        && action["plugin"] == "heiko-goal"
                        && action["enabled"] == true
            )),
            "{label}: expected PluginAct set_enabled=true for heiko-goal, got {events:?}"
        );

        // Clicking a Luau plugin row opens its detail page under heiko-luau-plugins.
        runner
            .click("plugin-heiko-memory")
            .expect("open heiko-memory detail page");
        let route_debug = runner.state().route_debug();
        assert!(
            route_debug.contains("heiko-luau-plugins")
                && route_debug.contains("heiko-memory"),
            "{label}: expected route to open heiko-memory page, got {route_debug}"
        );
    }
}

fn sample_clipboard_png() -> rune::clipboard::ClipboardImage {
    rune::clipboard::ClipboardImage::from_rgba(
        2,
        2,
        &[
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ],
    )
    .expect("valid 2x2 PNG")
}

#[test]
fn new_run_composer_image_paste_preview_remove_and_submit() {
    use heiko_ui_state::workspace::WorkspaceEvent;

    let mut runner = RuneScreenRunner::sample((1440.0, 900.0));
    let clipboard = rune::clipboard::memory();
    runner.use_clipboard(&clipboard);
    runner.open(ShellRoute::NewRun);
    runner.state_mut().take_workspace_events();

    // Focus the composer input and paste a PNG image via Cmd/Ctrl+V.
    runner
        .click("composer-input")
        .expect("focus composer-input");
    let png = sample_clipboard_png();
    clipboard
        .set_content(rune::ClipboardContent::new("").with_image(png.clone()));
    runner.send_key(KeyEvent {
        key: Key::Command('v'),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    assert_eq!(runner.state().composer_images.len(), 1);
    assert_eq!(runner.state().composer_images[0].label, "Image 1");
    assert_eq!(runner.state().composer_images[0].mime_type, "image/png");
    assert_eq!(runner.state().composer_images[0].dimensions, Some((2, 2)));
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("composer-attachment-0")),
        "expected attachment chip to render above composer"
    );
    assert!(
        runner.overflow_boxes().is_empty(),
        "attachment chip must not overflow desktop viewport"
    );

    // Paste a second image and remove the first via its × button.
    runner.paste_content(rune::ClipboardContent::new("").with_image(png));
    assert_eq!(runner.state().composer_images.len(), 2);
    runner
        .click("composer-attachment-remove-0")
        .expect("click remove on first attachment");
    assert_eq!(runner.state().composer_images.len(), 1);
    assert_eq!(runner.state().composer_images[0].label, "Image 2");

    // Submit and verify WorkspaceEvent::NewRun carries the image and clears draft.
    runner.set_composer("Inspect this screenshot");
    runner.click("composer-submit").expect("click Start run");

    assert!(
        runner.state().composer_images.is_empty(),
        "attached images must clear after submit"
    );
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|cmd| matches!(
            cmd,
            WorkspaceEvent::NewRun { prompt, images, .. }
                if prompt == "Inspect this screenshot"
                    && images.len() == 1
                    && images[0].mime_type == "image/png"
                    && !images[0].data.is_empty()
        )),
        "expected WorkspaceEvent::NewRun with attached image, got {events:?}"
    );
}

#[test]
fn workspace_new_run_and_run_chat_submit_pasted_images() {
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::RunView,
        workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
    };

    let mut ws =
        HeadlessWorkspace::new(heiko_crdt::dot::ReplicaId::from_bytes([7; 16]));
    let catalog = Catalog {
        projects: vec![Project::new("heiko", "Heiko", [])],
        ..Catalog::default()
    };
    ws.apply(&HostUpdate::Catalog(Box::new(catalog)), 0);
    let run_id = heiko_agent::tool::RunId("run-img-1".into());
    let mut run = RunView::new(
        run_id.clone(),
        "Image chat test",
        "coder",
        "claude-sonnet-4",
    );
    run.project = heiko_ui_plugin::ProjectId::from("heiko");
    ws.apply(&HostUpdate::Run(Box::new(run)), 1);
    ws.navigate(Route::NewRun);

    let state = RuneShellState::from_workspace(ws, 1440.0);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    let clipboard = rune::clipboard::memory();
    runner.use_clipboard(&clipboard);
    runner.state_mut().take_workspace_events();

    // 1. Unfocused image paste on NewRun (via root on_paste_content) + image-only submit.
    let png = sample_clipboard_png();
    runner
        .paste_content(rune::ClipboardContent::new("").with_image(png.clone()));
    assert_eq!(runner.state().composer_images.len(), 1);
    runner
        .click("composer-submit")
        .expect("submit image-only NewRun");
    assert!(runner.state().composer_images.is_empty());

    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::NewRun { prompt, images, .. }
                if prompt.is_empty()
                    && images.len() == 1
                    && images[0].mime_type == "image/png"
                    && !images[0].data.is_empty()
        )),
        "expected WorkspaceEvent::NewRun with image, got {events:?}"
    );

    // 2. Navigate to Run chat, focus composer, paste image via Cmd/Ctrl+V, submit.
    runner
        .state_mut()
        .navigate_workspace(Route::Run(run_id.clone()));
    runner.settle();
    runner.state_mut().take_workspace_events();

    runner
        .click("composer-input")
        .expect("focus Run chat composer-input");
    clipboard.set_content(rune::ClipboardContent::new("").with_image(png));
    runner.send_key(KeyEvent {
        key: Key::Command('v'),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    assert_eq!(runner.state().composer_images.len(), 1);
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("composer-attachment-0")),
        "expected attachment chip in Run chat composer"
    );
    runner.set_composer("Check this error");
    runner
        .click("composer-submit")
        .expect("submit Run chat message");
    assert!(runner.state().composer_images.is_empty());

    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Say { run, text, images, .. }
                if *run == run_id
                    && text == "Check this error"
                    && images.len() == 1
                    && images[0].mime_type == "image/png"
                    && !images[0].data.is_empty()
        )),
        "expected WorkspaceEvent::Say with image, got {events:?}"
    );
}

#[test]
fn composer_plain_text_paste_image_file_paste_and_clear_command() {
    let mut runner = RuneScreenRunner::sample((390.0, 844.0));
    let clipboard = rune::clipboard::memory();
    runner.use_clipboard(&clipboard);
    runner.open(ShellRoute::NewRun);

    // Plain text paste still inserts into the text input without attaching images.
    runner
        .click("composer-input")
        .expect("focus composer-input");
    clipboard.set_text("hello from clipboard");
    runner.send_key(KeyEvent {
        key: Key::Command('v'),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    assert_eq!(runner.state().composer_text(), "hello from clipboard");
    assert!(runner.state().composer_images.is_empty());

    // Pasting a copied image file path attaches it with its filename and MIME type.
    let tmp_dir = std::env::temp_dir();
    let img_path =
        tmp_dir.join(format!("heiko-paste-test-{}.png", std::process::id()));
    let png = sample_clipboard_png();
    std::fs::write(&img_path, png.png()).expect("write temp png");

    runner.paste_content(
        rune::ClipboardContent::new("").with_files([img_path.clone()]),
    );
    let _ = std::fs::remove_file(&img_path);

    assert_eq!(runner.state().composer_images.len(), 1);
    assert!(runner.state().composer_images[0].label.ends_with(".png"));
    assert_eq!(runner.state().composer_images[0].mime_type, "image/png");
    assert_eq!(runner.state().composer_images[0].dimensions, Some((2, 2)));
    assert!(
        runner.overflow_boxes().is_empty(),
        "attachment chip must not overflow phone viewport"
    );

    // `/clear` clears both composer text and attached images.
    runner.set_composer("/clear");
    runner.click("composer-submit").expect("submit /clear");
    assert!(runner.state().composer_text().is_empty());
    assert!(runner.state().composer_images.is_empty());
}

#[test]
fn phone_tab_bar_issues_tab_navigates_to_issues_board_and_never_new_run() {
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
    };

    // The sample phone displays the seeded project.
    let mut sample_runner = RuneScreenRunner::sample((390.0, 844.0));
    sample_runner
        .click("tab-issues")
        .expect("click Issues tab in sample mode");
    assert_eq!(sample_runner.state().route, ShellRoute::Issues);
    assert_ne!(sample_runner.state().route, ShellRoute::NewRun);
    assert!(sample_runner.overflow_boxes().is_empty());

    // A minimally seeded catalog uses the same project routes.
    let mut catalog = Catalog::default();
    catalog
        .projects
        .push(Project::new("heiko", "heiko", Vec::new()));
    let mut state = RuneShellState::new_workspace(390.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);

    let mut runner = RuneScreenRunner::new(state, (390.0, 844.0));
    runner
        .click("tab-issues")
        .expect("click Issues tab in workspace-backed mode");
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::board()
    );
    assert_eq!(runner.state().route, ShellRoute::Issues);
    assert!(runner.overflow_boxes().is_empty());

    runner.click("tab-runs").expect("click Runs tab");
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Runs
    );
    assert_eq!(runner.state().route, ShellRoute::Runs);
    assert!(runner.overflow_boxes().is_empty());

    runner.click("tab-more").expect("click More tab");
    assert!(
        runner.state().overlay.is_phone_drawer(),
        "More tab toggles phone drawer in workspace-backed mode"
    );
    assert!(runner.overflow_boxes().is_empty());
    runner.click("tab-more").expect("close More drawer");
    assert!(!runner.state().overlay.is_phone_drawer());

    runner.click("tab-inbox").expect("click Inbox tab");
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::inbox()
    );
    assert_eq!(runner.state().route, ShellRoute::Inbox);
    assert!(runner.overflow_boxes().is_empty());
}

#[test]
fn compare_screen_renders_inline_diffs_and_pr_queues_typed_desktop_action() {
    use heiko_agent::tool::RunId as AgentRunId;
    use heiko_ui_data::diff::{DiffKind, DiffLine};
    use heiko_ui_rune::DesktopAction;
    use heiko_ui_state::{
        pull_request::{Checks, PrState, PullRequest, Review},
        route::Route,
        update::HostUpdate,
        view::{
            BranchCode,
            CodeState,
            FileChange,
            FileKind,
            FileStat,
            RunView,
        },
    };

    let main_id = AgentRunId("retry-after".into());
    let fork_id = AgentRunId("backoff".into());

    let code = BranchCode {
        main: vec![FileStat {
            path: "crates/heiko-ai/src/retry.rs".into(),
            kind: FileKind::Modified,
            added: 4,
            removed: 1,
        }],
        fork: vec![FileStat {
            path: "crates/heiko-ai/src/retry.rs".into(),
            kind: FileKind::Modified,
            added: 2,
            removed: 1,
        }],
        between: vec![FileChange {
            stat: FileStat {
                path: "crates/heiko-ai/src/retry.rs".into(),
                kind: FileKind::Modified,
                added: 2,
                removed: 1,
            },
            lines: vec![
                DiffLine {
                    kind: DiffKind::Removed,
                    text: "    self.base * attempt".into(),
                },
                DiffLine {
                    kind: DiffKind::Added,
                    text: "    self.base * 2u32.pow(attempt.min(6))".into(),
                },
            ],
            numbers: vec![28, 28],
        }],
    };

    for viewport in [(1440.0_f32, 900.0_f32), (390.0_f32, 844.0_f32)] {
        let mut state = RuneShellState::new_workspace(viewport.0);
        state.apply_host_update(
            &HostUpdate::Run(Box::new(RunView::new(
                main_id.clone(),
                "retry-after",
                "coder",
                "gpt-6.2-sol",
            ))),
            1,
        );
        state.apply_host_update(
            &HostUpdate::Run(Box::new(RunView::new(
                fork_id.clone(),
                "backoff",
                "coder",
                "gpt-6.2-sol",
            ))),
            2,
        );
        state.apply_host_update(
            &HostUpdate::BranchCode {
                main: main_id.clone(),
                fork: fork_id.clone(),
                code: CodeState::Ready(code.clone()),
            },
            3,
        );
        state.navigate_workspace(Route::Compare {
            main: main_id.clone(),
            fork: fork_id.clone(),
        });
        assert_eq!(
            state.route,
            ShellRoute::Compare {
                main: "retry-after".into(),
                fork: "backoff".into(),
            }
        );

        let mut runner = RuneScreenRunner::new(state, viewport);
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("compare-between-diffs")),
            "expected inline diff container on Compare screen"
        );
        assert!(
            runner.overflow_boxes().is_empty(),
            "compare screen with inline diffs overflowed at {viewport:?}"
        );

        // Unavailable diff state renders via red left-rule strip without overflow.
        runner.state_mut().apply_host_update(
            &HostUpdate::BranchCode {
                main: main_id.clone(),
                fork: fork_id.clone(),
                code: CodeState::Unavailable("no local checkout".into()),
            },
            4,
        );
        runner.invalidate();
        runner.settle();
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("compare-unavailable"))
        );
        assert!(runner.overflow_boxes().is_empty());

        // Opened PullRequest button queues DesktopAction::OpenUrl.
        let url = "https://github.com/cfcosta/heiko/pull/142".to_owned();
        let pr = PullRequest {
            repo: "cfcosta/heiko".into(),
            repo_name: "heiko".into(),
            head: "heiko/retry-after".into(),
            base: "main".into(),
            title: "Honor retry-after".into(),
            state: PrState::Opened {
                number: 142,
                url: url.clone(),
                checks: Checks::Passed,
                review: Review::Approved,
                mergeable: true,
            },
            ..PullRequest::default()
        };
        runner.state_mut().apply_host_update(
            &HostUpdate::PullRequest {
                run: main_id.clone(),
                pr: Box::new(pr),
            },
            5,
        );
        runner
            .state_mut()
            .navigate_workspace(Route::PullRequest(main_id.clone()));
        assert_eq!(
            runner.state().route,
            ShellRoute::PullRequest("retry-after".into())
        );
        runner.invalidate();
        runner.settle();
        assert!(runner.overflow_boxes().is_empty());
        runner.click("pr-github-btn").expect("click Open on GitHub");
        assert_eq!(
            runner.state_mut().take_desktop_actions(),
            vec![DesktopAction::OpenUrl(url)]
        );
    }
}

#[test]
fn workspace_screen_renders_all_states_with_zero_overflow_zero_jargon_and_dispatches_intents()
 {
    use heiko_agent::tool::RunId as AgentRunId;
    use heiko_ui_data::diff::{ChangeKind, parse_files};
    use heiko_ui_plugin::ProjectId;
    use heiko_ui_state::{
        catalog::{Catalog, Project, Repo},
        project_workspace::{
            ProjectWorkspaceCombinedFile,
            ProjectWorkspaceConflict,
            ProjectWorkspaceDirtyFile,
            ProjectWorkspaceRun,
            ProjectWorkspaceSnapshot,
            QueuedWorkspaceRoute,
            WorkspaceDependencyBlock,
            WorkspaceOperation,
            WorkspaceOriginSync,
            WorkspaceRunStatus,
            WorkspaceSidebarIndicator,
        },
        route::Route,
        update::HostUpdate,
        workspace::WorkspaceEvent,
    };

    let project = ProjectId::from("heiko-agent");
    let run_a = AgentRunId("retry-after".into());
    let run_b = AgentRunId("rotation-jitter".into());

    let mut catalog = Catalog::default();
    let mut repo_a = Repo::new("heiko-agent", "");
    repo_a.project = project.clone();
    let mut repo_b = Repo::new("heiko-plugins", "");
    repo_b.project = project.clone();
    catalog.projects.push(Project::new(
        "heiko-agent",
        "heiko-agent",
        vec![repo_a.id.clone(), repo_b.id.clone()],
    ));
    catalog.repos.push(repo_a);
    catalog.repos.push(repo_b);

    let sample_diff = parse_files(
        "--- a/crates/heiko-ai/src/retry.rs\n\
         +++ b/crates/heiko-ai/src/retry.rs\n\
         @@ -10,3 +10,4 @@\n\
         \x20pub fn delay() {\n\
         -    old_backoff();\n\
         +    clamped_retry_after();\n\
         +    record_attempt();\n\
         \x20}\n",
    )
    .into_iter()
    .next()
    .expect("parsed FileDiff");

    let base_runs = |conflicted: bool| {
        vec![
            ProjectWorkspaceRun {
                run: run_a.clone(),
                title: "retry-after".into(),
                status: WorkspaceRunStatus::InProgress,
                running: true,
                excluded: false,
                touched_repos: vec!["heiko-agent".into()],
                conflicted,
            },
            ProjectWorkspaceRun {
                run: run_b.clone(),
                title: "rotation-jitter".into(),
                status: WorkspaceRunStatus::InReview,
                running: false,
                excluded: false,
                touched_repos: vec![
                    "heiko-agent".into(),
                    "heiko-plugins".into(),
                ],
                conflicted,
            },
        ]
    };

    let combined_files = vec![
        ProjectWorkspaceCombinedFile {
            repo: "heiko-agent".into(),
            path: "crates/heiko-ai/src/retry.rs".into(),
            kind: ChangeKind::Modified,
            added: sample_diff.added,
            removed: sample_diff.removed,
            touched_by: vec![run_a.clone()],
        },
        ProjectWorkspaceCombinedFile {
            repo: "heiko-plugins".into(),
            path: "plugins/heiko-checks/init.luau".into(),
            kind: ChangeKind::Added,
            added: 12,
            removed: 0,
            touched_by: vec![run_b.clone()],
        },
    ];

    let clean_snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 1,
        repo_names: vec!["heiko-agent".into(), "heiko-plugins".into()],
        runs: base_runs(false),
        combined_files: combined_files.clone(),
        ..Default::default()
    };

    let dirty_snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 2,
        repo_names: vec!["heiko-agent".into(), "heiko-plugins".into()],
        runs: base_runs(false),
        dirty_files: vec![ProjectWorkspaceDirtyFile {
            repo: "heiko-agent".into(),
            path: "crates/heiko-ai/src/retry.rs".into(),
            kind: ChangeKind::Modified,
            added: sample_diff.added,
            removed: sample_diff.removed,
            diff: Some(sample_diff.clone()),
        }],
        dirty_added: sample_diff.added,
        dirty_removed: sample_diff.removed,
        dependency_block: Some(WorkspaceDependencyBlock {
            blocking_runs: vec![run_b.clone()],
            paths: vec!["crates/heiko-ai/src/retry.rs".into()],
            commit_title: "Clamp retry delay".into(),
        }),
        ..Default::default()
    };

    let queued_snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 3,
        repo_names: vec!["heiko-agent".into(), "heiko-plugins".into()],
        runs: base_runs(false),
        combined_files: combined_files.clone(),
        queued_route: Some(QueuedWorkspaceRoute {
            target_run: run_a.clone(),
            commit_title: "Clamp retry delay".into(),
            file_count: 2,
        }),
        origin_sync: WorkspaceOriginSync {
            up_to_date: false,
            behind_commits: 1,
            un_rebased_runs: Vec::new(),
            main_conflicted_runs: vec![(
                run_b.clone(),
                vec!["crates/heiko-ai/src/retry.rs".into()],
            )],
            fetch_errors: Vec::new(),
        },
        ..Default::default()
    };

    let conflict_snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 4,
        repo_names: vec!["heiko-agent".into(), "heiko-plugins".into()],
        runs: base_runs(true),
        conflicts: vec![ProjectWorkspaceConflict {
            repo: "heiko-agent".into(),
            path: "crates/heiko-ai/src/retry.rs".into(),
            colliding_runs: vec![run_a.clone(), run_b.clone()],
            resolution_state: Default::default(),
            diff: Some(sample_diff.clone()),
        }],
        ..Default::default()
    };

    let assert_no_vcs_jargon = |runner: &RuneScreenRunner, label: &str| {
        for b in runner.probed_boxes() {
            let lower = b.text.to_ascii_lowercase();
            for banned in [
                "megamerge",
                "squash",
                "rebase",
                "commit",
                "queued",
                "up to date",
                "in sync",
            ] {
                assert!(
                    !lower.contains(banned),
                    "{label}: UI leaked VCS jargon or unmotivated default telemetry {banned:?} in {:?}",
                    b.text
                );
            }
            for word in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
                assert_ne!(
                    word, "jj",
                    "{label}: UI leaked VCS jargon 'jj' in {:?}",
                    b.text
                );
            }
        }
    };

    let assert_phone_events_allowed =
        |events: &[WorkspaceEvent], label: &str| {
            for ev in events {
                assert!(
                    ev.from_phone(),
                    "{label}: phone emitted host-rejected event {ev:?}"
                );
            }
        };

    for (vp_label, viewport) in [
        ("desktop", (1440.0, 900.0)),
        ("narrow", (900.0, 800.0)),
        ("phone", (390.0, 844.0)),
    ] {
        let is_phone = vp_label == "phone";
        let mut state = RuneShellState::new_workspace(viewport.0);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(catalog.clone())),
            1,
        );
        state.navigate_workspace(Route::Workspace);
        state.take_workspace_events();

        let mut runner = RuneScreenRunner::new(state, viewport);

        // 1. Clean state: quiet sidebar indicator, CombinedDiff surface, on-demand file diff load.
        runner.state_mut().apply_host_update(
            &HostUpdate::ProjectWorkspace(Box::new(clean_snap.clone())),
            2,
        );
        runner.invalidate();
        runner.settle();
        assert_eq!(
            runner.state().active_workspace_sidebar_indicator(),
            None,
            "{vp_label}: clean workspace must have no sidebar indicator"
        );
        assert!(
            runner.overflow_boxes().is_empty(),
            "{vp_label} clean overflow: {:?}",
            runner.overflow_boxes()
        );
        assert_no_vcs_jargon(&runner, &format!("{vp_label}/clean"));

        if is_phone {
            let boxes = runner.probed_boxes();
            for forbidden in [
                "ws-primary-terminal",
                "ws-header-terminal",
                "ws-btn-open-editor",
                "ws-terminal-picker",
            ] {
                assert!(
                    !boxes.iter().any(|b| b.id == forbidden),
                    "phone clean screen must omit desktop-only control {forbidden}"
                );
            }
        }

        runner
            .click("ws-combined-file-0")
            .expect("expand first combined file");
        let events = runner.state_mut().take_workspace_events();
        if is_phone {
            assert_phone_events_allowed(&events, "phone/clean/select-file");
        }
        assert!(
            events.iter().any(|ev| matches!(
                ev,
                WorkspaceEvent::LoadProjectWorkspaceFileDiff { repo, path, .. }
                    if repo == "heiko-agent" && path == "crates/heiko-ai/src/retry.rs"
            )),
            "{vp_label}: expected LoadProjectWorkspaceFileDiff, got {events:?}"
        );
        runner.state_mut().apply_host_update(
            &HostUpdate::ProjectWorkspaceFileDiff {
                project: project.clone(),
                repo: "heiko-agent".into(),
                path: "crates/heiko-ai/src/retry.rs".into(),
                diff_key: (String::new(), String::new()),
                diff: Some(sample_diff.clone()),
                error: None,
            },
            3,
        );
        runner.invalidate();
        runner.settle();
        assert!(runner.overflow_boxes().is_empty());

        if !is_phone {
            // Multi-repo desktop/narrow opens the inline repo picker first.
            runner
                .click("ws-primary-terminal")
                .expect("open multi-repo terminal picker");
            let events = runner.state_mut().take_workspace_events();
            assert!(
                events.is_empty(),
                "{vp_label}: opening multi-repo terminal picker must not emit event yet"
            );
            assert!(
                runner
                    .probed_boxes()
                    .iter()
                    .any(|b| b.id == "ws-terminal-picker"),
                "{vp_label}: expected ws-terminal-picker to open"
            );
            assert!(runner.overflow_boxes().is_empty());
            assert_no_vcs_jargon(
                &runner,
                &format!("{vp_label}/terminal-picker"),
            );

            runner
                .click("ws-terminal-repo-heiko-plugins")
                .expect("pick heiko-plugins repo terminal");
            let events = runner.state_mut().take_workspace_events();
            assert_eq!(
                events,
                [WorkspaceEvent::OpenProjectTerminal {
                    project: project.clone(),
                    repo: Some("heiko-plugins".into()),
                }]
            );
            assert!(
                !runner
                    .probed_boxes()
                    .iter()
                    .any(|b| b.id == "ws-terminal-picker"),
                "{vp_label}: terminal picker must close after selection"
            );

            // Re-open picker and choose Workspace root (repo: None).
            runner
                .click("ws-primary-terminal")
                .expect("reopen multi-repo terminal picker");
            let _ = runner.state_mut().take_workspace_events();
            runner
                .click("ws-terminal-root")
                .expect("pick workspace root terminal");
            let events = runner.state_mut().take_workspace_events();
            assert!(events.iter().any(|ev| matches!(
                ev,
                WorkspaceEvent::OpenProjectTerminal { project: p, repo: None }
                    if p == &project
            )));
        }

        // 2. Dirty + dependency-prompt state: Dirty sidebar indicator, routing, discard confirm & fork intents.
        runner.state_mut().apply_host_update(
            &HostUpdate::ProjectWorkspace(Box::new(dirty_snap.clone())),
            4,
        );
        runner.invalidate();
        runner.settle();
        assert_eq!(
            runner.state().active_workspace_sidebar_indicator(),
            Some(WorkspaceSidebarIndicator::Dirty)
        );
        assert!(
            runner.overflow_boxes().is_empty(),
            "{vp_label} dirty overflow: {:?}",
            runner.overflow_boxes()
        );
        assert_no_vcs_jargon(&runner, &format!("{vp_label}/dirty"));
        if is_phone {
            let boxes = runner.probed_boxes();
            for forbidden in ["ws-header-terminal", "ws-btn-open-editor"] {
                assert!(
                    !boxes.iter().any(|b| b.id == forbidden),
                    "phone dirty screen must omit desktop-only control {forbidden}"
                );
            }
        }

        // Discard requires inline confirmation before emitting DiscardWorkspaceEdits.
        runner
            .click("ws-btn-discard")
            .expect("click Discard to open confirmation");
        let events = runner.state_mut().take_workspace_events();
        assert!(
            events.is_empty(),
            "{vp_label}: first Discard click must not immediately discard"
        );
        assert!(
            runner
                .probed_boxes()
                .iter()
                .any(|b| b.id == "ws-discard-confirm"),
            "{vp_label}: expected inline discard confirmation strip"
        );
        assert!(
            runner.overflow_boxes().is_empty(),
            "{vp_label} discard-confirm overflow: {:?}",
            runner.overflow_boxes()
        );
        assert_no_vcs_jargon(&runner, &format!("{vp_label}/discard-confirm"));

        runner
            .click("ws-btn-cancel-discard")
            .expect("cancel discard confirmation");
        assert!(runner.state_mut().take_workspace_events().is_empty());
        assert!(
            !runner
                .probed_boxes()
                .iter()
                .any(|b| b.id == "ws-discard-confirm"),
            "{vp_label}: Cancel must close discard confirmation"
        );

        runner
            .click("ws-btn-discard")
            .expect("reopen discard confirmation");
        let _ = runner.state_mut().take_workspace_events();
        runner
            .click("ws-btn-confirm-discard")
            .expect("confirm discard");
        let events = runner.state_mut().take_workspace_events();
        if is_phone {
            assert_phone_events_allowed(&events, "phone/dirty/confirm-discard");
        }
        assert!(events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::DiscardWorkspaceEdits { project: p, expected: Some(_) } if p == &project
        )));

        runner.state_mut().workspace_commit_title.edit =
            rune::TextEdit::new("Clamp retry delay");
        runner
            .click("ws-btn-move-to-run")
            .expect("click Move to run");
        let events = runner.state_mut().take_workspace_events();
        if is_phone {
            assert_phone_events_allowed(&events, "phone/dirty/move-to-run");
        }
        let request =
            move_request(&events, &project, &run_a, "Clamp retry delay");

        // Resolve the pending Move before exercising Fork from dependency.
        runner.state_mut().apply_host_update(
            &HostUpdate::ProjectWorkspaceRejected {
                project: project.clone(),
                operation: WorkspaceOperation::Move,
                request,
                error: "target busy".into(),
            },
            4,
        );
        runner.invalidate();
        runner.settle();

        runner
            .click("ws-dep-fork")
            .expect("click Fork from rotation-jitter");
        let events = runner.state_mut().take_workspace_events();
        if is_phone {
            assert_phone_events_allowed(&events, "phone/dirty/dep-fork");
        }
        assert!(events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::ForkRunFromWorkspaceDependency {
                parent_run,
                ..
            } if *parent_run == run_b
        )));

        // 3. Queued + main-conflicted run state: cancel queued route & Update & resolve.
        runner.state_mut().apply_host_update(
            &HostUpdate::ProjectWorkspace(Box::new(queued_snap.clone())),
            5,
        );
        runner.invalidate();
        runner.settle();
        assert!(
            runner.overflow_boxes().is_empty(),
            "{vp_label} queued overflow: {:?}",
            runner.overflow_boxes()
        );
        assert_no_vcs_jargon(&runner, &format!("{vp_label}/queued"));

        runner
            .click("ws-cancel-queued")
            .expect("cancel queued route");
        let events = runner.state_mut().take_workspace_events();
        if is_phone {
            assert_phone_events_allowed(&events, "phone/queued/cancel");
        }
        assert!(events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::CancelQueuedWorkspaceRoute { project: p } if p == &project
        )));

        runner
            .click("ws-rebase-run-rotation-jitter")
            .expect("click Update & resolve");
        let events = runner.state_mut().take_workspace_events();
        if is_phone {
            assert_phone_events_allowed(&events, "phone/queued/rebase");
        }
        assert!(events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::RebaseConflictedWorkspaceRun { run, .. } if *run == run_b
        )));

        // 4. Conflict state: Conflict sidebar indicator, Resolve with agent, and Exclude toggle.
        runner.state_mut().apply_host_update(
            &HostUpdate::ProjectWorkspace(Box::new(conflict_snap.clone())),
            6,
        );
        runner.invalidate();
        runner.settle();
        assert_eq!(
            runner.state().active_workspace_sidebar_indicator(),
            Some(WorkspaceSidebarIndicator::Conflict)
        );
        assert!(
            runner.overflow_boxes().is_empty(),
            "{vp_label} conflict overflow: {:?}",
            runner.overflow_boxes()
        );
        assert_no_vcs_jargon(&runner, &format!("{vp_label}/conflict"));
        if is_phone {
            assert!(
                !runner
                    .probed_boxes()
                    .iter()
                    .any(|b| b.id == "ws-conflict-open-0"),
                "phone conflict screen must omit Open in editor"
            );
        } else {
            assert!(
                runner
                    .probed_boxes()
                    .iter()
                    .any(|b| b.id == "ws-conflict-open-0"),
                "{vp_label}: desktop conflict screen should expose Open in editor"
            );
        }

        runner
            .click("ws-primary-resolve")
            .expect("click Resolve with agent");
        let events = runner.state_mut().take_workspace_events();
        if is_phone {
            assert_phone_events_allowed(&events, "phone/conflict/resolve");
        }
        assert!(events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::ResolveWorkspaceConflictsWithAgent { project: p, .. }
                if p == &project
        )));

        runner
            .click("ws-conflict-exclude-rotation-jitter")
            .expect("exclude rotation-jitter from conflict surface");
        let events = runner.state_mut().take_workspace_events();
        if is_phone {
            assert_phone_events_allowed(&events, "phone/conflict/exclude");
        }
        assert!(events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::SetRunWorkspaceExcluded {
                run,
                excluded: true,
                ..
            } if *run == run_b
        )));
    }
}

#[test]
fn workspace_phone_narrow_paths_preserve_basenames_and_repo_identity() {
    use heiko_agent::tool::RunId as AgentRunId;
    use heiko_ui_data::diff::{ChangeKind, parse_files};
    use heiko_ui_plugin::ProjectId;
    use heiko_ui_state::{
        catalog::{Catalog, Project, Repo},
        project_workspace::{
            ProjectWorkspaceCombinedFile,
            ProjectWorkspaceDirtyFile,
            ProjectWorkspaceRun,
            ProjectWorkspaceSnapshot,
            WorkspaceRunStatus,
        },
        route::Route,
        update::HostUpdate,
        workspace::WorkspaceEvent,
    };

    let project = ProjectId::from("heiko-agent");
    let run_a = AgentRunId("retry-after".into());

    let mut catalog = Catalog::default();
    let mut repo_a = Repo::new("heiko-agent", "");
    repo_a.project = project.clone();
    let mut repo_b = Repo::new("heiko-plugins", "");
    repo_b.project = project.clone();
    catalog.projects.push(Project::new(
        "heiko-agent",
        "heiko-agent",
        vec![repo_a.id.clone(), repo_b.id.clone()],
    ));
    catalog.repos.push(repo_a);
    catalog.repos.push(repo_b);

    let make_diff = |path: &str| {
        parse_files(&format!(
            "--- a/{path}\n\
             +++ b/{path}\n\
             @@ -1,2 +1,3 @@\n\
             \x20pub fn check() {{\n\
             -    old();\n\
             +    new_policy();\n\
             \x20}}\n"
        ))
        .into_iter()
        .next()
        .expect("parsed FileDiff")
    };

    let diff_policy = make_diff("crates/heiko-ai/src/retry_policy.rs");
    let diff_budget = make_diff("crates/heiko-ai/src/retry_budget.rs");

    let runs = vec![ProjectWorkspaceRun {
        run: run_a.clone(),
        title: "retry-after".into(),
        status: WorkspaceRunStatus::InProgress,
        running: false,
        excluded: false,
        touched_repos: vec!["heiko-agent".into(), "heiko-plugins".into()],
        conflicted: false,
    }];

    // 1. Phone 390x844 CombinedDiff with two distinct basenames under the same
    //    long directory prefix AND same basename across two repositories.
    let combined_snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 1,
        repo_names: vec!["heiko-agent".into(), "heiko-plugins".into()],
        runs: runs.clone(),
        combined_files: vec![
            ProjectWorkspaceCombinedFile {
                repo: "heiko-agent".into(),
                path: "crates/heiko-ai/src/retry_policy.rs".into(),
                kind: ChangeKind::Modified,
                added: 1,
                removed: 1,
                touched_by: vec![run_a.clone()],
            },
            ProjectWorkspaceCombinedFile {
                repo: "heiko-agent".into(),
                path: "crates/heiko-ai/src/retry_budget.rs".into(),
                kind: ChangeKind::Modified,
                added: 1,
                removed: 1,
                touched_by: vec![run_a.clone()],
            },
            ProjectWorkspaceCombinedFile {
                repo: "heiko-agent".into(),
                path: "src/lib.rs".into(),
                kind: ChangeKind::Modified,
                added: 2,
                removed: 0,
                touched_by: vec![run_a.clone()],
            },
            ProjectWorkspaceCombinedFile {
                repo: "heiko-plugins".into(),
                path: "src/lib.rs".into(),
                kind: ChangeKind::Modified,
                added: 3,
                removed: 1,
                touched_by: vec![run_a.clone()],
            },
        ],
        ..Default::default()
    };

    let mut state = RuneShellState::new_workspace(390.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog.clone())), 1);
    state.navigate_workspace(Route::Workspace);
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (390.0, 844.0));
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(combined_snap)),
        2,
    );
    runner.invalidate();
    runner.settle();

    assert!(
        runner.overflow_boxes().is_empty(),
        "390px combined diff overflow: {:?}",
        runner.overflow_boxes()
    );
    let texts: Vec<String> =
        runner.probed_boxes().into_iter().map(|b| b.text).collect();
    assert!(
        texts.iter().any(|t| t == "retry_policy.rs"),
        "expected distinct basename retry_policy.rs on 390px, got {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "retry_budget.rs"),
        "expected distinct basename retry_budget.rs on 390px, got {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("heiko-agent")),
        "expected heiko-agent repo identity on 390px"
    );
    assert!(
        texts.iter().any(|t| t.contains("heiko-plugins")),
        "expected heiko-plugins repo identity on 390px"
    );

    // Expanding a combined row exposes the complete path with wrap_anywhere.
    runner
        .click("ws-combined-file-0")
        .expect("expand retry_policy.rs on 390px");
    let _ = runner.state_mut().take_workspace_events();
    assert!(
        runner.probed_boxes().iter().any(|b| {
            b.id == "ws-combined-full-path-0"
                && b.text == "heiko-agent/crates/heiko-ai/src/retry_policy.rs"
        }),
        "expanding combined row must reveal full path"
    );
    assert!(
        runner.overflow_boxes().is_empty(),
        "390px expanded combined diff overflow: {:?}",
        runner.overflow_boxes()
    );

    // 2. Phone 390x844 YourChanges dirty diff cards also keep basenames visible.
    let dirty_snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 2,
        repo_names: vec!["heiko-agent".into(), "heiko-plugins".into()],
        runs: runs.clone(),
        dirty_files: vec![
            ProjectWorkspaceDirtyFile {
                repo: "heiko-agent".into(),
                path: "crates/heiko-ai/src/retry_policy.rs".into(),
                kind: ChangeKind::Modified,
                added: 1,
                removed: 1,
                diff: Some(diff_policy),
            },
            ProjectWorkspaceDirtyFile {
                repo: "heiko-agent".into(),
                path: "crates/heiko-ai/src/retry_budget.rs".into(),
                kind: ChangeKind::Modified,
                added: 1,
                removed: 1,
                diff: Some(diff_budget),
            },
        ],
        dirty_added: 2,
        dirty_removed: 2,
        ..Default::default()
    };
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(dirty_snap)),
        3,
    );
    runner.invalidate();
    runner.settle();
    assert!(
        runner.overflow_boxes().is_empty(),
        "390px dirty diff cards overflow: {:?}",
        runner.overflow_boxes()
    );
    let dirty_texts: Vec<String> =
        runner.probed_boxes().into_iter().map(|b| b.text).collect();
    assert!(dirty_texts.iter().any(|t| t == "retry_policy.rs"));
    assert!(dirty_texts.iter().any(|t| t == "retry_budget.rs"));

    // 3. Single-repo desktop Open terminal dispatches directly without picker.
    let single_snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 3,
        repo_names: vec!["heiko-agent".into()],
        runs,
        ..Default::default()
    };
    let mut desk_state = RuneShellState::new_workspace(1440.0);
    desk_state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    desk_state.navigate_workspace(Route::Workspace);
    desk_state.take_workspace_events();
    let mut desk_runner = RuneScreenRunner::new(desk_state, (1440.0, 900.0));
    desk_runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(single_snap)),
        2,
    );
    desk_runner.invalidate();
    desk_runner.settle();
    desk_runner
        .click("ws-primary-terminal")
        .expect("single-repo Open terminal");
    let events = desk_runner.state_mut().take_workspace_events();
    assert!(events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::OpenProjectTerminal { project: p, repo: None }
            if p == &project
    )));
    assert!(
        !desk_runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-terminal-picker")
    );
}

#[test]
fn inbox_queue_count_preview_and_composer_stay_scoped_to_selected_project() {
    use heiko_agent::tool::RunId;
    use heiko_ui_plugin::{
        Declaration,
        Manifest,
        PluginValue,
        ProjectId,
        Registry,
        RepoId,
        UiPlugin,
        points::{self, AtProject, InboxItem as PluginInboxItem},
    };
    use heiko_ui_state::{
        catalog::{Catalog, Project, Repo},
        route::Route,
        update::HostUpdate,
        view::{Item, RunStatus, RunView},
        workspace::WorkspaceEvent,
    };
    use serde_json::json;

    // Test plugin contributing project-scoped Inbox approval items from catalog plugin_data.
    struct ScopedInboxPlugin;
    impl UiPlugin for ScopedInboxPlugin {
        type State = ();
        type Data = std::collections::BTreeMap<String, Vec<PluginInboxItem>>;
        type ProjectData = ();
        type Settings = ();
        fn name(&self) -> &'static str {
            "test-inbox-plugin"
        }
        fn declaration(&self) -> Declaration {
            Declaration::default().fills(&[points::INBOX.name])
        }
        fn manifest(&self) -> Manifest<Self> {
            Manifest::new().contribute_many(
                points::INBOX,
                |at: &AtProject,
                 view: &mut heiko_ui_plugin::ViewCx<'_, Self>| {
                    view.data.get(&at.project.0).cloned().unwrap_or_default()
                },
            )
        }
    }

    client_registry_comparison::install(&["test-inbox-plugin"], || {
        Registry::new().with(ScopedInboxPlugin)
    });

    let mut catalog = Catalog::default();
    catalog.projects.push(Project::new("heiko", "Heiko", []));
    catalog
        .projects
        .push(Project::new("docbert", "Docbert", []));
    catalog.repos.push(Repo {
        id: RepoId("repo-heiko".into()),
        name: "heiko".into(),
        project: ProjectId::from("heiko"),
        trunk: Some("main".into()),
        ..Repo::default()
    });
    catalog.repos.push(Repo {
        id: RepoId("repo-docbert".into()),
        name: "docbert".into(),
        project: ProjectId::from("docbert"),
        trunk: Some("main".into()),
        ..Repo::default()
    });
    catalog.plugin_data.insert(
        "test-inbox-plugin".to_owned(),
        PluginValue::from_json(json!({
            "heiko": [
                {
                    "id": "heiko-approval",
                    "title": "Constitution hold",
                    "line": "Rule R6 holds a final answer",
                    "actions": [{
                        "label": "Let it through",
                        "action": "fine",
                        "args": {"id": "heiko-approval"},
                        "primary": true,
                        "said": "You let it through"
                    }]
                }
            ],
            "docbert": [
                {
                    "id": "docbert-approval",
                    "title": "Docbert hold",
                    "line": "Docbert waiting item",
                    "actions": [{
                        "label": "Approve",
                        "action": "approve",
                        "args": {"id": "docbert-approval"},
                        "primary": true,
                        "said": "Approved"
                    }]
                }
            ]
        })),
    );

    // Heiko run has empty `project` so it resolves via `repo-heiko`.
    let mut heiko_run = RunView::new(
        RunId("rotation-jitter".into()),
        "Rotation jitter",
        "coder",
        "test",
    );
    heiko_run.repos.push(RepoId("repo-heiko".into()));
    heiko_run.status = RunStatus::Running;
    heiko_run.items.push(Item::Text("Waiting on Heiko".into()));

    let mut docbert_run = RunView::new(
        RunId("docbert-index".into()),
        "Docbert index",
        "coder",
        "test",
    );
    docbert_run.project = ProjectId::from("docbert");
    docbert_run.repos.push(RepoId("repo-docbert".into()));
    docbert_run.status = RunStatus::Running;
    docbert_run
        .items
        .push(Item::Text("Waiting on Docbert".into()));

    let mut state = RuneShellState::new_workspace(1440.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    state.apply_host_update(&HostUpdate::Run(Box::new(heiko_run)), 2);
    state.apply_host_update(&HostUpdate::Run(Box::new(docbert_run)), 3);
    state.select_workspace_project(&ProjectId::from("heiko"));
    state.navigate_workspace(Route::inbox());
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    assert_eq!(runner.state().attention_count(), 2);
    assert_eq!(
        runner
            .state()
            .inbox_preview_item()
            .map(|i| i.run_id.as_str()),
        Some("rotation-jitter")
    );
    let heiko_boxes = runner.probed_boxes();
    assert!(
        heiko_boxes
            .iter()
            .any(|b| b.id == "inbox-item-inbox-rotation-jitter")
    );
    assert!(
        heiko_boxes
            .iter()
            .any(|b| b.id == "inbox-plugin-heiko-approval")
    );
    assert!(
        !heiko_boxes
            .iter()
            .any(|b| b.id == "inbox-item-inbox-docbert-index")
    );
    assert!(
        !heiko_boxes
            .iter()
            .any(|b| b.id == "inbox-plugin-docbert-approval")
    );

    // Switch to Docbert: Heiko's waiting run and plugin item must disappear,
    // preview & composer must target Docbert's run.
    runner.click("project-docbert").expect("switch to Docbert");
    runner.state_mut().take_workspace_events();
    assert_eq!(runner.state().attention_count(), 2);
    assert_eq!(
        runner
            .state()
            .inbox_preview_item()
            .map(|i| i.run_id.as_str()),
        Some("docbert-index")
    );
    let docbert_boxes = runner.probed_boxes();
    assert!(
        docbert_boxes
            .iter()
            .any(|b| b.id == "inbox-item-inbox-docbert-index")
    );
    assert!(
        docbert_boxes
            .iter()
            .any(|b| b.id == "inbox-plugin-docbert-approval")
    );
    assert!(
        !docbert_boxes
            .iter()
            .any(|b| b.id == "inbox-item-inbox-rotation-jitter")
    );
    assert!(
        !docbert_boxes
            .iter()
            .any(|b| b.id == "inbox-plugin-heiko-approval")
    );

    // Submitting a reply from Inbox must target Docbert's run, never Heiko's.
    runner.set_composer("Ship the Docbert index");
    runner.click("composer-submit").expect("submit reply");
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Say { run, text, .. }
                if run.0.as_ref() == "docbert-index"
                    && text == "Ship the Docbert index"
        )),
        "expected Say targeting docbert-index, got {events:?}"
    );
}

#[test]
fn inbox_waiting_and_done_tabs_work_on_desktop_and_phone() {
    use heiko_agent::{event::StopReason, tool::RunId};
    use heiko_ui_plugin::{
        Declaration,
        Manifest,
        PluginValue,
        ProjectId,
        Registry,
        UiPlugin,
        points::{self, AtProject, InboxItem as PluginInboxItem},
    };
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::{Item, RunStatus, RunView},
    };
    use serde_json::json;

    struct ApprovalPlugin;
    impl UiPlugin for ApprovalPlugin {
        type State = ();
        type Data = Vec<PluginInboxItem>;
        type ProjectData = ();
        type Settings = ();
        fn name(&self) -> &'static str {
            "approval-plugin"
        }
        fn declaration(&self) -> Declaration {
            Declaration::default().fills(&[points::INBOX.name])
        }
        fn manifest(&self) -> Manifest<Self> {
            Manifest::new().contribute_many(
                points::INBOX,
                |_at: &AtProject,
                 view: &mut heiko_ui_plugin::ViewCx<'_, Self>| {
                    view.data.clone()
                },
            )
        }
    }

    client_registry_comparison::install(&["approval-plugin"], || {
        Registry::new().with(ApprovalPlugin)
    });

    for (label, viewport) in
        [("desktop", (1440.0, 900.0)), ("phone", (390.0, 844.0))]
    {
        let mut catalog = Catalog::default();
        catalog.projects.push(Project::new("heiko", "Heiko", []));
        catalog.plugin_data.insert(
            "approval-plugin".to_owned(),
            PluginValue::from_json(json!([{
                "id": "held-1",
                "title": "Constitution hold",
                "line": "Rule R6 holds a final answer",
                "actions": [{
                    "label": "Let it through",
                    "action": "fine",
                    "args": {"id": "held-1"},
                    "primary": true,
                    "said": "You let it through"
                }]
            }])),
        );

        let mut waiting_run = RunView::new(
            RunId("waiting-1".into()),
            "Waiting run",
            "coder",
            "test",
        );
        waiting_run.project = ProjectId::from("heiko");
        waiting_run.status = RunStatus::Running;
        waiting_run.items.push(Item::Text("Needs answer".into()));

        let mut state = RuneShellState::new_workspace(viewport.0);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(catalog.clone())),
            1,
        );
        state.apply_host_update(
            &HostUpdate::Run(Box::new(waiting_run.clone())),
            2,
        );
        state.navigate_workspace(Route::inbox());
        state.take_workspace_events();

        let mut runner = RuneScreenRunner::new(state, viewport);
        assert_eq!(
            runner.state().attention_count(),
            2,
            "{label}: 1 run + 1 plugin"
        );
        assert_eq!(
            runner.state().done_inbox_count(),
            0,
            "{label}: 0 done initially"
        );

        // Switch to Done BEFORE resolving: pending run & "Let it through" must be absent.
        runner
            .click("inbox-tab-done")
            .unwrap_or_else(|e| panic!("{label}: click Done tab failed: {e}"));
        assert!(
            runner.state().is_inbox_done_tab(),
            "{label}: Done tab must be active"
        );
        let done_empty_boxes = runner.probed_boxes();
        assert!(
            !done_empty_boxes
                .iter()
                .any(|b| b.id == "inbox-item-inbox-waiting-1"),
            "{label}: pending run must not appear in Done"
        );
        assert!(
            !done_empty_boxes
                .iter()
                .any(|b| b.id == "inbox-plugin-act-held-1-0"),
            "{label}: live approval button must not appear in Done"
        );
        assert!(
            done_empty_boxes.iter().any(|b| b.id == "inbox-done-empty"),
            "{label}: Done empty state should be visible"
        );

        // Return to Waiting and resolve the plugin approval ("Let it through").
        runner
            .click("inbox-tab-waiting")
            .expect("switch back to Waiting");
        assert!(!runner.state().is_inbox_done_tab());
        runner
            .click("inbox-plugin-act-held-1-0")
            .expect("click Let it through");

        // Host confirms resolution by removing `held-1` from plugin_data and finishing the run.
        let mut resolved_catalog = catalog.clone();
        resolved_catalog.plugin_data.insert(
            "approval-plugin".to_owned(),
            PluginValue::from_json(json!([])),
        );
        runner.state_mut().apply_host_update(
            &HostUpdate::Catalog(Box::new(resolved_catalog)),
            3,
        );
        let mut finished_run = waiting_run.clone();
        finished_run.status = RunStatus::Finished(StopReason::Stop);
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::Run(Box::new(finished_run)), 4);
        // Mark the finished run's reply seen (as opening/resolving it does).
        runner.state_mut().update_workspace(|ws| {
            ws.navigate(Route::Run(RunId("waiting-1".into())));
            ws.navigate(Route::inbox());
            ((), Vec::new())
        });
        runner.invalidate();
        runner.settle();

        assert_eq!(
            runner.state().attention_count(),
            0,
            "{label}: Waiting now empty"
        );
        assert_eq!(
            runner.state().done_inbox_count(),
            2,
            "{label}: 2 resolved items"
        );

        runner.click("inbox-tab-done").expect("switch to Done");
        let done_boxes = runner.probed_boxes();
        assert!(
            done_boxes.iter().any(|b| b.id == "inbox-done-item-held-1"),
            "{label}: resolved approval must appear in Done"
        );
        assert!(
            !done_boxes
                .iter()
                .any(|b| b.id == "inbox-plugin-act-held-1-0"),
            "{label}: Done must never show live approval buttons"
        );
        assert!(
            done_boxes.iter().any(|b| b.text == "You let it through"),
            "{label}: Done should show resolution summary"
        );
    }
}

#[test]
fn desktop_inbox_row_selects_preview_in_place_and_phone_opens_run() {
    use heiko_agent::tool::RunId;
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::{Item, RunStatus, RunView},
        workspace::WorkspaceEvent,
    };

    let mut catalog = Catalog::default();
    catalog.projects.push(Project::new("heiko", "Heiko", []));

    let mut run_a = RunView::new(
        RunId("rotation-jitter".into()),
        "Rotation jitter",
        "coder",
        "test",
    );
    run_a.project = heiko_ui_plugin::ProjectId::from("heiko");
    run_a.status = RunStatus::Running;
    run_a.items.push(Item::Text("First waiting item".into()));

    let mut run_b = RunView::new(
        RunId("mutants-triage".into()),
        "Mutants triage",
        "coder",
        "test",
    );
    run_b.project = heiko_ui_plugin::ProjectId::from("heiko");
    run_b.status = RunStatus::Running;
    run_b.items.push(Item::Text("Second waiting item".into()));

    // Desktop: clicking the second row selects it in place without leaving Inbox.
    // Note: `Synced::apply_update` prepends newer runs, so apply `run_b` first
    // so `rotation-jitter` is row 1 (default preview) and `mutants-triage` is row 2.
    let mut state = RuneShellState::new_workspace(1440.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog.clone())), 1);
    state.apply_host_update(&HostUpdate::Run(Box::new(run_b.clone())), 2);
    state.apply_host_update(&HostUpdate::Run(Box::new(run_a.clone())), 3);
    state.navigate_workspace(Route::inbox());
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    assert_eq!(
        runner
            .state()
            .inbox_preview_item()
            .map(|i| i.run_id.as_str()),
        Some("rotation-jitter")
    );

    runner
        .click("inbox-item-inbox-mutants-triage")
        .expect("select second inbox row");
    assert_eq!(runner.state().route, ShellRoute::Inbox);
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Inbox {
            done: false,
            item: Some("inbox-mutants-triage".into()),
        }
    );
    assert_eq!(
        runner
            .state()
            .inbox_preview_item()
            .map(|i| i.run_id.as_str()),
        Some("mutants-triage")
    );

    // Sending a reply targets the newly selected second row.
    runner.set_composer("Keep the timeout mutant");
    runner.click("composer-submit").expect("submit reply");
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Say { run, text, .. }
                if run.0.as_ref() == "mutants-triage"
                    && text == "Keep the timeout mutant"
        )),
        "expected Say targeting mutants-triage, got {events:?}"
    );

    // "Open the run" remains a distinct action that navigates to the run.
    runner.click("inbox-open-run").expect("click Open the run");
    assert_eq!(
        runner.state().route,
        ShellRoute::Run("mutants-triage".into())
    );

    // Phone: clicking the row opens the run detail, and Back returns to Inbox.
    let mut phone_state = RuneShellState::new_workspace(390.0);
    phone_state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    phone_state.apply_host_update(&HostUpdate::Run(Box::new(run_a)), 2);
    phone_state.apply_host_update(&HostUpdate::Run(Box::new(run_b)), 3);
    phone_state.navigate_workspace(Route::inbox());
    phone_state.take_workspace_events();

    let mut phone_runner = RuneScreenRunner::new(phone_state, (390.0, 844.0));
    phone_runner
        .click("inbox-item-inbox-mutants-triage")
        .expect("tap phone inbox row");
    assert_eq!(
        phone_runner.state().route,
        ShellRoute::Run("mutants-triage".into())
    );
    phone_runner.click("btn-back").expect("tap Back");
    assert_eq!(phone_runner.state().route, ShellRoute::Inbox);
}

#[test]
fn details_drawer_opens_closes_and_preserves_state_on_narrow_and_phone() {
    use heiko_agent::tool::RunId;
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::{Item, RunStatus, RunView},
    };

    let mut catalog = Catalog::default();
    catalog.projects.push(Project::new("heiko", "Heiko", []));

    let mut run = RunView::new(
        RunId("narrow-details-run".into()),
        "Narrow details run",
        "coder",
        "test",
    );
    run.project = heiko_ui_plugin::ProjectId::from("heiko");
    run.status = RunStatus::Running;
    run.items.push(Item::User("Check the inspector".into()));
    run.items.push(Item::Text("Working on it".into()));

    for (label, viewport) in
        [("narrow", (1000.0, 800.0)), ("phone", (390.0, 844.0))]
    {
        let mut state = RuneShellState::new_workspace(viewport.0);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(catalog.clone())),
            1,
        );
        state.apply_host_update(&HostUpdate::Run(Box::new(run.clone())), 2);
        state
            .navigate_workspace(Route::Run(RunId("narrow-details-run".into())));
        state.take_workspace_events();

        let mut runner = RuneScreenRunner::new(state, viewport);
        runner.set_composer("Keep my unsent draft");
        assert!(
            !runner.state().inspector_visible(),
            "{label}: drawer starts closed"
        );
        assert!(
            runner
                .probed_boxes()
                .iter()
                .any(|b| b.id == "btn-inspector"),
            "{label}: Details button must be present"
        );

        // Open Details drawer.
        runner.click("btn-inspector").expect("open Details");
        assert!(
            runner.state().inspector_visible(),
            "{label}: Details drawer should be open"
        );
        assert!(
            runner.overflow_boxes().is_empty(),
            "{label}: Details drawer overflow: {:?}",
            runner.overflow_boxes()
        );
        let boxes = runner.probed_boxes();
        assert!(
            boxes.iter().any(|b| b.id == "inspector-drawer-dialog"),
            "{label}: drawer dialog must mount"
        );
        assert!(
            boxes.iter().any(|b| b.id == "inspector-events-toggle"),
            "{label}: Events toggle must be accessible inside Details"
        );

        // Toggle Events list inside Details.
        runner
            .click("inspector-events-toggle")
            .expect("toggle Events");
        assert!(
            runner
                .probed_boxes()
                .iter()
                .any(|b| b.id == "inspector-events-list"),
            "{label}: Events list should expand"
        );

        // Escape closes the drawer without losing run or composer draft.
        runner.send_key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        assert!(
            !runner.state().inspector_visible(),
            "{label}: Escape must dismiss Details drawer"
        );
        assert_eq!(
            runner.state().route,
            ShellRoute::Run("narrow-details-run".into()),
            "{label}: active run must be preserved"
        );
        assert_eq!(
            runner.state().composer_text(),
            "Keep my unsent draft",
            "{label}: composer draft must be preserved"
        );

        // Re-open and close via Close button.
        runner.click("btn-inspector").expect("re-open Details");
        assert!(runner.state().inspector_visible());
        runner.click("inspector-close-btn").expect("click Close");
        assert!(!runner.state().inspector_visible());
    }
}

#[test]
fn cancel_reflects_run_state_prevents_duplicates_and_has_44px_phone_target() {
    use heiko_agent::{
        event::{RunEvent, StopReason},
        tool::RunId,
    };
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::{Item, RunStatus, RunView},
        workspace::WorkspaceEvent,
    };

    let mut catalog = Catalog::default();
    catalog.projects.push(Project::new("heiko", "Heiko", []));

    let mut run = RunView::new(
        RunId("cancel-run".into()),
        "Long running task",
        "coder",
        "test",
    );
    run.project = heiko_ui_plugin::ProjectId::from("heiko");
    run.status = RunStatus::Running;
    run.items.push(Item::User("Start work".into()));

    // 1. Phone geometry: Cancel target >= 44px high and does not overlap neighbors.
    let mut phone_state = RuneShellState::new_workspace(390.0);
    phone_state
        .apply_host_update(&HostUpdate::Catalog(Box::new(catalog.clone())), 1);
    phone_state.apply_host_update(&HostUpdate::Run(Box::new(run.clone())), 2);
    phone_state.navigate_workspace(Route::Run(RunId("cancel-run".into())));
    phone_state.take_workspace_events();

    let mut phone_runner = RuneScreenRunner::new(phone_state, (390.0, 844.0));
    assert!(
        phone_runner.overflow_boxes().is_empty(),
        "phone run header overflow: {:?}",
        phone_runner.overflow_boxes()
    );
    let boxes = phone_runner.probed_boxes();
    let cancel_box = boxes
        .iter()
        .find(|b| b.id == "run-stop-btn")
        .expect("Cancel button visible on live phone run");
    assert!(
        cancel_box.rect.height >= 44.0,
        "phone Cancel hit target must be >= 44px high, got {}",
        cancel_box.rect.height
    );
    for neighbor_id in ["btn-inspector", "btn-search", "phone-new-run-btn"] {
        if let Some(other) = boxes.iter().find(|b| b.id == neighbor_id) {
            let horiz_overlap = cancel_box.rect.x
                < other.rect.x + other.rect.width
                && other.rect.x < cancel_box.rect.x + cancel_box.rect.width;
            let vert_overlap = cancel_box.rect.y
                < other.rect.y + other.rect.height
                && other.rect.y < cancel_box.rect.y + cancel_box.rect.height;
            assert!(
                !(horiz_overlap && vert_overlap),
                "Cancel ({cancel_box:?}) overlaps {neighbor_id} ({other:?})"
            );
        }
    }

    // 2. Clicking Cancel enters pending state and prevents duplicate requests.
    phone_runner.click("run-stop-btn").expect("click Cancel");
    assert!(phone_runner.state().is_cancelling_active_run());
    let events = phone_runner.state_mut().take_workspace_events();
    assert_eq!(
        events,
        vec![WorkspaceEvent::Cancel {
            run: RunId("cancel-run".into())
        }]
    );
    phone_runner.state_mut().apply(ShellAction::StopActiveRun);
    assert!(
        phone_runner.state_mut().take_workspace_events().is_empty(),
        "pending Cancel must prevent repeated Cancel requests"
    );

    // 3. An unrelated alert cannot establish cancellation failure.
    phone_runner.state_mut().apply_host_update(
        &HostUpdate::Alert {
            title: "Could not refresh models".into(),
            message: "Host busy".into(),
        },
        3,
    );
    assert!(phone_runner.state().is_cancelling_active_run());
    assert!(phone_runner.state().can_cancel_active_run());

    // 4. Delivering RunEnd(Cancelled) hides Cancel and prevents emitting Cancel.
    phone_runner.state_mut().apply_run_event(
        &RunEvent::RunEnd {
            run: RunId("cancel-run".into()),
            parent: None,
            stop: StopReason::Cancelled,
            cost: Default::default(),
        },
        4,
    );
    phone_runner.invalidate();
    phone_runner.settle();
    assert!(!phone_runner.state().is_cancelling_active_run());
    assert!(!phone_runner.state().can_cancel_active_run());
    assert!(
        !phone_runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "run-stop-btn"),
        "Cancel button must disappear once run is stopped"
    );
    phone_runner.state_mut().apply(ShellAction::StopActiveRun);
    assert!(
        phone_runner.state_mut().take_workspace_events().is_empty(),
        "stopped run must never emit Cancel"
    );
}

#[test]
fn workspace_screen_audit_issues_121_through_126() {
    use heiko_agent::tool::RunId;
    use heiko_ui_data::diff::{ChangeKind, DiffKind, FileDiff, Hunk, HunkLine};
    use heiko_ui_plugin::ProjectId;
    use heiko_ui_state::{
        catalog::{Catalog, Project, Repo},
        project_workspace::{
            ProjectWorkspaceCombinedFile,
            ProjectWorkspaceDirtyFile,
            ProjectWorkspaceOmittedFile,
            ProjectWorkspaceRun,
            ProjectWorkspaceSnapshot,
            QueuedWorkspaceRoute,
            WorkspaceOperation,
            WorkspaceRepoEditIdentity,
            WorkspaceRunStatus,
        },
        route::Route,
        update::HostUpdate,
        view::RunView,
        workspace::WorkspaceEvent,
    };

    let project = ProjectId("proj-audit".into());
    let run_a = RunId("run-alpha".into());
    let run_b = RunId("run-beta".into());
    let mut catalog = Catalog::default();
    let mut repo_a = Repo::new("repo-a", "");
    repo_a.project = project.clone();
    let mut repo_b = Repo::new("repo-b", "");
    repo_b.project = project.clone();
    catalog.projects.push(Project::new(
        "proj-audit",
        "Heiko Audit",
        vec![repo_a.id.clone(), repo_b.id.clone()],
    ));
    catalog.repos.push(repo_a);
    catalog.repos.push(repo_b);

    let runs = vec![
        ProjectWorkspaceRun {
            run: run_a.clone(),
            title: "Alpha run".into(),
            status: WorkspaceRunStatus::InProgress,
            running: false,
            excluded: false,
            touched_repos: vec!["repo-a".into()],
            conflicted: false,
        },
        ProjectWorkspaceRun {
            run: run_b.clone(),
            title: "Beta run".into(),
            status: WorkspaceRunStatus::InReview,
            running: false,
            excluded: false,
            touched_repos: vec!["repo-b".into()],
            conflicted: false,
        },
    ];

    let sample_diff = FileDiff {
        path: "same-name.rs".into(),
        kind: ChangeKind::Modified,
        hunks: vec![Hunk {
            header: "@@ -1,1 +1,1 @@".into(),
            lines: vec![
                HunkLine {
                    kind: DiffKind::Removed,
                    old: Some(1),
                    new: None,
                    text: "old".into(),
                },
                HunkLine {
                    kind: DiffKind::Added,
                    old: None,
                    new: Some(1),
                    text: "new".into(),
                },
            ],
        }],
        added: 1,
        removed: 1,
        binary: false,
        old_mode: None,
        new_mode: None,
        truncated: false,
    };

    let assert_clean_ui = |runner: &RuneScreenRunner, label: &str| {
        assert!(
            runner.overflow_boxes().is_empty(),
            "{label}: overflow {:?}",
            runner.overflow_boxes()
        );
        for b in runner.probed_boxes() {
            let lower = b.text.to_ascii_lowercase();
            for banned in [
                "megamerge",
                "squash",
                "rebase",
                "commit",
                "queued",
                "up to date",
                "in sync",
            ] {
                assert!(
                    !lower.contains(banned),
                    "{label}: leaked banned term {banned:?} in {:?}",
                    b.text
                );
            }
        }
    };

    // ── #122: Loading state before first snapshot ─────────────────────────────
    let mut state = RuneShellState::new_workspace(1440.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog.clone())), 1);
    state.navigate_workspace(Route::Workspace);
    let _ = state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.settle();
    assert_clean_ui(&runner, "122/loading");
    let boxes = runner.probed_boxes();
    assert!(
        boxes.iter().any(|b| b.id == "ws-combined-loading"),
        "expected loading state before first snapshot"
    );
    assert!(
        !boxes.iter().any(|b| b.text.contains("Matches main.")),
        "loading state must never claim Matches main."
    );
    assert!(
        !boxes.iter().any(|b| b.id == "ws-btn-update-main"),
        "loading state must not offer dead Update from main action"
    );

    // ── #122: Repo refresh error beside healthy repo + Retry ──────────────────
    let error_snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 1,
        repo_names: vec!["repo-a".into(), "repo-b".into()],
        runs: runs.clone(),
        repo_errors: vec![("repo-b".into(), "disk offline".into())],
        ..Default::default()
    };
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(error_snap)),
        2,
    );
    runner.invalidate();
    runner.settle();
    assert_clean_ui(&runner, "122/repo-error");
    let boxes = runner.probed_boxes();
    assert!(boxes.iter().any(|b| b.id == "ws-repo-errors"));
    assert!(
        boxes
            .iter()
            .any(|b| b.text.contains("repo-b: disk offline"))
    );
    assert!(!boxes.iter().any(|b| b.text.contains("Matches main.")));
    runner
        .click("ws-btn-retry-refresh")
        .expect("click Retry refresh");
    let events = runner.state_mut().take_workspace_events();
    assert!(events.iter().any(|e| matches!(
        e,
        WorkspaceEvent::RefreshProjectWorkspace { project: p } if p == &project
    )));

    // ── #122: Omitted-only snapshot ───────────────────────────────────────────
    let omitted_only = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 2,
        repo_names: vec!["repo-a".into(), "repo-b".into()],
        runs: runs.clone(),
        omitted_large_files: vec![ProjectWorkspaceOmittedFile {
            repo: "repo-a".into(),
            path: "assets/model.bin".into(),
            size: 2_500_000,
            max_size: 1_048_576,
        }],
        ..Default::default()
    };
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(omitted_only)),
        3,
    );
    runner.invalidate();
    runner.settle();
    assert_clean_ui(&runner, "122/omitted-only");
    let boxes = runner.probed_boxes();
    assert!(boxes.iter().any(|b| b.id == "ws-omitted-files"));
    assert!(!boxes.iter().any(|b| b.text.contains("Matches main.")));

    // ── #122: Zero-match filter + Clear filters, and #123: Diff recovery ──────
    let combined_snap = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 3,
        repo_names: vec!["repo-a".into(), "repo-b".into()],
        runs: runs.clone(),
        combined_files: vec![ProjectWorkspaceCombinedFile {
            repo: "repo-a".into(),
            path: "same-name.rs".into(),
            kind: ChangeKind::Modified,
            added: 1,
            removed: 1,
            touched_by: vec![run_a.clone()],
        }],
        repo_revisions: [(
            "repo-a".to_owned(),
            ("trunk-1".to_owned(), "m-a-3".to_owned()),
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(combined_snap)),
        4,
    );
    runner.invalidate();
    runner.settle();

    runner
        .click("ws-filter-repo-repo-b")
        .expect("filter to repo-b with 0 matching files");
    let boxes = runner.probed_boxes();
    assert!(boxes.iter().any(|b| b.id == "ws-combined-no-matches"));
    assert!(!boxes.iter().any(|b| b.text.contains("Matches main.")));
    runner.click("ws-btn-clear-filters").expect("clear filters");
    assert!(
        runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-combined-file-0")
    );

    // #123: Select combined file -> no-body reply -> Unavailable + Retry ->
    // host error -> Failed + Retry -> success, and stale reply ignored.
    runner
        .click("ws-combined-file-0")
        .expect("select combined file");
    let _ = runner.state_mut().take_workspace_events();
    assert!(
        runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-combined-diff-loading")
    );

    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspaceFileDiff {
            project: project.clone(),
            repo: "repo-a".into(),
            path: "same-name.rs".into(),
            diff_key: ("trunk-1".into(), "m-a-3".into()),
            diff: None,
            error: None,
        },
        5,
    );
    runner.invalidate();
    runner.settle();
    assert_clean_ui(&runner, "123/unavailable");
    assert!(
        runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-combined-diff-unavailable")
    );

    runner
        .click("ws-combined-diff-retry")
        .expect("retry unavailable diff");
    let retry_ev = runner.state_mut().take_workspace_events();
    assert!(retry_ev.iter().any(|e| matches!(
        e,
        WorkspaceEvent::LoadProjectWorkspaceFileDiff { repo, path, .. }
            if repo == "repo-a" && path == "same-name.rs"
    )));

    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspaceFileDiff {
            project: project.clone(),
            repo: "repo-a".into(),
            path: "same-name.rs".into(),
            diff_key: ("trunk-1".into(), "m-a-3".into()),
            diff: None,
            error: Some("backend timeout".into()),
        },
        6,
    );
    runner.invalidate();
    runner.settle();
    assert_clean_ui(&runner, "123/failed");
    assert!(
        runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-combined-diff-failed")
    );

    runner
        .click("ws-combined-diff-retry")
        .expect("retry failed diff");
    let _ = runner.state_mut().take_workspace_events();
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspaceFileDiff {
            project: project.clone(),
            repo: "repo-a".into(),
            path: "same-name.rs".into(),
            diff_key: ("trunk-1".into(), "m-a-3".into()),
            diff: Some(sample_diff.clone()),
            error: None,
        },
        7,
    );
    // Late stale reply for old diff_key must not replace Loaded.
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspaceFileDiff {
            project: project.clone(),
            repo: "repo-a".into(),
            path: "same-name.rs".into(),
            diff_key: ("trunk-0".into(), "m-a-0".into()),
            diff: None,
            error: Some("stale error".into()),
        },
        8,
    );
    runner.invalidate();
    runner.settle();
    assert!(
        !runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-combined-diff-failed")
    );

    // ── #124 + #122 mixed + #121 same-count replacement ───────────────────────
    let dirty_two_same_name = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 4,
        repo_names: vec!["repo-a".into(), "repo-b".into()],
        runs: runs.clone(),
        dirty_files: vec![
            ProjectWorkspaceDirtyFile {
                repo: "repo-a".into(),
                path: "same-name.rs".into(),
                kind: ChangeKind::Modified,
                added: 1,
                removed: 1,
                diff: Some(sample_diff.clone()),
            },
            ProjectWorkspaceDirtyFile {
                repo: "repo-b".into(),
                path: "same-name.rs".into(),
                kind: ChangeKind::Modified,
                added: 3,
                removed: 0,
                diff: None,
            },
        ],
        dirty_added: 4,
        dirty_removed: 1,
        omitted_large_files: vec![ProjectWorkspaceOmittedFile {
            repo: "repo-a".into(),
            path: "huge.bin".into(),
            size: 3_000_000,
            max_size: 1_048_576,
        }],
        repo_edit_identities: [
            (
                "repo-a".to_owned(),
                WorkspaceRepoEditIdentity {
                    megamerge_commit_id: "m-a-4".into(),
                    wc_commit_id: "wc-a-4".into(),
                    user_commits_above_megamerge: 0,
                },
            ),
            (
                "repo-b".to_owned(),
                WorkspaceRepoEditIdentity {
                    megamerge_commit_id: "m-b-4".into(),
                    wc_commit_id: "wc-b-4".into(),
                    user_commits_above_megamerge: 0,
                },
            ),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(dirty_two_same_name)),
        9,
    );
    runner.invalidate();
    runner.settle();
    assert_clean_ui(&runner, "124/your-changes");
    assert!(
        runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-omitted-files"),
        "mixed edits must warn about omitted files before action"
    );

    // #124: Opening second same-named file (metadata-only card) sends exact repo-b/same-name.rs.
    runner
        .click("ws-dirty-open-1")
        .expect("open second same-name.rs in editor");
    let open_ev = runner.state_mut().take_workspace_events();
    assert!(
        open_ev.iter().any(|e| matches!(
            e,
            WorkspaceEvent::OpenProjectInEditor {
                project: p,
                file: Some((r, path)),
            } if p == &project && r == "repo-b" && path == "same-name.rs"
        )),
        "expected exact repo-b/same-name.rs target, got {open_ev:?}"
    );

    // Header editor action with no selected file opens project explicitly (file: None).
    runner
        .click("ws-btn-open-editor")
        .expect("open project in editor");
    let proj_open_ev = runner.state_mut().take_workspace_events();
    assert!(proj_open_ev.iter().any(|e| matches!(
        e,
        WorkspaceEvent::OpenProjectInEditor { project: p, file: None } if p == &project
    )));

    // #121: Open discard confirm on 1-file repo-a snapshot, replace with 1-file repo-b snapshot.
    let one_a = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 5,
        repo_names: vec!["repo-a".into(), "repo-b".into()],
        runs: runs.clone(),
        dirty_files: vec![ProjectWorkspaceDirtyFile {
            repo: "repo-a".into(),
            path: "a.rs".into(),
            kind: ChangeKind::Modified,
            added: 1,
            removed: 0,
            diff: None,
        }],
        dirty_added: 1,
        ..Default::default()
    };
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::ProjectWorkspace(Box::new(one_a)), 10);
    runner.invalidate();
    runner.settle();
    runner
        .click("ws-btn-discard")
        .expect("open discard confirm");
    assert!(
        runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-discard-confirm")
    );

    let one_b = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 6,
        repo_names: vec!["repo-a".into(), "repo-b".into()],
        runs: runs.clone(),
        dirty_files: vec![ProjectWorkspaceDirtyFile {
            repo: "repo-b".into(),
            path: "b.rs".into(),
            kind: ChangeKind::Modified,
            added: 1,
            removed: 0,
            diff: None,
        }],
        dirty_added: 1,
        ..Default::default()
    };
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(one_b.clone())),
        11,
    );
    runner.invalidate();
    runner.settle();
    assert_clean_ui(&runner, "121/invalidated");
    assert!(
        !runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-discard-confirm"),
        "same-count replacement must close stale discard confirmation"
    );

    // ── #125: Pending move blocks duplicate click, recovers from failure ──────
    runner.state_mut().workspace_commit_title.edit =
        rune::TextEdit::new("My move summary");
    runner
        .click("ws-btn-move-to-run")
        .expect("first Move to run click");
    let first_move = runner.state_mut().take_workspace_events();
    let request =
        move_request(&first_move, &project, &run_a, "My move summary");
    assert_clean_ui(&runner, "125/pending-move");
    assert!(
        runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-move-feedback")
    );
    // Repeat click before host ack emits nothing.
    let _ = runner.click("ws-btn-move-to-run");
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "repeat click while move is pending must not emit a duplicate request"
    );

    let reject =
        |project, operation, request| HostUpdate::ProjectWorkspaceRejected {
            project,
            operation,
            request,
            error: "lock timeout".into(),
        };
    for update in [
        HostUpdate::Alert {
            title: "Unrelated notification".into(),
            message: "lock timeout".into(),
        },
        reject(
            ProjectId("other-project".into()),
            WorkspaceOperation::Move,
            request.clone(),
        ),
        reject(
            project.clone(),
            WorkspaceOperation::Extract,
            request.clone(),
        ),
        reject(
            project.clone(),
            WorkspaceOperation::Move,
            format!("older-{request}"),
        ),
    ] {
        runner.state_mut().apply_host_update(&update, 12);
        runner.invalidate();
        runner.settle();
        assert!(runner.state().with_workspace(|ws| {
            matches!(ws.project_workspace_view_model(&project).move_feedback, Some(heiko_ui_state::project_workspace::WorkspaceMoveFeedback::Pending { .. }))
        }));
        let _ = runner.click("ws-btn-move-to-run");
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }

    // Host failure preserves summary and re-enables Move.
    let original_reply =
        reject(project.clone(), WorkspaceOperation::Move, request.clone());
    runner.state_mut().apply_host_update(&original_reply, 12);
    runner.invalidate();
    runner.settle();
    assert_clean_ui(&runner, "125/failed-move");
    assert_eq!(
        runner.state().workspace_commit_title.edit.text,
        "My move summary"
    );

    // Retry -> host queues it.
    runner
        .click("ws-btn-move-to-run")
        .expect("retry Move to run");
    let retry = runner.state_mut().take_workspace_events();
    assert_ne!(
        move_request(&retry, &project, &run_a, "My move summary"),
        request
    );
    runner.state_mut().apply_host_update(&original_reply, 12);
    runner.invalidate();
    runner.settle();
    assert!(runner.state().with_workspace(|ws| {
        matches!(ws.project_workspace_view_model(&project).move_feedback, Some(heiko_ui_state::project_workspace::WorkspaceMoveFeedback::Pending { .. }))
    }));
    let _ = runner.click("ws-btn-move-to-run");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    let mut queued_snap = one_b.clone();
    queued_snap.revision = 7;
    queued_snap.queued_route = Some(QueuedWorkspaceRoute {
        target_run: run_a.clone(),
        commit_title: "My move summary".into(),
        file_count: 1,
    });
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(queued_snap)),
        13,
    );
    runner.invalidate();
    runner.settle();
    assert_clean_ui(&runner, "125/queued-move");

    // ── #126: Create run from changes handoff, ordering & unrelated run ───────
    let mut dirty_extract = one_b.clone();
    dirty_extract.revision = 8;
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(dirty_extract)),
        14,
    );
    runner.invalidate();
    runner.settle();
    assert!(
        runner
            .probed_boxes()
            .iter()
            .any(|b| b.text.contains("Create run from changes")),
        "button must clearly state it creates a run from changes"
    );
    runner
        .click("ws-btn-start-new-run")
        .expect("click Create run from changes");
    let extract_events = runner.state_mut().take_workspace_events();
    let req_id = extract_events
        .iter()
        .find_map(|e| match e {
            WorkspaceEvent::StartRunFromWorkspace { request, .. } => {
                request.clone()
            }
            _ => None,
        })
        .expect("StartRunFromWorkspace must carry correlation request id");

    // Concurrent unrelated run must NOT take over Workspace.
    let unrelated = RunView::new(
        RunId("run-unrelated".into()),
        "Unrelated",
        "coder",
        "test",
    );
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(unrelated)), 15);
    assert_eq!(runner.state().route_debug(), "Workspace");

    // Clean snapshot arrives BEFORE matching RunView.
    let clean_after_extract = ProjectWorkspaceSnapshot {
        project: project.clone(),
        revision: 9,
        repo_names: vec!["repo-a".into(), "repo-b".into()],
        runs: runs.clone(),
        ..Default::default()
    };
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(clean_after_extract)),
        16,
    );

    // Matching RunView opens the exact created run while still on Workspace.
    let mut created = RunView::new(
        RunId("run-created-1".into()),
        "Extracted work",
        "coder",
        "test",
    );
    created.fork_request = Some(req_id);
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(created)), 17);
    assert_eq!(
        runner.state().route_debug(),
        "Run(RunId(\"run-created-1\"))"
    );

    // Returning to Workspace shows the direct handoff receipt with link.
    runner.state_mut().navigate_workspace(Route::Workspace);
    runner.invalidate();
    runner.settle();
    assert_clean_ui(&runner, "126/handoff-receipt");
    assert!(
        runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-extract-handoff")
    );
    assert!(
        runner
            .probed_boxes()
            .iter()
            .any(|b| b.id == "ws-extract-open-run")
    );

    // Navigating away before matching RunView arrives preserves navigation.
    let mut dirty_extract2 = one_b;
    dirty_extract2.revision = 10;
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(dirty_extract2)),
        18,
    );
    runner.invalidate();
    runner.settle();
    runner
        .click("ws-btn-start-new-run")
        .expect("second Create run from changes");
    let extract_events2 = runner.state_mut().take_workspace_events();
    let req_id2 = extract_events2
        .iter()
        .find_map(|e| match e {
            WorkspaceEvent::StartRunFromWorkspace { request, .. } => {
                request.clone()
            }
            _ => None,
        })
        .expect("second StartRunFromWorkspace request id");
    runner.state_mut().navigate_workspace(Route::Inbox {
        done: false,
        item: None,
    });
    let mut created2 = RunView::new(
        RunId("run-created-2".into()),
        "Background extract",
        "coder",
        "test",
    );
    created2.fork_request = Some(req_id2);
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(created2)), 19);
    assert!(
        runner.state().route_debug().starts_with("Inbox"),
        "navigating away must not be hijacked when created run arrives, got {}",
        runner.state().route_debug()
    );
}

#[test]
fn assistant_transcript_links_emit_desktop_open_url_in_prose_and_lists() {
    use heiko_agent::{event::RunEvent, tool::RunId as AgentRunId};
    use heiko_ui_plugin::{ProjectId, RepoId};
    use heiko_ui_rune::DesktopAction;
    use heiko_ui_state::{
        catalog::{Catalog, Project, Repo},
        route::Route,
        update::HostUpdate,
        view::RunView,
    };

    let project = ProjectId("proj-links".into());
    let repo = RepoId("repo-links".into());
    let mut catalog = Catalog {
        agent: "coder".into(),
        person: "alice".into(),
        ..Catalog::default()
    };
    catalog.projects =
        vec![Project::new("proj-links", "Links", [repo.clone()])];
    catalog.repos = vec![Repo {
        id: repo.clone(),
        project: project.clone(),
        name: "links-repo".into(),
        path: "/tmp/links-repo".into(),
        trunk: Some("main".into()),
        ..Repo::default()
    }];

    let run_id = AgentRunId("run-links-1".into());
    let mut run =
        RunView::new(run_id.clone(), "Link audit", "coder", "gpt-5.4");
    run.project = project;
    run.repos = vec![repo];

    let mut state = RuneShellState::new_workspace(1440.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
    state.apply_run_event(
        &RunEvent::TextDelta {
            run: run_id.clone(),
            parent: None,
            delta: concat!(
                "Open [Audit link](https://example.com/audit) for details.\n\n",
                "- Check [List link](https://example.com/list) as well.\n",
            )
            .to_owned(),
        },
        3,
    );
    state.navigate_workspace(Route::Run(run_id));
    state.take_desktop_actions();

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.settle();

    runner
        .click("https://example.com/audit")
        .expect("click prose link in assistant transcript");
    assert_eq!(
        runner.state_mut().take_desktop_actions(),
        vec![DesktopAction::OpenUrl(
            "https://example.com/audit".to_owned()
        )]
    );

    runner
        .click("https://example.com/list")
        .expect("click list link in assistant transcript");
    assert_eq!(
        runner.state_mut().take_desktop_actions(),
        vec![DesktopAction::OpenUrl(
            "https://example.com/list".to_owned()
        )]
    );
}

#[test]
fn details_repositories_property_resolves_only_run_membership() {
    use hegel::{TestCase, generators as gs};
    use heiko_ui_plugin::{ProjectId, RepoId};
    use heiko_ui_rune::bridge::resolve_run_repository_names;
    use heiko_ui_state::catalog::Repo;

    hegel::hegel(|tc: TestCase| {
        let catalog_repos = vec![
            Repo {
                id: RepoId("repo-a".into()),
                project: ProjectId("proj-a".into()),
                name: "alpha-core".into(),
                ..Repo::default()
            },
            Repo {
                id: RepoId("repo-b".into()),
                project: ProjectId("proj-b".into()),
                name: "beta-docs".into(),
                ..Repo::default()
            },
            Repo {
                id: RepoId("repo-c".into()),
                project: ProjectId("proj-a".into()),
                name: "gamma-lib".into(),
                ..Repo::default()
            },
        ];
        let run_ids: Vec<RepoId> = tc
            .draw(
                gs::vecs(gs::sampled_from(vec![
                    "repo-a",
                    "repo-b",
                    "repo-c",
                    "historical-99",
                ]))
                .max_size(4),
            )
            .into_iter()
            .map(|id| RepoId(id.into()))
            .collect();

        let resolved = resolve_run_repository_names(&run_ids, &catalog_repos);
        assert_eq!(resolved.len(), run_ids.len());
        if !run_ids.iter().any(|r| r.0 == "repo-b") {
            assert!(!resolved.iter().any(|name| name == "beta-docs"));
        }
        if run_ids.iter().any(|r| r.0 == "historical-99") {
            assert!(resolved.iter().any(|name| name == "historical-99"));
        }
    });
}

#[test]
fn details_panel_shows_only_run_repositories_and_handles_zero_and_historical() {
    use heiko_agent::tool::RunId as AgentRunId;
    use heiko_ui_plugin::{ProjectId, RepoId};
    use heiko_ui_state::{
        catalog::{Catalog, Project, Repo},
        route::Route,
        update::HostUpdate,
        view::RunView,
    };

    let proj_a = ProjectId("proj-alpha".into());
    let proj_b = ProjectId("proj-beta".into());
    let repo_a = RepoId("repo-alpha".into());
    let repo_b = RepoId("repo-beta".into());
    let repo_c = RepoId("repo-gamma".into());
    let mut catalog = Catalog {
        agent: "coder".into(),
        person: "alice".into(),
        ..Catalog::default()
    };
    catalog.projects = vec![
        Project::new("proj-alpha", "Alpha", [repo_a.clone(), repo_c.clone()]),
        Project::new("proj-beta", "Beta", [repo_b.clone()]),
    ];
    catalog.repos = vec![
        Repo {
            id: repo_a.clone(),
            project: proj_a.clone(),
            name: "alpha-core".into(),
            path: "/tmp/alpha".into(),
            trunk: Some("main".into()),
            ..Repo::default()
        },
        Repo {
            id: repo_b.clone(),
            project: proj_b.clone(),
            name: "beta-docs".into(),
            path: "/tmp/beta".into(),
            trunk: Some("main".into()),
            ..Repo::default()
        },
        Repo {
            id: repo_c.clone(),
            project: proj_a.clone(),
            name: "gamma-lib".into(),
            path: "/tmp/gamma".into(),
            trunk: Some("main".into()),
            ..Repo::default()
        },
    ];

    let inspector_texts = |run_repos: Vec<RepoId>| -> Vec<String> {
        let run_id = AgentRunId("run-repo-scope".into());
        let mut run =
            RunView::new(run_id.clone(), "Scoped", "coder", "gpt-5.4");
        run.project = proj_a.clone();
        run.repos = run_repos;

        let mut state = RuneShellState::new_workspace(1440.0);
        state.inspector_open = true;
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(catalog.clone())),
            1,
        );
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
        state.navigate_workspace(Route::Run(run_id));
        let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
        runner.settle();
        let inspector = runner
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("shell-inspector"))
            .expect("inspector rendered");
        let insp_x = inspector.rect[0];
        runner
            .elements()
            .into_iter()
            .filter(|el| el.rect[0] >= insp_x - 1.0)
            .filter_map(|el| el.text)
            .collect()
    };

    // 1. Single-repo run in a two-project catalog shows only Alpha's repo.
    let single = inspector_texts(vec![repo_a.clone()]);
    assert!(single.iter().any(|t| t == "alpha-core"));
    assert!(!single.iter().any(|t| t == "beta-docs"));
    assert!(!single.iter().any(|t| t == "gamma-lib"));

    // 2. Multi-repo run with an unrelated catalog repo shows both run repos, not Beta.
    let multi = inspector_texts(vec![repo_a.clone(), repo_c.clone()]);
    assert!(multi.iter().any(|t| t == "alpha-core"));
    assert!(multi.iter().any(|t| t == "gamma-lib"));
    assert!(!multi.iter().any(|t| t == "beta-docs"));

    // 3. Zero-repo run shows "None" and no catalog repos.
    let zero = inspector_texts(Vec::new());
    assert!(zero.iter().any(|t| t == "None"));
    assert!(!zero.iter().any(|t| t == "alpha-core"));
    assert!(!zero.iter().any(|t| t == "beta-docs"));

    // 4. Historical repository ID not in catalog is preserved without replacing with catalog.
    let hist = inspector_texts(vec![RepoId("legacy-repo-42".into())]);
    assert!(hist.iter().any(|t| t == "legacy-repo-42"));
    assert!(!hist.iter().any(|t| t == "alpha-core"));
    assert!(!hist.iter().any(|t| t == "beta-docs"));
}

#[test]
fn retry_and_stop_formatting_property_preserves_diagnostics() {
    use std::time::Duration;

    use hegel::{TestCase, generators as gs};
    use heiko_agent::event::StopReason;
    use heiko_ui_rune::bridge::{format_retry_label, format_stop_notice};

    hegel::hegel(|tc: TestCase| {
        let attempt = tc.draw(gs::integers::<u32>().min_value(1).max_value(20));
        let secs = tc.draw(gs::integers::<u64>().min_value(1).max_value(300));
        let retry_label =
            format_retry_label(attempt, Duration::from_secs(secs));
        assert!(retry_label.contains(&format!("attempt {attempt}")));
        assert!(retry_label.contains("Retrying"));

        let err = tc.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz0123456789 _-:")
                .min_size(1)
                .max_size(40),
        );
        let trimmed = err.trim();
        if !trimmed.is_empty() {
            let (headline, detail, is_error) =
                format_stop_notice(&StopReason::Error(err.clone()))
                    .expect("error stop produces notice");
            assert_eq!(headline, "Run failed");
            assert_eq!(detail.as_deref(), Some(err.as_str()));
            assert!(is_error);
        }
        assert!(format_stop_notice(&StopReason::Stop).is_none());
    });
}

#[test]
fn run_transcript_and_inspector_surface_retries_and_terminal_errors_on_desktop_and_phone()
 {
    use std::time::Duration;

    use heiko_agent::{
        event::{RunEvent, StopReason},
        tool::RunId as AgentRunId,
    };
    use heiko_ui_plugin::{ProjectId, RepoId};
    use heiko_ui_state::{
        catalog::{Catalog, Project, Repo},
        route::Route,
        update::HostUpdate,
        view::RunView,
    };

    let project = ProjectId("proj-diag".into());
    let repo = RepoId("repo-diag".into());
    let mut catalog = Catalog {
        agent: "coder".into(),
        person: "alice".into(),
        ..Catalog::default()
    };
    catalog.projects = vec![Project::new("proj-diag", "Diag", [repo.clone()])];
    catalog.repos = vec![Repo {
        id: repo.clone(),
        project: project.clone(),
        name: "diag-repo".into(),
        path: "/tmp/diag".into(),
        trunk: Some("main".into()),
        ..Repo::default()
    }];

    let build_state = |width: f32| {
        let run_id = AgentRunId("run-diag-1".into());
        let mut run =
            RunView::new(run_id.clone(), "Retry test", "coder", "gpt-5.4");
        run.project = project.clone();
        run.repos = vec![repo.clone()];

        let mut state = RuneShellState::new_workspace(width);
        state.inspector_open = true;
        state.inspector_events_open = true;
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(catalog.clone())),
            1,
        );
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
        state.apply_run_event(
            &RunEvent::Retry {
                run: run_id.clone(),
                turn: 1,
                attempt: 2,
                delay: Duration::from_secs(20),
                error: "provider rate limit 429".to_owned(),
            },
            3,
        );
        state.apply_run_event(
            &RunEvent::RunEnd {
                run: run_id.clone(),
                parent: None,
                stop: StopReason::Error(
                    "upstream 503 gateway failure".to_owned(),
                ),
                cost: 0.0,
            },
            4,
        );
        state.navigate_workspace(Route::Run(run_id));
        state
    };

    // Desktop: visible in transcript, Details error block, and Events list.
    let mut desktop =
        RuneScreenRunner::new(build_state(1440.0), (1440.0, 900.0));
    desktop.settle();
    let desk_texts: Vec<String> = desktop
        .elements()
        .into_iter()
        .filter_map(|el| el.text)
        .collect();
    assert!(
        desk_texts
            .iter()
            .any(|t| t.contains("Retrying (attempt 2) in 20s")),
        "missing retry headline on desktop: {desk_texts:?}"
    );
    assert!(
        desk_texts
            .iter()
            .any(|t| t.contains("provider rate limit 429")),
        "missing retry error on desktop: {desk_texts:?}"
    );
    assert!(
        desk_texts.iter().any(|t| t == "Run failed"),
        "missing terminal failure headline on desktop: {desk_texts:?}"
    );
    assert!(
        desk_texts
            .iter()
            .any(|t| t.contains("upstream 503 gateway failure")),
        "missing terminal error text on desktop: {desk_texts:?}"
    );
    assert!(
        desktop
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("inspector-error-detail")),
        "Details inspector should display error detail block"
    );

    // Phone: visible in transcript with zero horizontal overflow.
    let mut phone = RuneScreenRunner::new(build_state(390.0), (390.0, 844.0));
    phone.settle();
    let phone_texts: Vec<String> = phone
        .elements()
        .into_iter()
        .filter_map(|el| el.text)
        .collect();
    assert!(
        phone_texts
            .iter()
            .any(|t| t.contains("Retrying (attempt 2) in 20s"))
    );
    assert!(
        phone_texts
            .iter()
            .any(|t| t.contains("provider rate limit 429"))
    );
    assert!(
        phone_texts
            .iter()
            .any(|t| t.contains("upstream 503 gateway failure"))
    );
    assert!(
        phone.overflow_boxes().is_empty(),
        "phone retry/error transcript overflowed: {:?}",
        phone.overflow_boxes()
    );
}

#[test]
fn terminal_endings_property_refuse_submit_without_clearing_draft() {
    use hegel::{TestCase, generators as gs};
    use heiko_agent::{event::StopReason, tool::RunId as AgentRunId};
    use heiko_ui_state::{
        route::Route,
        update::HostUpdate,
        view::{Ending, RunStatus as ViewRunStatus, RunView},
        workspace::WorkspaceEvent,
    };

    hegel::hegel(|tc: TestCase| {
        let draft = tc.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz0123456789 ")
                .min_size(1)
                .max_size(32),
        );
        if draft.trim().is_empty() {
            return;
        }
        let ending = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => Ending::Merged { prs: 1 },
            1 => Ending::Landed {
                on: AgentRunId("parent-1".into()),
                changes: 2,
            },
            _ => Ending::Dropped,
        };

        let run_id = AgentRunId("run-ended-prop".into());
        let mut run = RunView::new(run_id.clone(), "Ended", "coder", "gpt-5.4");
        run.status = ViewRunStatus::Finished(StopReason::Stop);
        run.ending = Some(ending);

        let mut state = RuneShellState::new_workspace(1440.0);
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
        state.navigate_workspace(Route::Run(run_id));
        state.take_workspace_events();
        state.set_composer_text(draft.clone());

        state.apply(ShellAction::SubmitPrompt);
        let events = state.take_workspace_events();
        assert!(
            !events
                .iter()
                .any(|ev| matches!(ev, WorkspaceEvent::Say { .. })),
            "terminal run must never emit WorkspaceEvent::Say"
        );
        assert_eq!(
            state.composer.text, draft,
            "terminal run must preserve draft text"
        );
    });
}

#[test]
fn terminal_runs_replace_composer_with_next_action_while_normal_finished_run_keeps_it()
 {
    use heiko_agent::{event::StopReason, tool::RunId as AgentRunId};
    use heiko_ui_state::{
        route::Route,
        update::HostUpdate,
        view::{Ending, RunStatus as ViewRunStatus, RunView},
        workspace::WorkspaceEvent,
    };

    // 1. Merged via PullRequestMerged while a draft is open: composer replaced, draft preserved.
    let merged_id = AgentRunId("run-merged-1".into());
    let mut merged_run =
        RunView::new(merged_id.clone(), "Merged PR", "coder", "gpt-5.4");
    merged_run.status = ViewRunStatus::Finished(StopReason::Stop);
    let mut state = RuneShellState::new_workspace(1440.0);
    state.apply_host_update(&HostUpdate::Run(Box::new(merged_run)), 1);
    state.navigate_workspace(Route::Run(merged_id.clone()));
    state.set_composer_text("still typing follow-up");
    state.take_workspace_events();

    state.apply_host_update(
        &HostUpdate::PullRequestMerged {
            run: merged_id,
            prs: 1,
        },
        2,
    );
    state.apply(ShellAction::SubmitPrompt);
    assert!(
        !state
            .take_workspace_events()
            .iter()
            .any(|ev| matches!(ev, WorkspaceEvent::Say { .. }))
    );
    assert_eq!(state.composer.text, "still typing follow-up");

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.settle();
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("run-ended-bar"))
    );
    assert!(
        !runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("composer-input"))
    );
    runner
        .click("run-ended-new-run-btn")
        .expect("click New run on merged run");
    assert_eq!(runner.state().route, ShellRoute::NewRun);

    // 2. Landed run offers Open parent run and navigates to parent.
    let parent_id = AgentRunId("run-parent-1".into());
    let child_id = AgentRunId("run-landed-1".into());
    let parent_run =
        RunView::new(parent_id.clone(), "Parent", "coder", "gpt-5.4");
    let mut child_run =
        RunView::new(child_id.clone(), "Child", "coder", "gpt-5.4");
    child_run.status = ViewRunStatus::Finished(StopReason::Stop);
    child_run.ending = Some(Ending::Landed {
        on: parent_id.clone(),
        changes: 1,
    });
    let mut landed_state = RuneShellState::new_workspace(1440.0);
    landed_state.apply_host_update(&HostUpdate::Run(Box::new(parent_run)), 1);
    landed_state.apply_host_update(&HostUpdate::Run(Box::new(child_run)), 2);
    landed_state.navigate_workspace(Route::Run(child_id));
    let mut landed_runner =
        RuneScreenRunner::new(landed_state, (1440.0, 900.0));
    landed_runner.settle();
    landed_runner
        .click("run-ended-open-parent-btn")
        .expect("click Open parent run on landed run");
    assert_eq!(
        landed_runner.state().route,
        ShellRoute::Run("run-parent-1".into())
    );

    // 3. Dropped run replaces composer.
    let dropped_id = AgentRunId("run-dropped-1".into());
    let mut dropped_run =
        RunView::new(dropped_id.clone(), "Dropped", "coder", "gpt-5.4");
    dropped_run.status = ViewRunStatus::Finished(StopReason::Cancelled);
    dropped_run.ending = Some(Ending::Dropped);
    let mut dropped_state = RuneShellState::new_workspace(1440.0);
    dropped_state.apply_host_update(&HostUpdate::Run(Box::new(dropped_run)), 1);
    dropped_state.navigate_workspace(Route::Run(dropped_id));
    let mut dropped_runner =
        RuneScreenRunner::new(dropped_state, (1440.0, 900.0));
    dropped_runner.settle();
    assert!(
        dropped_runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("run-ended-bar"))
    );
    assert!(
        !dropped_runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("composer-input"))
    );

    // 4. Normal finished run (ending: None) keeps composer and sends follow-up.
    let normal_id = AgentRunId("run-normal-1".into());
    let mut normal_run =
        RunView::new(normal_id.clone(), "Normal done", "coder", "gpt-5.4");
    normal_run.status = ViewRunStatus::Finished(StopReason::Stop);
    let mut normal_state = RuneShellState::new_workspace(1440.0);
    normal_state.apply_host_update(&HostUpdate::Run(Box::new(normal_run)), 1);
    normal_state.navigate_workspace(Route::Run(normal_id.clone()));
    normal_state.set_composer_text("continue please");
    normal_state.take_workspace_events();
    let mut normal_runner =
        RuneScreenRunner::new(normal_state, (1440.0, 900.0));
    normal_runner.settle();
    assert!(
        normal_runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("composer-input"))
    );
    normal_runner.state_mut().apply(ShellAction::SubmitPrompt);
    let events = normal_runner.state_mut().take_workspace_events();
    assert!(events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::Say { run, text, .. }
            if run == &normal_id && text == "continue please"
    )));
}

fn submit_steering(state: &mut RuneShellState, text: &str) -> String {
    use heiko_ui_state::workspace::WorkspaceEvent;

    state.set_composer_text(text);
    state.apply(ShellAction::SubmitPrompt);
    state
        .take_workspace_events()
        .into_iter()
        .find_map(|event| {
            if let WorkspaceEvent::Say { request, .. } = event {
                request
            } else {
                None
            }
        })
        .expect("tracked Say")
}

#[test]
fn steering_delivery_state_machine_property() {
    use hegel::{TestCase, generators as gs};
    use heiko_agent::{
        event::{RunEvent, StopReason},
        tool::RunId as AgentRunId,
    };
    use heiko_ui_rune::SteeringDelivery::{
        self,
        Cancelled,
        Failed,
        Queued,
        Sending,
    };
    use heiko_ui_state::{
        route::Route,
        update::HostUpdate,
        view::{RunStatus, RunView},
    };

    hegel::hegel(|tc: TestCase| {
        let runs = [AgentRunId("run-a".into()), AgentRunId("run-b".into())];
        let mut state = RuneShellState::new_workspace(1440.0);
        for run in &runs {
            let mut view =
                RunView::new(run.clone(), "Steer", "coder", "gpt-5.4");
            view.status = RunStatus::Running;
            state.apply_host_update(&HostUpdate::Run(Box::new(view)), 1);
        }
        let mut model: [Vec<(String, String, SteeringDelivery)>; 2] =
            [Vec::new(), Vec::new()];
        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(24));
        for step in 0..steps {
            let at = (step as u64 + 1) * 10;
            let index = tc.draw(gs::integers::<usize>().max_value(1));
            let run = &runs[index];
            state.navigate_workspace(Route::Run(run.clone()));
            let pending = &mut model[index];
            let target =
                if pending.is_empty() {
                    None
                } else {
                    Some(tc.draw(
                        gs::integers::<usize>().max_value(pending.len() - 1),
                    ))
                };
            let text = "identical text".to_owned();
            match tc.draw(gs::integers::<u8>().max_value(8)) {
                0 => {
                    let request = submit_steering(&mut state, &text);
                    pending.push((request, text, Sending));
                }
                1 => {
                    let request = format!("peer-{step}");
                    state.apply_host_update(
                        &HostUpdate::Steered {
                            run: run.clone(),
                            text: text.clone(),
                            request: Some(request.clone()),
                        },
                        at,
                    );
                    pending.push((request, text, Queued));
                }
                2 => {
                    if let Some(pos) = target {
                        let (request, text, status) = &mut pending[pos];
                        let ack = HostUpdate::Steered {
                            run: run.clone(),
                            text: text.clone(),
                            request: Some(request.clone()),
                        };
                        state.apply_host_update(&ack, at);
                        state.apply_host_update(&ack, at + 1);
                        if *status == Sending {
                            *status = Queued;
                        }
                    }
                }
                3 => {
                    if let Some(pos) = target {
                        let (request, text, _) = pending.remove(pos);
                        state.apply_run_event(
                            &RunEvent::Steered {
                                run: run.clone(),
                                text: text.clone(),
                                request: Some(request.clone()),
                            },
                            at,
                        );
                        state.apply_host_update(
                            &HostUpdate::Steered {
                                run: run.clone(),
                                text,
                                request: Some(request),
                            },
                            at + 1,
                        );
                    }
                }
                4 => {
                    if let Some(pos) = target {
                        let (request, _, status) = &mut pending[pos];
                        state.apply_host_update(
                            &HostUpdate::SayFinished {
                                run: run.clone(),
                                request: request.clone(),
                                error: Some("offline".into()),
                            },
                            at,
                        );
                        if matches!(status, Sending | Queued) {
                            *status = Failed;
                        }
                    }
                }
                5 => {
                    state.apply_run_event(
                        &RunEvent::RunEnd {
                            run: run.clone(),
                            parent: None,
                            stop: StopReason::Cancelled,
                            cost: Default::default(),
                        },
                        at,
                    );
                    for (_, _, status) in pending.iter_mut() {
                        if *status == Queued {
                            *status = Cancelled;
                        }
                    }
                    state.apply_run_event(
                        &RunEvent::RunStart {
                            run: run.clone(),
                            parent: None,
                            agent: "coder".into(),
                            call: None,
                        },
                        at + 1,
                    );
                }
                6 => {
                    if let Some(pos) = target
                        && matches!(pending[pos].2, Cancelled | Failed)
                    {
                        let id =
                            state.pending_steers_for(run.0.as_ref())[pos].id;
                        state.set_composer_text("newer draft");
                        state.recover_pending_steer(run.0.as_ref(), id);
                        assert_eq!(
                            state.composer.text,
                            format!("newer draft\n{}", pending[pos].1)
                        );
                        pending.remove(pos);
                    }
                }
                7 => {
                    if let Some(pos) = target
                        && matches!(pending[pos].2, Cancelled | Failed)
                    {
                        let id =
                            state.pending_steers_for(run.0.as_ref())[pos].id;
                        state.dismiss_pending_steer(run.0.as_ref(), id);
                        pending.remove(pos);
                    }
                }
                _ => {
                    if let Some(pos) = target {
                        let (request, _, _) = pending.remove(pos);
                        state.apply_host_update(
                            &HostUpdate::SayFinished {
                                run: run.clone(),
                                request,
                                error: None,
                            },
                            at,
                        );
                    }
                }
            }

            for (run, expected) in runs.iter().zip(&model) {
                let seen: Vec<_> = state
                    .pending_steers_for(run.0.as_ref())
                    .iter()
                    .map(|entry| {
                        (
                            entry.request.clone().unwrap(),
                            entry.text.clone(),
                            entry.delivery,
                        )
                    })
                    .collect();
                assert_eq!(&seen, expected);
            }
        }
    });
}

#[test]
fn steering_messages_visible_through_sending_queued_read_and_stop_recovery() {
    use heiko_agent::{
        event::{RunEvent, StopReason},
        tool::RunId as AgentRunId,
    };
    use heiko_ui_rune::SteeringDelivery;
    use heiko_ui_state::{
        route::Route,
        update::HostUpdate,
        view::{Item, RunStatus as ViewRunStatus, RunView},
    };

    let run_id = AgentRunId("run-steer-ui".into());
    let mut run =
        RunView::new(run_id.clone(), "Steering UI", "coder", "gpt-5.4");
    run.status = ViewRunStatus::Running;

    let mut state = RuneShellState::new_workspace(1440.0);
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.navigate_workspace(Route::Run(run_id.clone()));

    let first = submit_steering(&mut state, "focus on unit tests");
    let second = submit_steering(&mut state, "focus on unit tests");
    assert_ne!(first, second);

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.settle();
    let sending_steers = runner.state().pending_steers_for("run-steer-ui");
    assert_eq!(sending_steers.len(), 2);
    assert_eq!(sending_steers[0].delivery, SteeringDelivery::Sending);
    assert_eq!(sending_steers[1].delivery, SteeringDelivery::Sending);
    let texts: Vec<String> = runner
        .elements()
        .into_iter()
        .filter_map(|el| el.text)
        .collect();
    assert!(texts.iter().any(|t| t == "focus on unit tests"));
    assert!(texts.iter().any(|t| t == "Sending…"));

    // 2. Delayed acknowledgment for the first message transitions #1 to Queued, #2 stays Sending.
    runner.state_mut().apply_host_update(
        &HostUpdate::Steered {
            run: run_id.clone(),
            text: "focus on unit tests".to_owned(),
            request: Some(first.clone()),
        },
        2,
    );
    runner.invalidate();
    runner.settle();
    let after_ack1 = runner.state().pending_steers_for("run-steer-ui");
    assert_eq!(after_ack1[0].delivery, SteeringDelivery::Queued);
    assert_eq!(after_ack1[1].delivery, SteeringDelivery::Sending);
    assert!(
        runner
            .elements()
            .iter()
            .filter_map(|el| el.text.as_deref())
            .any(|t| t.contains("Queued"))
    );

    // 3. Agent reads first message -> transitions into transcript history without duplicating.
    runner.state_mut().apply_run_event(
        &RunEvent::Steered {
            run: run_id.clone(),
            text: "focus on unit tests".to_owned(),
            request: Some(first),
        },
        3,
    );
    runner.invalidate();
    runner.settle();
    assert_eq!(runner.state().pending_steers_for("run-steer-ui").len(), 1);
    let user_items = runner.state().with_workspace(|ws| {
        ws.synced.runs[0]
            .items
            .iter()
            .filter(
                |i| matches!(i, Item::User(t) if t == "focus on unit tests"),
            )
            .count()
    });
    assert_eq!(user_items, 1, "read steering message must not duplicate");

    // 4. The host accepts the second, then the run is cancelled before it
    // is read -> retained for recovery.
    runner.state_mut().apply_host_update(
        &HostUpdate::Steered {
            run: run_id.clone(),
            text: "focus on unit tests".to_owned(),
            request: Some(second),
        },
        4,
    );
    runner.state_mut().apply_run_event(
        &RunEvent::RunEnd {
            run: run_id,
            parent: None,
            stop: StopReason::Cancelled,
            cost: 0.0,
        },
        4,
    );
    runner.invalidate();
    runner.settle();
    let remaining = runner.state().pending_steers_for("run-steer-ui");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].delivery, SteeringDelivery::Cancelled);
    let recover_key = format!("steer-recover-{}", remaining[0].id);
    runner
        .click(&recover_key)
        .expect("click Restore to composer");
    assert_eq!(runner.state().composer.text, "focus on unit tests");
    assert!(runner.state().pending_steers_for("run-steer-ui").is_empty());
}

#[test]
fn steering_messages_unread_at_stop_follow_the_host() {
    use heiko_agent::{
        event::{RunEvent, StopReason},
        tool::RunId as AgentRunId,
    };
    use heiko_ui_rune::SteeringDelivery;
    use heiko_ui_state::{
        models::ModelChoice,
        route::Route,
        update::HostUpdate,
        view::{RunStatus as ViewRunStatus, RunView},
    };

    let live = |id: &str| {
        let run_id = AgentRunId(id.into());
        let mut run = RunView::new(run_id.clone(), "Steer", "coder", "gpt-5.4");
        run.status = ViewRunStatus::Running;
        let mut state = RuneShellState::new_workspace(1440.0);
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
        state.navigate_workspace(Route::Run(run_id.clone()));
        for _ in 0..2 {
            let request = submit_steering(&mut state, "same words");
            state.apply_host_update(
                &HostUpdate::Steered {
                    run: run_id.clone(),
                    text: "same words".into(),
                    request: Some(request),
                },
                2,
            );
        }
        (run_id, state)
    };
    let end = |state: &mut RuneShellState, run: &AgentRunId, stop| {
        state.apply_run_event(
            &RunEvent::RunEnd {
                run: run.clone(),
                parent: None,
                stop,
                cost: 0.0,
            },
            3,
        );
    };

    // Cancelled before either identical message is read: the host drops
    // them, so both stay on screen as not read, each recoverable.
    let (run, mut state) = live("run-steer-cancel");
    end(&mut state, &run, StopReason::Cancelled);
    let left = state.pending_steers_for("run-steer-cancel").to_vec();
    assert_eq!(left.len(), 2);
    assert!(
        left.iter()
            .all(|p| p.delivery == SteeringDelivery::Cancelled)
    );

    // Stopped on its own: the host goes on with both, joined, as one resumed
    // message; they leave the pending list and show once in the transcript.
    let (run, mut state) = live("run-steer-error");
    end(&mut state, &run, StopReason::Error("provider down".into()));
    let remaining = state.pending_steers_for("run-steer-error").to_vec();
    assert_eq!(remaining.len(), 2);
    state.apply_host_update(
        &HostUpdate::Resumed {
            run: run.clone(),
            prompt: "same words\n\nsame words".into(),
            model: ModelChoice::default(),
            pictures: Vec::new(),
        },
        4,
    );
    for request in remaining.into_iter().map(|steer| steer.request.unwrap()) {
        state.apply_host_update(
            &HostUpdate::SayFinished {
                run: run.clone(),
                request,
                error: None,
            },
            5,
        );
    }
    assert!(state.pending_steers_for("run-steer-error").is_empty());

    // A message the host could not send keeps its text for recovery.
    let (run, mut state) = live("run-steer-fail");
    let request = submit_steering(&mut state, "third");
    state.apply_host_update(
        &HostUpdate::SayFinished {
            run: run.clone(),
            request,
            error: Some("offline".into()),
        },
        5,
    );
    let failed = state
        .pending_steers_for(run.0.as_ref())
        .iter()
        .find(|p| p.text == "third")
        .cloned()
        .expect("failed steer kept");
    assert_eq!(failed.delivery, SteeringDelivery::Failed);
    state.recover_pending_steer(run.0.as_ref(), failed.id);
    assert_eq!(state.composer.text, "third");
}

#[test]
fn tool_card_expand_toggle_property() {
    use hegel::{TestCase, generators as gs};

    hegel::hegel(|tc: TestCase| {
        let mut state = RuneShellState::new_workspace(1440.0);
        let run_id = "run-tool-prop";
        let call_id = tc.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz0123456789-_")
                .min_size(1)
                .max_size(12),
        );
        assert!(
            !state
                .expanded_cards
                .contains(&(run_id.to_owned(), call_id.clone()))
        );
        state.toggle_card(run_id, &call_id);
        assert!(
            state
                .expanded_cards
                .contains(&(run_id.to_owned(), call_id.clone()))
        );
        state.toggle_card(run_id, &call_id);
        assert!(
            !state
                .expanded_cards
                .contains(&(run_id.to_owned(), call_id.clone()))
        );
    });
}

#[test]
fn tool_cards_expand_to_reveal_generic_failed_and_mcp_bodies() {
    use heiko_agent::{
        event::RunEvent,
        tool::{RunId as AgentRunId, ToolOutput},
    };
    use heiko_ui_plugin::{
        Manifest,
        Registry,
        UiPlugin,
        points,
        step::{Body, Step},
    };
    use heiko_ui_state::{route::Route, update::HostUpdate, view::RunView};
    use serde_json::json;

    struct TestMcpUi;
    impl UiPlugin for TestMcpUi {
        type State = ();
        type Data = ();
        type ProjectData = ();
        type Settings = ();

        fn name(&self) -> &'static str {
            "mcp-test"
        }

        fn declaration(&self) -> heiko_ui_plugin::Declaration {
            heiko_ui_plugin::Declaration::new()
        }

        fn manifest(&self) -> Manifest<Self> {
            Manifest::new().contribute(points::CARD, |at, _cx| {
                if !at.tool.starts_with("mcp__") {
                    return None;
                }
                let text = at
                    .data
                    .result
                    .as_ref()
                    .map(|r| r.text.clone())
                    .unwrap_or_default();
                Some(Step {
                    subject: Some("docs · search".to_owned()),
                    body: (!text.is_empty()).then_some(Body::Code {
                        lang: None,
                        text,
                        first_line: None,
                    }),
                    ..Step::default()
                })
            })
        }
    }

    // Register a test MCP card contributor returning Step::body (same contract as heiko-mcp).
    client_registry_comparison::install(&["mcp-test"], || {
        Registry::new().with(TestMcpUi)
    });

    let run_id = AgentRunId("run-tools-1".into());
    let run =
        RunView::new(run_id.clone(), "Tool inspection", "coder", "gpt-5.4");

    let mut state = RuneShellState::new_workspace(1440.0);
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);

    // 1. Generic tool with no custom renderer and two-line output.
    state.apply_run_event(
        &RunEvent::ToolStart {
            run: run_id.clone(),
            parent: None,
            call_id: "c-generic".into(),
            tool: "custom_probe".into(),
            args: json!({ "target": "src/main.rs" }),
        },
        2,
    );
    state.apply_run_event(
        &RunEvent::ToolEnd {
            run: run_id.clone(),
            parent: None,
            call_id: "c-generic".into(),
            output: ToolOutput::text("generic line alpha\ngeneric line beta")
                .into(),
            is_error: false,
        },
        3,
    );

    // 2. Failed generic tool with multi-line error output.
    state.apply_run_event(
        &RunEvent::ToolStart {
            run: run_id.clone(),
            parent: None,
            call_id: "c-failed".into(),
            tool: "custom_check".into(),
            args: json!({ "suite": "smoke" }),
        },
        4,
    );
    state.apply_run_event(
        &RunEvent::ToolEnd {
            run: run_id.clone(),
            parent: None,
            call_id: "c-failed".into(),
            output: ToolOutput::text(
                "boom first line\nboom second detail line",
            )
            .into(),
            is_error: true,
        },
        5,
    );

    // 3. MCP tool with contributed Step::body.
    state.apply_run_event(
        &RunEvent::ToolStart {
            run: run_id.clone(),
            parent: None,
            call_id: "c-mcp".into(),
            tool: "mcp__docs__search".into(),
            args: json!({ "query": "fork checkpoint" }),
        },
        6,
    );
    state.apply_run_event(
        &RunEvent::ToolEnd {
            run: run_id.clone(),
            parent: None,
            call_id: "c-mcp".into(),
            output: ToolOutput::text("mcp payload secret marker").into(),
            is_error: false,
        },
        7,
    );

    state.navigate_workspace(Route::Run(run_id));
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.settle();

    // Collapsed by default: bodies hidden, compact summaries shown.
    let collapsed_texts: Vec<String> = runner
        .elements()
        .into_iter()
        .filter_map(|el| el.text)
        .collect();
    assert!(
        !collapsed_texts
            .iter()
            .any(|t| t.contains("generic line alpha"))
    );
    assert!(
        !collapsed_texts
            .iter()
            .any(|t| t.contains("boom second detail line"))
    );
    assert!(
        !collapsed_texts
            .iter()
            .any(|t| t.contains("mcp payload secret marker"))
    );

    // Expand generic tool card -> reveals arguments and both output lines.
    runner
        .click("tool-toggle-c-generic")
        .expect("expand generic tool card");
    let generic_texts: Vec<String> = runner
        .elements()
        .into_iter()
        .filter_map(|el| el.text)
        .collect();
    assert!(
        generic_texts
            .iter()
            .any(|t| t.contains("generic line alpha")
                && t.contains("generic line beta")),
        "expanded generic tool card should show full output: {generic_texts:?}"
    );
    assert!(
        generic_texts.iter().any(|t| t.contains("src/main.rs")),
        "expanded generic tool card should show arguments: {generic_texts:?}"
    );

    // Expand failed tool card -> reveals full multi-line error.
    runner
        .click("tool-toggle-c-failed")
        .expect("expand failed tool card");
    let failed_texts: Vec<String> = runner
        .elements()
        .into_iter()
        .filter_map(|el| el.text)
        .collect();
    assert!(
        failed_texts
            .iter()
            .any(|t| t.contains("boom second detail line")),
        "expanded failed tool card should reveal second error line: {failed_texts:?}"
    );

    // Expand MCP tool card -> reveals contributed Step::body.
    runner
        .click("tool-toggle-c-mcp")
        .expect("expand MCP tool card");
    let mcp_texts: Vec<String> = runner
        .elements()
        .into_iter()
        .filter_map(|el| el.text)
        .collect();
    assert!(
        mcp_texts
            .iter()
            .any(|t| t.contains("mcp payload secret marker")),
        "expanded MCP tool card should reveal contributed Step::body: {mcp_texts:?}"
    );
}

#[test]
fn fork_turn_checkpoint_property() {
    use hegel::{TestCase, generators as gs};
    use heiko_agent::tool::RunId as AgentRunId;
    use heiko_ui_state::{
        route::Route,
        update::HostUpdate,
        view::RunView,
        workspace::WorkspaceEvent,
    };

    hegel::hegel(|tc: TestCase| {
        let turn = tc.draw(gs::integers::<u32>().min_value(1).max_value(50));
        let run_id = AgentRunId("run-fork-prop".into());
        let run = RunView::new(run_id.clone(), "Fork prop", "coder", "gpt-5.4");
        let mut state = RuneShellState::new_workspace(1440.0);
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
        state.navigate_workspace(Route::Run(run_id.clone()));
        state.take_workspace_events();

        state.apply(ShellAction::ForkActiveRunAt(turn));
        let targeted = state.take_workspace_events();
        let [
            WorkspaceEvent::Fork {
                run,
                turn: Some(target_turn),
                request: Some(request),
                ..
            },
        ] = targeted.as_slice()
        else {
            panic!("expected one targeted Fork, got {targeted:?}");
        };
        assert_eq!(run, &run_id);
        assert_eq!(*target_turn, turn);

        // Both entry points share the pending request.
        state.apply(ShellAction::ForkActiveRun);
        state.apply(ShellAction::ForkActiveRunAt(turn + 1));
        assert!(state.take_workspace_events().is_empty());

        let child = AgentRunId("requested-child".into());
        let mut view = RunView::new(child, "Child", "coder", "gpt-5.4");
        view.fork_request = Some(request.clone());
        state.apply_host_update(&HostUpdate::Run(Box::new(view)), 2);
        state.navigate_workspace(Route::Run(run_id.clone()));
        state.take_workspace_events();

        // After completion, a deliberate empty fork of the latest turn works.
        state.apply(ShellAction::ForkActiveRun);
        let latest = state.take_workspace_events();
        let [
            WorkspaceEvent::Fork {
                run,
                turn: None,
                request: Some(latest_request),
                prompt,
                ..
            },
        ] = latest.as_slice()
        else {
            panic!("expected one latest-turn Fork, got {latest:?}");
        };
        assert_eq!(run, &run_id);
        assert_ne!(latest_request, request);
        assert!(prompt.is_empty());
    });
}

#[test]
fn turn_checkpoints_expose_per_turn_fork_and_surface_unavailable_errors() {
    use heiko_agent::{event::RunEvent, tool::RunId as AgentRunId};
    use heiko_ui_state::{
        route::Route,
        update::HostUpdate,
        view::{Origin as ViewOrigin, RunView},
        workspace::WorkspaceEvent,
    };

    let run_id = AgentRunId("run-turns-1".into());
    let run = RunView::new(run_id.clone(), "Two turns", "coder", "gpt-5.4");

    let mut state = RuneShellState::new_workspace(1440.0);
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.apply_run_event(
        &RunEvent::TextDelta {
            run: run_id.clone(),
            parent: None,
            delta: "First reply".into(),
        },
        2,
    );
    state.apply_run_event(
        &RunEvent::TurnEnd {
            run: run_id.clone(),
            turn: 1,
            usage: Default::default(),
        },
        3,
    );
    state.apply_run_event(
        &RunEvent::TextDelta {
            run: run_id.clone(),
            parent: None,
            delta: "Second reply".into(),
        },
        4,
    );
    state.apply_run_event(
        &RunEvent::TurnEnd {
            run: run_id.clone(),
            turn: 2,
            usage: Default::default(),
        },
        5,
    );
    state.navigate_workspace(Route::Run(run_id.clone()));
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.settle();

    // Both turn checkpoints are exposed in the transcript.
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("fork-turn-1"))
    );
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("fork-turn-2"))
    );

    // Click Turn 1 fork button -> emits WorkspaceEvent::Fork with turn: Some(1).
    runner
        .click("fork-turn-1")
        .expect("click Fork here on turn 1");
    let events = runner.state_mut().take_workspace_events();
    let req_id = events
        .iter()
        .find_map(|ev| match ev {
            WorkspaceEvent::Fork {
                run,
                turn: Some(1),
                request,
                ..
            } if run == &run_id => request.clone(),
            _ => None,
        })
        .expect("expected WorkspaceEvent::Fork with turn: Some(1)");

    // Unavailable checkpoint error from host is surfaced without falling back to latest.
    runner.state_mut().apply_host_update(
        &HostUpdate::LaunchFailed {
            request: req_id.clone(),
            error: "Turn 1 has no commit to fork from".into(),
        },
        6,
    );
    runner.invalidate();
    runner.settle();
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("fork-failed-banner"))
    );
    assert!(
        runner
            .elements()
            .iter()
            .filter_map(|el| el.text.as_deref())
            .any(|t| t.contains("Turn 1 has no commit to fork from"))
    );

    // Now simulate a successful fork from turn 1 and verify the child run's starting checkpoint.
    runner
        .click("fork-retry-btn")
        .expect("retry fork from turn 1");
    let retry_events = runner.state_mut().take_workspace_events();
    let retry_req = retry_events
        .iter()
        .find_map(|ev| match ev {
            WorkspaceEvent::Fork {
                run,
                turn: Some(1),
                request,
                ..
            } if run == &run_id => request.clone(),
            _ => None,
        })
        .expect("retried original turn");
    assert_ne!(retry_req, req_id);

    let child_id = AgentRunId("run-turns-fork-1".into());
    let mut child =
        RunView::new(child_id.clone(), "Forked at turn 1", "coder", "gpt-5.4");
    child.origin = ViewOrigin::Fork {
        from: run_id,
        turn: 1,
    };
    child.fork_request = Some(retry_req);
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(child)), 7);
    runner.invalidate();
    runner.settle();

    assert_eq!(
        runner.state().route,
        ShellRoute::Run("run-turns-fork-1".into())
    );
    assert!(
        runner
            .elements()
            .iter()
            .filter_map(|el| el.text.as_deref())
            .any(|t| t == "Forked from turn 1")
    );
}

/// Review & ship (ADR 0082), rendered: a finished run's link opens the
/// screen, each step's one action is sent once, checks from an earlier
/// push read stale and hold Merge back, and fresh checks offer Merge, on
/// a desktop and a phone without overflow.
#[test]
fn review_and_ship_walks_a_finished_run_to_merge_with_bound_validation() {
    use heiko_agent::{event::StopReason, tool::RunId};
    use heiko_ui_state::{
        pull_request::{Checks, PrState, PullRequest, Review, Revisions},
        route::Route,
        update::HostUpdate,
        view::{RunStatus, RunView},
        workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
    };

    const HEAD: &str = "3f2a91c0d4e18b7a6c55e0f3b2d19a8c7e6f5041";
    const FIRST_PUSH: &str = "5b7c1d9e3f2a4b6c8d0e1f2a3b4c5d6e7f8a9b0c";
    const SECOND_PUSH: &str = "a8d3e6f1b4c7d0e2f5a8b1c4d7e0f3a6b9c2d5e8";

    fn text_of(runner: &RuneScreenRunner, key: &str) -> Option<String> {
        runner
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .and_then(|el| el.text)
    }

    fn has(runner: &RuneScreenRunner, key: &str) -> bool {
        runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(key))
    }

    let id = RunId("retry-after".into());
    let draft = PullRequest {
        repo: "cfcosta/heiko".into(),
        repo_name: "heiko".into(),
        head: "heiko/retry-after".into(),
        base: "main".into(),
        mergeable: true,
        title: "Honor retry-after".into(),
        tests: Some("14 tests passed".into()),
        keep_pushing: true,
        state: PrState::Draft,
        revisions: Revisions {
            revision: Some(HEAD.into()),
            tests_on: Some(HEAD.into()),
            ..Revisions::default()
        },
        ..PullRequest::default()
    };
    let opened = |pushed: &str, checks_on: &str| {
        let mut pr = draft.clone();
        pr.state = PrState::Opened {
            number: 142,
            url: "https://github.com/cfcosta/heiko/pull/142".into(),
            checks: Checks::Passed,
            review: Review::Approved,
            mergeable: true,
        };
        pr.revisions.pushed = Some(pushed.into());
        pr.revisions.checks_on = Some(checks_on.into());
        pr
    };

    for (width, height) in [(1440.0, 900.0), (390.0, 844.0)] {
        let mut ws = HeadlessWorkspace::new(
            heiko_crdt::dot::ReplicaId::from_bytes([9; 16]),
        );
        let mut run = RunView::new(id.clone(), "Retry after", "coder", "m");
        run.status = RunStatus::Finished(StopReason::Stop);
        ws.apply(&HostUpdate::Run(Box::new(run)), 1);
        ws.apply(
            &HostUpdate::RunHeads {
                run: id.clone(),
                heads: [("heiko".to_owned(), HEAD.to_owned())].into(),
            },
            2,
        );
        ws.navigate(Route::Run(id.clone()));
        let mut runner = RuneScreenRunner::new(
            RuneShellState::from_workspace(ws, width),
            (width, height),
        );
        let push = |runner: &mut RuneScreenRunner, pr: PullRequest| {
            runner.state_mut().apply_host_update(
                &HostUpdate::PullRequest {
                    run: id.clone(),
                    pr: Box::new(pr),
                },
                3,
            );
            runner.invalidate();
            runner.settle();
        };

        assert_eq!(
            text_of(&runner, "run-review-stage").as_deref(),
            Some("Ready for review")
        );
        runner.click("run-review-ship").expect("Review & ship link");
        assert_eq!(
            runner.state().route,
            ShellRoute::PullRequest("retry-after".into())
        );
        assert!(runner.overflow_boxes().is_empty(), "{width}: review");

        runner.click("ship-write").expect("Write pull request");
        assert_eq!(
            runner.state_mut().take_workspace_events(),
            vec![WorkspaceEvent::PreparePullRequest { run: id.clone() }]
        );
        runner.invalidate();
        runner.settle();
        assert_eq!(text_of(&runner, "ship-stage").as_deref(), Some("Writing"));
        assert!(!has(&runner, "ship-write"), "sent once");

        push(&mut runner, draft.clone());
        assert_eq!(text_of(&runner, "ship-stage").as_deref(), Some("Draft"));
        assert_eq!(
            text_of(&runner, "ship-freshness-0").as_deref(),
            Some("current")
        );
        runner.click("ship-open").expect("Open pull request");
        assert!(matches!(
            runner.state_mut().take_workspace_events().as_slice(),
            [WorkspaceEvent::CreatePullRequest { run, .. }] if *run == id
        ));

        // A later push: the checks still speak for the first head.
        push(&mut runner, opened(SECOND_PUSH, FIRST_PUSH));
        assert_eq!(
            text_of(&runner, "ship-stage").as_deref(),
            Some("In review")
        );
        assert_eq!(
            text_of(&runner, "ship-freshness-1").as_deref(),
            Some("stale, now a8d3e6f1")
        );
        assert!(has(&runner, "ship-blocker-0"));
        assert!(!has(&runner, "ship-merge"));
        assert!(runner.overflow_boxes().is_empty(), "{width}: stale");

        push(&mut runner, opened(SECOND_PUSH, SECOND_PUSH));
        assert_eq!(
            text_of(&runner, "ship-stage").as_deref(),
            Some("Ready to merge")
        );
        runner.click("ship-merge").expect("Merge");
        assert_eq!(
            runner.state_mut().take_workspace_events(),
            vec![WorkspaceEvent::MergePullRequest { run: id.clone() }]
        );
        runner.invalidate();
        runner.settle();
        assert!(!has(&runner, "ship-merge"), "merge is sent once");
        assert!(runner.overflow_boxes().is_empty(), "{width}: merging");
    }
}

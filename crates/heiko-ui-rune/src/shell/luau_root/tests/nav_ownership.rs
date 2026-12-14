use heiko_ui_state::view::RunStatus;
use rune::{Ime, Key, KeyEvent, Mods};

use super::{harness::*, *};
use crate::shell::root::{Catalog as Roots, Choice};

fn seeded_state(width: f32, height: f32) -> RuneShellState {
    let mut state = workspace(width);
    state.window_size = (width, height);
    let mut run_a =
        RunView::new(RunId("hist-run-a".into()), "Alpha active", "coder", "m")
            .in_project("work", "heiko");
    run_a.status = RunStatus::Running;
    let run_b = RunView::new(
        RunId("hist-run-b".into()),
        "Home historical run",
        "coder",
        "m",
    )
    .in_project("home", "heiko");
    state.apply_host_update(&HostUpdate::History(vec![run_a, run_b]), 0);
    state.select_workspace_project(&"work".into());
    state.navigate_workspace(Route::Active);
    state.take_workspace_events();
    state
}

#[derive(Debug, PartialEq, Eq)]
struct JourneyStep {
    route: Route,
    project: Option<String>,
    selected_run: Option<String>,
    events: Vec<String>,
}

fn run_journey(choice: Choice, roots: &Roots) -> Vec<JourneyStep> {
    let is_luau = matches!(choice, Choice::Installed(_));
    let state = seeded_state(1280.0, 800.0);
    let mut runner =
        RuneScreenRunner::with_root(state, (1280.0, 800.0), roots, &choice)
            .expect("mount root");
    runner.settle();

    let snapshot = |runner: &mut RuneScreenRunner| -> JourneyStep {
        if is_luau {
            assert_no_legacy_body(runner);
        }
        let (route, project, selected_run) =
            runner.state().with_workspace(|ws| {
                (
                    ws.route().clone(),
                    ws.active_project_id().map(|id| id.0),
                    match ws.route() {
                        Route::Run(id) => Some(id.0.to_string()),
                        _ => None,
                    },
                )
            });
        let events = runner
            .state_mut()
            .take_workspace_events()
            .into_iter()
            .map(|e| format!("{e:?}"))
            .collect();
        JourneyStep {
            route,
            project,
            selected_run,
            events,
        }
    };

    let mut steps = Vec::new();
    // 1. Desktop Active
    steps.push(snapshot(&mut runner));

    // 2. Switch project to "home"
    let project_key = runner
        .elements()
        .into_iter()
        .find(|el| {
            !el.exiting
                && (el.key.as_deref() == Some("project-home")
                    || el.label.as_deref() == Some("Home layout"))
        })
        .and_then(|el| el.key)
        .expect("project switcher button for home");
    runner.click(&project_key).expect("switch project to home");
    runner.settle();
    steps.push(snapshot(&mut runner));

    // 3. Open Search, query historical run, press Enter
    runner.state_mut().apply(ShellAction::OpenSearch);
    runner.invalidate();
    runner.settle();
    runner.ime(Ime::Commit("Home historical run".into()));
    runner.settle();
    runner.send_key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    runner.settle();
    steps.push(snapshot(&mut runner));

    // 4. Resize to phone and open History via More drawer
    runner.resize(390.0, 844.0);
    runner.settle();
    let click_more = |runner: &mut RuneScreenRunner| {
        let key = runner
            .elements()
            .into_iter()
            .find(|el| {
                !el.exiting
                    && (el.key.as_deref() == Some("tab-more")
                        || el.label.as_deref() == Some("More")
                        || el.text.as_deref() == Some("More"))
            })
            .and_then(|el| el.key)
            .expect("More tab button");
        runner.click(&key).expect("click More tab");
        runner.settle();
    };
    let click_nav =
        |runner: &mut RuneScreenRunner, native_key: &str, label: &str| {
            let key = runner
                .elements()
                .into_iter()
                .find(|el| {
                    !el.exiting
                        && (el.key.as_deref() == Some(native_key)
                            || el.text.as_deref() == Some(label)
                            || el.label.as_deref() == Some(label))
                })
                .and_then(|el| el.key)
                .unwrap_or_else(|| panic!("missing nav control {label}"));
            runner.click(&key).expect("click nav control");
            runner.settle();
        };
    click_more(&mut runner);
    click_nav(&mut runner, "drawer-nav-history", "History");
    steps.push(snapshot(&mut runner));

    // 5. Return to Active work via More drawer
    click_more(&mut runner);
    click_nav(&mut runner, "drawer-nav-active", "Active work");
    steps.push(snapshot(&mut runner));

    steps
}

#[test]
fn client_nav_ownership_dual_root_journey_matches_state_focus_and_actions() {
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    let luau = run_journey(Choice::Installed(installed), &roots);

    assert_eq!(luau.len(), 5);
    assert_eq!(luau[0].route, Route::Active);
    assert_eq!(luau[1].project.as_deref(), Some("home"));
    assert_eq!(luau[2].route, Route::Run(RunId("hist-run-b".into())));
    assert_eq!(luau[3].route, Route::History);
    assert_eq!(luau[4].route, Route::Active);
}

#[test]
fn client_nav_ownership_rejects_substituted_history_body() {
    let mut roots = Roots::default();
    let faulted_id =
        register_body_fallback_root(&mut roots, "faulted-history-root");

    for (width, height) in [(1280.0, 800.0), (390.0, 844.0)] {
        for route in [Route::History, Route::Active, Route::Runs, Route::More] {
            let mut state = seeded_state(width, height);
            state.navigate_workspace(route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                state,
                (width, height),
                &roots,
                &Choice::Installed(faulted_id.clone()),
            ) else {
                panic!("faulted root must be rejected on {route:?}");
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(
                    "navigation and discovery routes cannot fall back to the legacy body"
                ),
                "unexpected rejection on {route:?}: {summary}"
            );
        }
    }
}

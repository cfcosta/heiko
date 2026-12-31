use hegel::{TestCase, generators as gs};
use heiko_ui_rune::{
    Route,
    RuneScreenRunner,
    RuneShellState,
    ShellAction,
    ShellEvent,
    ShellLayout,
};
use heiko_ui_state::workspace::{HostCommand, WorkspaceEvent};

use crate::common::{click_label, install_default_root};

#[test]
fn shell_observation_lifetime_is_scoped_to_one_runner() {
    let mut observed_state = RuneShellState::sample();
    install_default_root(&mut observed_state);
    let mut observed = RuneScreenRunner::new(observed_state, (1440.0, 900.0));
    let mut silent_state = RuneShellState::sample();
    install_default_root(&mut silent_state);
    let mut silent = RuneScreenRunner::new(silent_state, (1440.0, 900.0));
    silent.state_mut().set_event_observation(false);
    for runner in [&mut observed, &mut silent] {
        runner.open(Route::Conversations);
        click_label(runner, "Search");
    }
    assert!(silent.state().observed_events().is_empty());
    let actual = observed.state_mut().take_events();
    assert!(matches!(
        actual.as_slice(),
        [
            ShellEvent::Navigated {
                to: Route::Conversations,
                ..
            },
            ShellEvent::SearchChanged { open: true }
        ]
    ));
    assert!(observed.state_mut().take_events().is_empty());
    observed.state_mut().apply(ShellAction::CloseSearch);
    let copy = observed.state().clone();
    assert!(copy.observed_events().is_empty());
    observed.state_mut().set_event_observation(false);
    observed.open(Route::Models);
    observed.state_mut().set_event_observation(true);
    assert!(observed.state_mut().take_events().is_empty());
}

#[derive(Debug, Clone, Copy, hegel::PrettyPrintable)]
enum Step {
    Navigate,
    Resize,
    Search,
    Submit,
    Slash,
    Poll,
    Attach,
    Detach,
    Drain,
}

#[hegel::test(test_cases = 32)]
fn shell_observation_lifetime_matches_capture_and_delivery_schedules(
    tc: TestCase,
) {
    use Step::*;
    let steps = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            Navigate, Resize, Search, Submit, Slash, Poll, Attach, Detach,
            Drain,
        ]))
        .max_size(45),
    );
    let mut shell = RuneShellState::sample();
    let (a_id, b_id) = shell.with_workspace(|ws| {
        (
            ws.synced.runs[0].id.0.to_string(),
            ws.synced.runs[1].id.0.to_string(),
        )
    });
    let a = Route::run_id(a_id);
    let b = Route::run_id(b_id);
    shell.apply(ShellAction::Navigate(a.clone()));
    shell.take_workspace_events();
    let mut route = a.clone();
    let mut phone = false;
    let mut search = false;
    let mut attached = false;
    let mut expected = Vec::new();
    let mut delivery = Vec::new();
    for (index, step) in steps.into_iter().enumerate() {
        let mut events = Vec::new();
        match step {
            Navigate => {
                let to = if route == a { b.clone() } else { a.clone() };
                shell.apply(ShellAction::Navigate(to.clone()));
                events.push(ShellEvent::Navigated {
                    from: route,
                    to: to.clone(),
                });
                route = to;
                search = false;
                assert!(!shell.overlay.is_search());
            }
            Resize => {
                phone = !phone;
                let (width, layout) = if phone {
                    (390, ShellLayout::Phone)
                } else {
                    (1440, ShellLayout::Desktop)
                };
                shell.apply(ShellAction::Resize(width as f32));
                events.push(ShellEvent::Resized { width, layout });
            }
            Search => {
                search = !search;
                shell.apply(ShellAction::ToggleSearch);
                events.push(ShellEvent::SearchChanged { open: search });
            }
            Submit | Slash => {
                let prompt = if matches!(step, Slash) {
                    format!("/plan synthetic {index}")
                } else {
                    format!("ordinary {index}")
                };
                shell.set_composer_text(prompt.clone());
                shell.apply(ShellAction::SubmitPrompt);
                let Route::Run(id) = &route else {
                    unreachable!()
                };
                delivery.push((id.0.to_string(), prompt.clone()));
                events.push(ShellEvent::PromptSubmitted {
                    route: route.clone(),
                    prompt,
                });
            }
            Poll => assert_delivery(&mut shell, std::mem::take(&mut delivery)),
            Attach | Detach => {
                attached = matches!(step, Attach);
                shell.set_event_observation(attached);
                expected.clear();
            }
            Drain => {
                assert_eq!(shell.take_events(), std::mem::take(&mut expected));
                assert!(shell.take_events().is_empty());
            }
        }
        if attached {
            expected.extend(events);
        }
        assert_eq!(shell.observed_events(), expected);
    }
    assert_delivery(&mut shell, delivery);
    assert_eq!(shell.take_events(), expected);
}

fn assert_delivery(
    shell: &mut RuneShellState,
    expected: Vec<(String, String)>,
) {
    let actual = shell
        .take_workspace_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::Command(HostCommand::Say {
                run,
                text,
                images,
                ..
            }) if images.is_empty() => Some((run.0.to_string(), text)),
            WorkspaceEvent::Command(
                HostCommand::Ui { .. } | HostCommand::Change { .. },
            ) => None,
            event => panic!("unexpected sample dispatch: {event:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
    assert!(shell.take_workspace_events().is_empty());
}

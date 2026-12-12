use hegel::{TestCase, generators as gs};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    ShellAction,
    ShellCommand,
    ShellEvent,
    ShellLayout,
    ShellRoute,
};

#[test]
fn shell_observation_lifetime_is_scoped_to_one_runner() {
    let mut observed = RuneScreenRunner::sample((1440.0, 900.0));
    let mut silent =
        RuneScreenRunner::new(observed.state().clone(), (1440.0, 900.0));
    silent.state_mut().set_event_observation(false);
    for runner in [&mut observed, &mut silent] {
        runner.open(ShellRoute::History);
        runner.click("btn-search").unwrap();
    }
    assert!(silent.state().observed_events().is_empty());
    let actual = observed.state_mut().take_events();
    assert!(matches!(
        actual.as_slice(),
        [
            ShellEvent::Navigated {
                to: ShellRoute::History,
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
    observed.open(ShellRoute::NewRun);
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
    let a = ShellRoute::Run(shell.runs[0].id.clone());
    let b = ShellRoute::Run(shell.runs[1].id.clone());
    shell.apply(ShellAction::Navigate(a.clone()));
    shell.drain_commands();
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
                delivery.push(ShellCommand::OpenRoute { route: to.clone() });
                route = to;
                if search {
                    search = false;
                    events.push(ShellEvent::SearchChanged { open: false });
                }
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
                if matches!(step, Slash) {
                    delivery.push(ShellCommand::RunSlashCommand {
                        name: "/plan".into(),
                        args: format!("synthetic {index}"),
                    });
                } else {
                    let ShellRoute::Run(id) = &route else {
                        unreachable!()
                    };
                    delivery.push(ShellCommand::SendMessage {
                        run_id: id.clone(),
                        prompt: prompt.clone(),
                        images: Vec::new(),
                    });
                }
                events.push(ShellEvent::PromptSubmitted {
                    route: route.clone(),
                    prompt,
                });
            }
            Poll => {
                assert!(shell.take_workspace_events().is_empty());
                assert_eq!(
                    shell.drain_commands(),
                    std::mem::take(&mut delivery)
                );
            }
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
    assert_eq!(shell.drain_commands(), delivery);
    assert_eq!(shell.take_events(), expected);
}

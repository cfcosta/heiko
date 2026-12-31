//! Integration and property-based state-machine tests for `heiko-ui-rune`.

mod active_work;
mod common;
mod draft_sync;
mod issue_triage;
mod launch;
mod live_text_selection;
mod outbox;
mod pull_request;
mod search;
mod shell_observation;
mod slash_submission;
mod tabs;

use common::{DESKTOP, make_run_state};
use hegel::{Generator as _, TestCase, generators as gs};
use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_data::theme::{NARROW_MAX_PX, PHONE_MAX_PX};
use heiko_ui_rune::{Route, RuneShellState, ShellAction, ShellLayout};
use heiko_ui_state::{
    view::RunView,
    workspace::{HostCommand, WorkspaceEvent},
};

#[test]
fn always_workspace_keeps_empty_and_restored_targets_authoritative() {
    use heiko_ui_state::{
        route::Route,
        update::HostUpdate,
        workspace::{HostCommand, WorkspaceEvent},
    };

    let snapshot =
        RuneShellState::sample().with_workspace(|ws| ws.synced.clone());
    for width in [1440.0, 900.0, 390.0] {
        let mut state = RuneShellState::new(width);
        assert!(state.with_workspace(|ws| ws.synced.catalog.owners.is_none()));
        assert!(state.with_workspace(|ws| ws.synced.runs.is_empty()));
        assert_eq!(state.active_owner(), heiko_ui_plugin::OwnerId::Personal);
        assert!(state.active_model_choice().model.is_empty());

        state.navigate_workspace(Route::NewRun);
        state.set_composer_text("before the catalog arrives");
        state.take_workspace_events();
        state.apply(ShellAction::SubmitPrompt);
        assert!(state.take_workspace_events().is_empty());
        assert_eq!(state.composer_text(), "before the catalog arrives");
        assert!(state.with_workspace(|ws| ws.synced.runs.is_empty()));

        let missing = RunId("missing-run".into());
        state.navigate_workspace(Route::Run(missing));
        state.set_composer_text("keep this draft");
        state.take_workspace_events();
        state.apply(ShellAction::SubmitPrompt);
        assert!(state.take_workspace_events().is_empty());
        assert_eq!(state.composer_text(), "keep this draft");
        assert!(state.with_workspace(|ws| {
            !ws.synced
                .runs
                .iter()
                .any(|r| r.id.0.as_ref() == "missing-run")
        }));

        state.apply_host_update(
            &HostUpdate::Snapshot(Box::new(snapshot.clone())),
            1,
        );
        assert_eq!(state.route(), Route::board());
        assert!(state.active_run_id().is_none());
        let own = RunId("run-2".into());
        state.navigate_workspace(Route::Run(own.clone()));
        state.set_composer_text("send to the restored run");
        state.take_workspace_events();
        state.apply_host_update(
            &HostUpdate::LaunchFailed {
                request: heiko_ui_state::RequestId::fresh(),
                error: "stale refusal".into(),
            },
            2,
        );
        assert_eq!(state.composer_text(), "send to the restored run");
        state.apply(ShellAction::SubmitPrompt);
        let events = state.take_workspace_events();
        let sends = events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    WorkspaceEvent::Command(HostCommand::Say { .. })
                )
            })
            .collect::<Vec<_>>();
        assert!(
            matches!(
                sends.as_slice(),
                [WorkspaceEvent::Command(HostCommand::Say { run, text,  .. })]
                    if run == &own && text == "send to the restored run"
            ),
            "{events:?}"
        );
        assert!(state.take_workspace_events().is_empty());
    }
}

/// Model-based state machine verifying responsive breakpoints, back stack cap,
/// phone drawer, inspector visibility, and search palette invariants across
/// arbitrary sequences of resizes and navigation actions.
struct ShellStateMachine {
    state: RuneShellState,
    expected_route: Route,
    expected_back_stack: Vec<Route>,
    expected_layout: ShellLayout,
}

const MAX_BACK_STACK: usize = 64;

impl ShellStateMachine {
    fn new() -> Self {
        let state = RuneShellState::sample();
        let expected_back_stack =
            state.with_workspace(|ws| ws.back_stack().cloned().collect());
        Self {
            expected_route: state.route(),
            expected_back_stack,
            expected_layout: state.layout(),
            state,
        }
    }
}

#[hegel::state_machine]
impl ShellStateMachine {
    #[rule]
    fn navigate(&mut self, tc: TestCase) {
        use heiko_ui_state::{pairing::PairStep, setup::SetupStep};

        let target = tc.draw(
            gs::sampled_from(&[
                Route::Home,
                Route::board(),
                Route::Conversations,
                Route::More,
                Route::NewRun,
                Route::run_id("run-1"),
                Route::Conversations,
                Route::Models,
                Route::Plugins,
                Route::Repositories,
                Route::Active,
                Route::Setup(SetupStep::Welcome),
                Route::Pair(PairStep::Welcome),
            ])
            .print_as_debug(),
        );
        // Only an agent has a home. Without one it is the board.
        let lands = match &target {
            Route::Home => Route::default_for(self.state.active_owner()),
            target => target.clone(),
        };
        if self.expected_route != lands {
            self.expected_back_stack.push(self.expected_route.clone());
            if self.expected_back_stack.len() > MAX_BACK_STACK {
                let excess = self.expected_back_stack.len() - MAX_BACK_STACK;
                self.expected_back_stack.drain(0..excess);
            }
            self.expected_route = lands;
        }
        self.state.apply(ShellAction::Navigate(target));
        assert!(!self.state.overlay.is_phone_drawer());
        assert!(!self.state.overlay.is_search());
    }

    #[rule]
    fn go_back(&mut self, _tc: TestCase) {
        let consumed_by_phone_overlay = self.expected_layout.is_phone()
            && self.state.overlay != heiko_ui_rune::ShellOverlay::None;
        if !consumed_by_phone_overlay
            && let Some(prev) = self.expected_back_stack.pop()
        {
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
        let back_stack: Vec<Route> = self
            .state
            .with_workspace(|ws| ws.back_stack().cloned().collect());
        assert_eq!(self.state.route(), self.expected_route);
        assert_eq!(back_stack, self.expected_back_stack);
        assert_eq!(self.state.layout(), self.expected_layout);
        assert!(back_stack.len() <= MAX_BACK_STACK);

        // Phone drawer can never remain open outside Phone layout.
        if !self.state.layout().is_phone() {
            assert!(!self.state.overlay.is_phone_drawer());
            assert!(!self.state.phone_drawer_visible());
        }

        // Inspector visibility matches embedded panel on Desktop and drawer overlay on Narrow/Phone.
        if self.state.layout().allows_inspector() {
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
fn merged_sessions_refuse_submit_without_clearing_draft() {
    use heiko_agent::tool::RunId as AgentRunId;
    use heiko_ui_state::view::{Ending, RunStatus as ViewRunStatus};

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
        let run_id = AgentRunId("run-ended-prop".into());
        let mut run = RunView::new(run_id, "Ended", "coder", "gpt-5.4");
        run.status = ViewRunStatus::Finished(StopReason::Stop);
        run.ending = Some(Ending::Merged);

        let mut state = make_run_state(DESKTOP.0, run);
        state.set_composer_text(draft.clone());

        state.apply(ShellAction::SubmitPrompt);
        let events = state.take_workspace_events();
        assert!(
            !events.iter().any(|ev| matches!(
                ev,
                WorkspaceEvent::Command(HostCommand::Say { .. })
            )),
            "terminal run must never emit HostCommand::Say"
        );
        assert_eq!(
            state.composer.text, draft,
            "terminal run must preserve draft text"
        );
    });
}

fn submit_steering(
    state: &mut RuneShellState,
    text: &str,
) -> heiko_agent::event::RequestId {
    state.set_composer_text(text);
    state.apply(ShellAction::SubmitPrompt);
    state
        .take_workspace_events()
        .into_iter()
        .find_map(|event| {
            if let WorkspaceEvent::Command(HostCommand::Say {
                request, ..
            }) = event
            {
                Some(request)
            } else {
                None
            }
        })
        .expect("tracked Say")
}

#[test]
fn steering_delivery_state_machine_property() {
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
        let mut model: [Vec<(
            heiko_agent::event::RequestId,
            String,
            SteeringDelivery,
        )>; 2] = [Vec::new(), Vec::new()];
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
                    let request = heiko_agent::event::RequestId::fresh();
                    state.apply_host_update(
                        &HostUpdate::Steered {
                            run: run.clone(),
                            text: text.clone(),
                            request,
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
                            request: *request,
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
                        state.apply_run_event(&RunEvent::Steered {
                            source: heiko_ai::message::InputSource::Person,
                            run: run.clone(),
                            text: text.clone(),
                            request: Some(request),
                        });
                        state.apply_host_update(
                            &HostUpdate::Steered {
                                run: run.clone(),
                                text,
                                request,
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
                                request: *request,
                                error: Some("offline".into()),
                            },
                            at,
                        );
                        if matches!(status, Sending | Queued) {
                            *status = Failed("offline".into());
                        }
                    }
                }
                5 => {
                    state.apply_run_event(&RunEvent::RunEnd {
                        run: run.clone(),
                        stop: StopReason::Cancelled,
                        cost: Default::default(),
                    });
                    for (_, _, status) in pending.iter_mut() {
                        if *status == Queued {
                            *status = Cancelled;
                        }
                    }
                    state.apply_run_event(&RunEvent::RunStart {
                        run: run.clone(),
                        agent: "coder".into(),
                    });
                }
                6 => {
                    if let Some(pos) = target
                        && matches!(pending[pos].2, Cancelled | Failed(_))
                    {
                        let id = pending[pos].0;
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
                        && matches!(pending[pos].2, Cancelled | Failed(_))
                    {
                        let id = pending[pos].0;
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
                            entry.request,
                            entry.text.clone(),
                            entry.delivery.clone(),
                        )
                    })
                    .collect();
                assert_eq!(&seen, expected);
            }
        }
    });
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
                    request,
                },
                2,
            );
        }
        (run_id, state)
    };
    let end = |state: &mut RuneShellState, run: &AgentRunId, stop| {
        state.apply_run_event(&RunEvent::RunEnd {
            run: run.clone(),
            stop,
            cost: 0.0,
        });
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
        &HostUpdate::Resumed(Box::new(heiko_ui_state::update::Resumption {
            run: run.clone(),
            plan: heiko_ui_plugin::SessionPlan {
                choice: ModelChoice::default(),
                window: Some(2048),
                access: "local".into(),
                workspace: "here".into(),
            },
            input: heiko_ui_state::update::Input {
                source: heiko_ai::message::InputSource::Person,
                prompt: "same words".into(),
                pictures: Vec::new(),
            },
        })),
        4,
    );
    assert_eq!(state.pending_steers_for(run.0.as_ref()), remaining);
    for (i, steer) in remaining.iter().enumerate() {
        let request = steer.request;
        state.apply_host_update(
            &HostUpdate::SayFinished {
                run: run.clone(),
                request,
                error: None,
            },
            5,
        );
        assert_eq!(
            state.pending_steers_for(run.0.as_ref()),
            &remaining[i + 1..]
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
    assert_eq!(failed.delivery, SteeringDelivery::Failed("offline".into()));
    state.recover_pending_steer(run.0.as_ref(), failed.request);
    assert_eq!(state.composer.text, "third");
}

//! Integration and property-based state-machine tests for `heiko-ui-rune`.

mod active_work;
mod client_registry_comparison;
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

use common::{DESKTOP, make_run_state};
use hegel::{TestCase, generators as gs};
use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_data::theme::{NARROW_MAX_PX, PHONE_MAX_PX};
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_rune::{
    MAX_BACK_STACK,
    RuneShellState,
    ShellAction,
    ShellLayout,
    ShellRoute,
};
use heiko_ui_state::{view::RunView, workspace::WorkspaceEvent};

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

#[test]
fn always_workspace_keeps_empty_and_restored_targets_authoritative() {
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
fn details_repositories_property_resolves_only_run_membership() {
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
fn retry_and_stop_formatting_property_preserves_diagnostics() {
    use std::time::Duration;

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
fn terminal_endings_property_refuse_submit_without_clearing_draft() {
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
        let ending = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => Ending::Merged { prs: 1 },
            1 => Ending::Landed {
                on: AgentRunId("parent-1".into()),
                changes: 2,
            },
            _ => Ending::Dropped,
        };

        let run_id = AgentRunId("run-ended-prop".into());
        let mut run = RunView::new(run_id, "Ended", "coder", "gpt-5.4");
        run.status = ViewRunStatus::Finished(StopReason::Stop);
        run.ending = Some(ending);

        let mut state = make_run_state(DESKTOP.0, run);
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

fn submit_steering(state: &mut RuneShellState, text: &str) -> String {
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
fn fork_turn_checkpoint_property() {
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

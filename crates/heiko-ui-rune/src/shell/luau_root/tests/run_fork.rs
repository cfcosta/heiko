use heiko_ui_state::{view::Item, workspace::WorkspaceEvent};

use super::*;

const ROOT: &str = r#"
local ui = require("heiko").ui
local run_fork = require("run-fork")
return ui.root { id = "window", render = function(window, nav, body)
    if window.run_fork then
        local fork_ui = run_fork.render(window.run_fork, nav)
        if fork_ui ~= nil then
            return ui.stack({ fork_ui })
        end
    end
    return ui.stack({ body })
end }
"#;

fn install_run_fork_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), ROOT.into()),
                (
                    "run-fork".into(),
                    include_str!(
                        "../../../../../../client/default/src/run-fork.luau"
                    )
                    .into(),
                ),
            ]
            .into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
}

fn current(runner: &RuneScreenRunner) -> Arc<Mutex<Live>> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("expected installed root");
    };
    Arc::clone(live)
}

fn seeded_parent_state() -> RuneShellState {
    let mut state = workspace(1280.0);
    let mut repo = heiko_ui_state::catalog::Repo::new("work", "/work");
    repo.trunk = Some("main".into());
    let repo_id = repo.id.clone();
    state.apply_host_update(
        &HostUpdate::catalog(heiko_ui_state::catalog::Catalog {
            repos: vec![repo],
            projects: vec![heiko_ui_state::catalog::Project::new(
                "work",
                "Work",
                [repo_id],
            )],
            ..Default::default()
        }),
        0,
    );
    let mut parent = RunView::new(
        RunId("run-parent".into()),
        "Parent run",
        "coder",
        "model",
    )
    .in_project("work", "work");
    parent.items = vec![
        Item::User("First prompt".into()),
        Item::Text("First answer".into()),
        Item::TurnEnd { turn: 1 },
        Item::User("Second prompt".into()),
        Item::Text("Second answer".into()),
        Item::TurnEnd { turn: 2 },
    ];
    state.apply_host_update(&HostUpdate::Run(Box::new(parent)), 1);
    state.navigate_workspace(Route::Run(RunId("run-parent".into())));
    install_run_fork_root(&mut state);
    state.take_workspace_events();
    state
}

fn find_button(runner: &RuneScreenRunner, label: &str) -> Option<ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting && el.role == "button" && el.label.as_deref() == Some(label)
    })
}

fn click_button(runner: &mut RuneScreenRunner, label: &str) {
    let key = find_button(runner, label)
        .unwrap_or_else(|| panic!("missing button {label:?}"))
        .key
        .expect("button key");
    runner.click(&key).unwrap();
}

fn has_text(runner: &RuneScreenRunner, expected: &str) -> bool {
    runner
        .elements()
        .iter()
        .any(|el| !el.exiting && el.text.as_deref() == Some(expected))
}

fn take_fork_events(
    runner: &mut RuneScreenRunner,
) -> Vec<(String, Option<u32>, String, Option<String>)> {
    runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::Fork {
                run,
                turn,
                prompt,
                request,
                ..
            } => Some((run.0.to_string(), turn, prompt, request)),
            _ => None,
        })
        .collect()
}

fn announce_child(
    runner: &mut RuneScreenRunner,
    child_id: &str,
    request: &str,
    prompt: &str,
    now_nanos: u64,
) {
    let mut child =
        RunView::new(RunId(child_id.into()), "Child fork", "coder", "model")
            .in_project("work", "work");
    child.fork_request = Some(request.to_owned());
    child.items.push(Item::User(prompt.to_owned()));
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(child)), now_nanos);
    runner.invalidate();
    runner.settle();
}

#[test]
fn client_run_fork_emits_exact_fork_event_follows_idle_child_and_stays_when_typing_or_away()
 {
    let state = seeded_parent_state();
    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));

    // Active contribution owner is heiko-default-root / window.
    assert!(matches!(
        &runner.state().window_root,
        ActiveRoot::Installed { id, .. }
            if id.package.as_str() == "heiko-default-root"
                && id.contribution.as_str() == "window"
    ));
    assert!(has_text(&runner, "Turn 1 ended"));
    assert!(find_button(&runner, "Fork from turn 1").is_some());
    assert!(has_text(&runner, "Turn 2 ended"));
    assert!(find_button(&runner, "Fork from turn 2").is_some());

    // 1. Fork turn 1 with a draft prompt while idle -> follows child on arrival.
    runner.state_mut().set_composer_text("inspect index");
    runner.state_mut().take_workspace_events();
    click_button(&mut runner, "Fork from turn 1");
    let forks = take_fork_events(&mut runner);
    assert_eq!(forks.len(), 1, "single Fork command expected: {forks:?}");
    let (run_id, turn, prompt, request) = forks[0].clone();
    assert_eq!(run_id, "run-parent");
    assert_eq!(turn, Some(1));
    assert_eq!(prompt, "inspect index");
    let request = request.expect("fork request id");
    assert!(has_text(&runner, "Forking…"));
    assert!(
        find_button(&runner, "Fork from turn 1").is_none(),
        "pending fork must disable checkpoint button"
    );

    announce_child(&mut runner, "child-idle", &request, "inspect index", 2);
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Run(RunId("child-idle".into())),
        "untouched fork must follow child run"
    );

    // 2. Navigate back to parent, fork turn 2, then type into composer -> stays on parent.
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-parent".into())));
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();
    click_button(&mut runner, "Fork from turn 2");
    let forks = take_fork_events(&mut runner);
    assert_eq!(forks.len(), 1);
    assert_eq!(forks[0].1, Some(2));
    let req_typing = forks[0].3.clone().expect("fork request id");

    runner
        .state_mut()
        .set_composer_text("keep typing on parent");
    announce_child(&mut runner, "child-typing", &req_typing, "", 3);
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Run(RunId("run-parent".into())),
        "typing on parent must keep focus on parent"
    );
    assert_eq!(runner.state().composer.text, "keep typing on parent");

    // 3. Fork turn 1 then navigate away -> child arrival must not steal focus.
    runner.state_mut().set_composer_text("");
    runner.state_mut().take_workspace_events();
    click_button(&mut runner, "Fork from turn 1");
    let forks = take_fork_events(&mut runner);
    assert_eq!(forks.len(), 1);
    let req_away = forks[0].3.clone().expect("fork request id");

    runner.state_mut().navigate_workspace(Route::History);
    runner.invalidate();
    runner.settle();
    announce_child(&mut runner, "child-away", &req_away, "", 4);
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::History,
        "navigated-away fork must not steal focus"
    );
}

#[test]
fn client_run_fork_retries_edits_draft_and_dismisses_cleanly() {
    let state = seeded_parent_state();
    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));

    // Start fork with prompt, then type a newer parent draft before failure arrives.
    runner.state_mut().set_composer_text("original fork prompt");
    runner.state_mut().take_workspace_events();
    click_button(&mut runner, "Fork from turn 1");
    let forks = take_fork_events(&mut runner);
    assert_eq!(forks.len(), 1);
    let first_req = forks[0].3.clone().expect("first request id");

    runner.state_mut().set_composer_text("newer parent draft");
    runner.state_mut().apply_host_update(
        &HostUpdate::LaunchFailed {
            request: first_req.clone(),
            error: "offline".into(),
        },
        2,
    );
    runner.invalidate();
    runner.settle();

    assert!(has_text(&runner, "Could not fork the run"));
    assert!(has_text(&runner, "offline"));
    assert!(has_text(&runner, "original fork prompt"));
    assert!(find_button(&runner, "Retry").is_some());
    assert!(find_button(&runner, "Edit draft").is_some());
    assert!(find_button(&runner, "Dismiss").is_some());

    // Retry resends original intent with a fresh request ID and keeps newer draft.
    runner.state_mut().take_workspace_events();
    click_button(&mut runner, "Retry");
    let retries = take_fork_events(&mut runner);
    assert_eq!(retries.len(), 1);
    let (retry_run, retry_turn, retry_prompt, retry_req) = retries[0].clone();
    let retry_req = retry_req.expect("retry request id");
    assert_eq!(retry_run, "run-parent");
    assert_eq!(retry_turn, Some(1));
    assert_eq!(retry_prompt, "original fork prompt");
    assert_ne!(retry_req, first_req, "retry must generate fresh request ID");
    assert_eq!(runner.state().composer.text, "newer parent draft");

    // Failing retry and clicking Edit draft merges recovered prompt after newer draft.
    runner.state_mut().apply_host_update(
        &HostUpdate::LaunchFailed {
            request: retry_req,
            error: "still offline".into(),
        },
        3,
    );
    runner.invalidate();
    runner.settle();
    assert!(find_button(&runner, "Edit draft").is_some());
    click_button(&mut runner, "Edit draft");
    assert!(!has_text(&runner, "Could not fork the run"));
    assert_eq!(
        runner.state().composer.text,
        "newer parent draft\n\noriginal fork prompt"
    );

    // Empty-prompt failure hides Edit draft and Dismiss clears banner cleanly.
    runner.state_mut().set_composer_text("");
    runner.state_mut().take_workspace_events();
    click_button(&mut runner, "Fork from turn 2");
    let empty_forks = take_fork_events(&mut runner);
    assert_eq!(empty_forks.len(), 1);
    let empty_req = empty_forks[0].3.clone().expect("empty fork request");
    runner.state_mut().apply_host_update(
        &HostUpdate::LaunchFailed {
            request: empty_req,
            error: "rejected".into(),
        },
        4,
    );
    runner.invalidate();
    runner.settle();
    assert!(has_text(&runner, "Could not fork the run"));
    assert!(
        find_button(&runner, "Edit draft").is_none(),
        "empty prompt failure cannot offer Edit draft"
    );
    click_button(&mut runner, "Dismiss");
    assert!(!has_text(&runner, "Could not fork the run"));
    assert!(
        find_button(&runner, "Fork from turn 2").is_some(),
        "dismissing failure restores checkpoint buttons"
    );
}

#[test]
fn client_run_fork_rejects_reordered_checkpoints_dismissed_replies_and_out_of_order_children()
 {
    let state = seeded_parent_state();
    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));

    // Capture live handle and binding for turn 1 before reordering checkpoints.
    let (stale_fork_handle, stale_fork_binding) = {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let rendered = live.rendered.as_ref().unwrap();
        let view =
            &live.input.as_ref().unwrap().run_fork.as_ref().unwrap().view;
        let cp = view
            .checkpoints
            .iter()
            .find(|c| c.turn == 1)
            .expect("turn 1 checkpoint");
        let binding = view
            .bind(heiko_ui_client::run_fork::Action::ForkAt {
                item: cp.id.clone(),
                turn: 1,
            })
            .expect("turn 1 binding");
        let control = rendered
            .frame
            .targets
            .iter()
            .find_map(|(control, effect)| {
                matches!(effect, Effect::RunFork(b) if b == &binding)
                    .then_some(control)
            })
            .expect("turn 1 control");
        (
            live.registry.handle(rendered.mount, control).unwrap(),
            binding,
        )
    };

    // Reorder checkpoints (swap turn 1 and turn 2).
    runner.state_mut().update_workspace(|ws| {
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id.0.as_ref() == "run-parent")
            .unwrap();
        run.items.swap(2, 5);
        ((), Vec::new())
    });
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();

    {
        let live = current(&runner);
        let mut live = live.lock().unwrap();
        let run_fork = live.input.as_ref().unwrap().run_fork.as_ref().unwrap();
        assert!(
            !run_fork.admits(&stale_fork_binding),
            "reordered checkpoints must invalidate stale ForkAt binding"
        );
        live.activate(runner.state_mut(), stale_fork_handle, Source::Pointer);
    }
    assert!(
        take_fork_events(&mut runner).is_empty(),
        "stale ForkAt handle must not emit a Fork event after reorder"
    );

    // Start a real fork on turn 1, fail it, capture retry handle, dismiss, then replay handle.
    click_button(&mut runner, "Fork from turn 1");
    let forks = take_fork_events(&mut runner);
    assert_eq!(forks.len(), 1);
    let req_dismissed = forks[0].3.clone().expect("request id");
    runner.state_mut().apply_host_update(
        &HostUpdate::LaunchFailed {
            request: req_dismissed.clone(),
            error: "boom".into(),
        },
        2,
    );
    runner.invalidate();
    runner.settle();

    let (stale_retry_handle, stale_retry_binding) = {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let rendered = live.rendered.as_ref().unwrap();
        let view =
            &live.input.as_ref().unwrap().run_fork.as_ref().unwrap().view;
        let binding = view
            .bind(heiko_ui_client::run_fork::Action::Retry {
                request: req_dismissed.clone(),
            })
            .expect("retry binding");
        let control = rendered
            .frame
            .targets
            .iter()
            .find_map(|(control, effect)| {
                matches!(effect, Effect::RunFork(b) if b == &binding)
                    .then_some(control)
            })
            .expect("retry control");
        (
            live.registry.handle(rendered.mount, control).unwrap(),
            binding,
        )
    };

    click_button(&mut runner, "Dismiss");
    runner.state_mut().take_workspace_events();
    {
        let live = current(&runner);
        let mut live = live.lock().unwrap();
        let run_fork = live.input.as_ref().unwrap().run_fork.as_ref().unwrap();
        assert!(!run_fork.admits(&stale_retry_binding));
        live.activate(runner.state_mut(), stale_retry_handle, Source::Pointer);
    }
    assert!(
        take_fork_events(&mut runner).is_empty(),
        "dismissed retry handle must not emit a Fork event"
    );

    // Late child announcement for the dismissed request must not steal focus.
    announce_child(&mut runner, "late-dismissed-child", &req_dismissed, "", 3);
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Run(RunId("run-parent".into())),
        "late child for dismissed request must not steal focus"
    );

    // Out-of-order peer child and peer failure while a new fork is pending.
    click_button(&mut runner, "Fork from turn 2");
    let forks = take_fork_events(&mut runner);
    assert_eq!(forks.len(), 1);
    let req_live = forks[0].3.clone().expect("live request id");

    announce_child(&mut runner, "peer-child", "peer-request", "", 4);
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Run(RunId("run-parent".into())),
        "unrelated child announcement must not steal focus"
    );
    runner.state_mut().apply_host_update(
        &HostUpdate::LaunchFailed {
            request: "peer-request".into(),
            error: "peer error".into(),
        },
        5,
    );
    runner.invalidate();
    runner.settle();
    assert!(
        !has_text(&runner, "Could not fork the run"),
        "unrelated LaunchFailed must not clobber live pending fork"
    );

    announce_child(&mut runner, "expected-child", &req_live, "", 6);
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Run(RunId("expected-child".into())),
        "matching child announcement follows the child when idle"
    );
}

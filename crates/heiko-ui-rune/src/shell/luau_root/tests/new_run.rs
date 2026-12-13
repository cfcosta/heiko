use heiko_agent::tool::RunId;
use heiko_ui_client::new_run::{Action, LaunchStatus};
use heiko_ui_plugin::{PluginInfo, ProjectId};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};

use super::*;
use crate::state::ShellAction;

const NEW_RUN_ROOT: &str = r#"
local ui = require("heiko").ui
local new_run = require("new-run")
return ui.root {
    id = "window",
    render = function(window, nav, body, children)
        if window.new_run then
            return new_run.render(window.new_run, window, nav, children)
        end
        return ui.stack({ body })
    end,
}
"#;

fn install_new_run_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), NEW_RUN_ROOT.into()),
                (
                    "new-run".into(),
                    include_str!(
                        "../../../../../../client/default/src/new-run.luau"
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

fn has_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.text.as_deref() == Some(needle)
                || el.label.as_deref() == Some(needle))
    })
}

fn client_control_id(runner: &RuneScreenRunner, key: &str) -> Option<String> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        return None;
    };
    let live = live.lock().unwrap();
    let rendered = live.rendered.as_ref()?;
    let local = LocalControl {
        entity: None,
        key: NodeKey(key.to_owned()),
    };
    let _handle = live.registry.handle(rendered.mount, &local)?;
    let control_key = live.registry.control_key(rendered.mount, &local)?;
    Some(control_id(&control_key))
}

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    let client_key = client_control_id(runner, key);
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.key.as_deref() == Some(key)
                || (client_key.is_some() && el.key == client_key))
    })
}

fn click_control(runner: &mut RuneScreenRunner, key: &str) {
    let client_key = client_control_id(runner, key)
        .unwrap_or_else(|| panic!("missing client control {key:?}"));
    runner.click(&client_key).unwrap();
}

fn seed_two_projects(state: &mut RuneShellState, offer_plan: bool) {
    let mut catalog = Catalog {
        projects: vec![
            Project {
                id: ProjectId("proj-a".into()),
                name: "Project A".into(),
                repos: Vec::new(),
                plugins: Default::default(),
                hidden: false,
            },
            Project {
                id: ProjectId("proj-b".into()),
                name: "Project B".into(),
                repos: Vec::new(),
                plugins: Default::default(),
                hidden: false,
            },
        ],
        ..Catalog::default()
    };
    if offer_plan {
        catalog.plugins.push(PluginInfo {
            name: "heiko-plan".into(),
            description: "Plan first".into(),
            reach: Default::default(),
            page: None,
            ..Default::default()
        });
    }
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    state.apply(ShellAction::SelectProject("proj-a".into()));
    state.navigate_workspace(Route::NewRun);
    state.take_workspace_events();
}

fn submit_prompt_and_take_launch(
    state: &mut RuneShellState,
    prompt: &str,
) -> (String, String, String) {
    state.set_composer_text(prompt);
    state.apply(ShellAction::SubmitPrompt);
    let events = state.take_workspace_events();
    let launched = events
        .into_iter()
        .find_map(|ev| match ev {
            WorkspaceEvent::NewRun {
                prompt,
                model,
                project,
                request: Some(request),
                ..
            } => Some((
                request,
                prompt,
                format!("{}@{}", model.model, project.0),
            )),
            _ => None,
        })
        .expect("expected WorkspaceEvent::NewRun with request id");
    launched
}

fn make_started_run(
    id: &str,
    project: &str,
    title: &str,
    request: Option<&str>,
) -> RunView {
    let mut run = RunView::new(RunId(id.into()), title, "coder", "gpt-6.2-sol");
    run.project = ProjectId(project.into());
    run.status = RunStatus::Running;
    run.fork_request = request.map(str::to_owned);
    run
}

#[test]
fn new_run_handles_two_launches_reversed_settlement_unknown_id_and_retry() {
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_new_run_root(&mut state);
    seed_two_projects(&mut state, false);

    // Submit two distinct launches in proj-a.
    let (req_a, prompt_a, meta_a) =
        submit_prompt_and_take_launch(&mut state, "First task A");
    let (req_b, prompt_b, meta_b) =
        submit_prompt_and_take_launch(&mut state, "Second task B");
    assert_ne!(req_a, req_b);
    assert_eq!(prompt_a, "First task A");
    assert_eq!(prompt_b, "Second task B");
    assert_eq!(meta_a, meta_b);

    let captured = crate::shell::luau_root::new_run::NewRun::capture(&state)
        .expect("new_run active");
    assert_eq!(captured.view.launches.len(), 2);
    assert_eq!(captured.view.launches[0].request, req_a);
    assert_eq!(captured.view.launches[0].status, LaunchStatus::Pending);
    assert_eq!(captured.view.launches[1].request, req_b);
    assert_eq!(captured.view.launches[1].status, LaunchStatus::Pending);

    // Unknown request IDs cannot settle or fail any visible launch row.
    state.apply_host_update(
        &HostUpdate::LaunchFailed {
            request: "req-unknown".into(),
            error: "bogus".into(),
        },
        2,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_started_run(
            "run-peer",
            "proj-a",
            "Peer run",
            Some("req-other-device"),
        ))),
        3,
    );
    let after_unknown =
        crate::shell::luau_root::new_run::NewRun::capture(&state)
            .expect("new_run still active");
    assert_eq!(after_unknown.view.launches.len(), 2);
    assert_eq!(after_unknown.view.launches[0].status, LaunchStatus::Pending);
    assert_eq!(after_unknown.view.launches[1].status, LaunchStatus::Pending);
    assert_eq!(state.with_workspace(|ws| ws.route().clone()), Route::NewRun);

    // Reversed order: fail launch B first, then succeed launch A while typing
    // a new draft so A's late answer never steals focus or clobbers the draft.
    state.apply_host_update(
        &HostUpdate::LaunchFailed {
            request: req_b.clone(),
            error: "offline".into(),
        },
        4,
    );
    state.set_composer_text("Unsent newer draft");
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_started_run(
            "run-a",
            "proj-a",
            "First task A",
            Some(&req_a),
        ))),
        5,
    );
    assert_eq!(state.with_workspace(|ws| ws.route().clone()), Route::NewRun);
    assert_eq!(state.composer_text(), "Unsent newer draft");
    state.take_workspace_events();

    // Launch A settled; only failed launch B remains.
    let captured_failed =
        crate::shell::luau_root::new_run::NewRun::capture(&state)
            .expect("new_run after A settled");
    assert_eq!(captured_failed.view.launches.len(), 1);
    assert_eq!(captured_failed.view.launches[0].request, req_b);
    assert_eq!(
        captured_failed.view.launches[0].status,
        LaunchStatus::Failed {
            reason: "offline".into(),
        }
    );

    // Retry failed launch B keeps exact request, prompt, model, and project.
    let retry_binding = captured_failed
        .view
        .bind(Action::RetryLaunch {
            request: req_b.clone(),
            revision: captured_failed.view.revision.clone(),
        })
        .expect("retry binding");
    captured_failed.apply(&mut state, &retry_binding);
    let retry_events = state.take_workspace_events();
    assert_eq!(retry_events.len(), 1);
    match &retry_events[0] {
        WorkspaceEvent::NewRun {
            request,
            prompt,
            project,
            ..
        } => {
            assert_eq!(request.as_deref(), Some(req_b.as_str()));
            assert_eq!(prompt, "Second task B");
            assert_eq!(project.0, "proj-a");
        }
        other => {
            panic!("expected WorkspaceEvent::NewRun on retry, got {other:?}")
        }
    }

    // Replaying the stale retry binding after B became Pending emits 0 events.
    let after_retry = crate::shell::luau_root::new_run::NewRun::capture(&state)
        .expect("new_run after retry");
    assert!(!after_retry.admits(&retry_binding));
    after_retry.apply(&mut state, &retry_binding);
    assert!(state.take_workspace_events().is_empty());
}

#[test]
fn new_run_edit_dismiss_and_project_switch_reject_stale_replay() {
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_new_run_root(&mut state);
    seed_two_projects(&mut state, false);

    let (req_1, _, _) =
        submit_prompt_and_take_launch(&mut state, "Failed prompt one");
    let (req_2, _, _) =
        submit_prompt_and_take_launch(&mut state, "Failed prompt two");
    state.apply_host_update(
        &HostUpdate::LaunchFailed {
            request: req_1.clone(),
            error: "rate limited".into(),
        },
        2,
    );
    state.apply_host_update(
        &HostUpdate::LaunchFailed {
            request: req_2.clone(),
            error: "timeout".into(),
        },
        3,
    );

    // Keep a newer draft in composer; EditLaunch appends failed prompt without
    // overwriting the newer draft.
    state.set_composer_text("Keep this draft");
    let cap_before_edit =
        crate::shell::luau_root::new_run::NewRun::capture(&state)
            .expect("new_run before edit");
    let edit_binding = cap_before_edit
        .view
        .bind(Action::EditLaunch {
            request: req_1.clone(),
            revision: cap_before_edit.view.revision.clone(),
        })
        .expect("edit binding");
    let dismiss_binding = cap_before_edit
        .view
        .bind(Action::DismissLaunch {
            request: req_2.clone(),
            revision: cap_before_edit.view.revision.clone(),
        })
        .expect("dismiss binding");
    cap_before_edit.apply(&mut state, &edit_binding);
    assert_eq!(
        state.composer_text(),
        "Keep this draft\n\nFailed prompt one"
    );

    // Capture fresh view for dismiss, then switch to proj-b and attempt to
    // replay the stale dismiss/retry bindings from proj-a.
    let cap_a = crate::shell::luau_root::new_run::NewRun::capture(&state)
        .expect("new_run in proj-a");
    let retry_a_binding = cap_a
        .view
        .bind(Action::RetryLaunch {
            request: req_2.clone(),
            revision: cap_a.view.revision.clone(),
        })
        .expect("retry binding in proj-a");
    let dismiss_a_binding = cap_a
        .view
        .bind(Action::DismissLaunch {
            request: req_2.clone(),
            revision: cap_a.view.revision.clone(),
        })
        .expect("dismiss binding in proj-a");

    state.apply(ShellAction::SelectProject("proj-b".into()));
    state.navigate_workspace(Route::NewRun);
    state.set_composer_text("Project B draft");
    state.take_workspace_events();

    let cap_b = crate::shell::luau_root::new_run::NewRun::capture(&state)
        .expect("new_run in proj-b");
    assert_eq!(cap_b.view.project, "proj-b");
    assert!(cap_b.view.launches.is_empty());
    assert!(!cap_b.admits(&retry_a_binding));
    assert!(!cap_b.admits(&dismiss_a_binding));
    assert!(!cap_b.admits(&dismiss_binding));

    // Applying stale bindings on proj-b emits zero events and preserves draft.
    cap_b.apply(&mut state, &retry_a_binding);
    assert!(state.take_workspace_events().is_empty());
    assert_eq!(state.composer_text(), "Project B draft");
    assert_eq!(state.with_workspace(|ws| ws.route().clone()), Route::NewRun);

    // Switching back to proj-a still has req_2; dismiss removes it cleanly.
    state.apply(ShellAction::SelectProject("proj-a".into()));
    state.navigate_workspace(Route::NewRun);
    let cap_a_again = crate::shell::luau_root::new_run::NewRun::capture(&state)
        .expect("new_run back in proj-a");
    let fresh_dismiss = cap_a_again
        .view
        .bind(Action::DismissLaunch {
            request: req_2.clone(),
            revision: cap_a_again.view.revision.clone(),
        })
        .expect("fresh dismiss binding");
    cap_a_again.apply(&mut state, &fresh_dismiss);
    let after_dismiss =
        crate::shell::luau_root::new_run::NewRun::capture(&state)
            .expect("new_run after dismiss");
    assert!(after_dismiss.view.launches.is_empty());
    assert!(!after_dismiss.admits(&fresh_dismiss));
}

#[test]
fn new_run_renders_at_desktop_and_phone_and_gates_plan_first_toggle() {
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_new_run_root(&mut state);
    seed_two_projects(&mut state, true);
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_started_run(
            "run-recent",
            "proj-a",
            "Recent task",
            None,
        ))),
        2,
    );
    state.navigate_workspace(Route::NewRun);

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    assert!(has_key(&runner, "luau-window-root"));
    assert!(!has_key(&runner, "legacy-root-body"));
    assert!(has_text(&runner, "What should this run do?"));
    assert!(has_key(&runner, "composer-input"));
    assert!(has_key(&runner, "new-run-plan-first"));
    assert!(has_text(&runner, "Plan first: Off"));
    assert!(has_key(&runner, "recent-run-run-recent"));

    // Toggle Plan First on -> prefixes composer with `/plan `.
    click_control(&mut runner, "new-run-plan-first");
    runner.settle();
    assert!(has_text(&runner, "Plan first: On"));
    assert_eq!(runner.state().composer_text(), "/plan ");

    // Phone width keeps controls mounted cleanly.
    runner.resize(430.0, 860.0);
    runner.settle();
    assert!(has_key(&runner, "composer-input"));
    assert!(has_key(&runner, "new-run-plan-first"));
    assert!(has_text(&runner, "Plan first: On"));

    // Toggle Plan First off -> strips `/plan ` prefix.
    click_control(&mut runner, "new-run-plan-first");
    runner.settle();
    assert!(has_text(&runner, "Plan first: Off"));
    assert_eq!(runner.state().composer_text(), "");

    // Clicking a recent run opens it.
    click_control(&mut runner, "recent-run-run-recent");
    runner.settle();
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Run(RunId("run-recent".into()))
    );
}

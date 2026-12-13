use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_ui_client::plan_screen::{APPROVAL_MESSAGE, Action};
use heiko_ui_plugin::PluginValue;
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{Item, PlanField, RunStatus, RunView},
    workspace::WorkspaceEvent,
};
use serde_json::json;

use super::*;

const PLAN_ROOT: &str = r#"
local ui = require("heiko").ui
local plan_screen = require("plan-screen")
return ui.root {
    id = "window",
    render = function(window, nav, body, children)
        if window.plan_screen then
            return plan_screen.render(window.plan_screen, window, nav, children)
        end
        return ui.stack({ body })
    end,
}
"#;

fn install_plan_screen_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), PLAN_ROOT.into()),
                (
                    "plan-screen".into(),
                    include_str!(
                        "../../../../../../client/default/src/plan-screen.luau"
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

fn make_plan_run(id: &str, title: &str, step_text: &str) -> RunView {
    let mut run = RunView::new(RunId(id.into()), title, "coder", "gpt-6.2-sol");
    run.status = RunStatus::Planning;
    run.turn = 2;
    run.plan.push(PlanField {
        name: "Goal".into(),
        value: title.into(),
        set_by: Some("coder".into()),
    });
    run.items.push(Item::Text(step_text.into()));
    run
}

fn with_plan_first(
    mut run: RunView,
    plan_state: &str,
    version: u64,
    text: &str,
    editing: bool,
) -> RunView {
    let approved = if plan_state == "approved" {
        json!(version)
    } else {
        serde_json::Value::Null
    };
    run.plugin_states.insert(
        "heiko-luau-plugins".into(),
        PluginValue::from_json(json!({
            "plugins": {
                "heiko-plan": {
                    "off": null,
                    "state": {
                        "editing": editing,
                        "plan": {
                            "state": plan_state,
                            "approved": approved,
                            "versions": [
                                {
                                    "n": version,
                                    "by": "agent",
                                    "text": text,
                                }
                            ]
                        }
                    },
                    "view": {}
                }
            }
        })),
    );
    run
}

#[test]
fn plan_screen_approves_normal_plan_once_and_navigates_back() {
    let run_id = RunId("retry-after".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_plan_screen_root(&mut state);
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_plan_run(
            "retry-after",
            "Honor retry-after",
            "1. Parse Retry-After header.",
        ))),
        1,
    );
    state.navigate_workspace(Route::Plan(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    assert!(has_key(&runner, "luau-window-root"));
    assert!(!has_key(&runner, "legacy-root-body"));
    assert!(has_text(&runner, "Honor retry-after"));
    assert!(has_text(&runner, "1. Parse Retry-After header."));
    assert!(has_key(&runner, "plan-approve-btn"));
    assert!(has_key(&runner, "plan-back-run-btn"));
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Approving emits exactly one Say event with the exact host-owned message.
    click_control(&mut runner, "plan-approve-btn");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(
        events.len(),
        1,
        "expected exactly one Say event: {events:?}"
    );
    match &events[0] {
        WorkspaceEvent::Say {
            run,
            text,
            images,
            request,
            class_a,
            ..
        } => {
            assert_eq!(run, &run_id);
            assert_eq!(text, APPROVAL_MESSAGE);
            assert!(images.is_empty());
            assert!(request.is_none());
            assert!(class_a.is_none());
        }
        other => panic!("expected WorkspaceEvent::Say, got {other:?}"),
    }

    // After approval, Approve disappears and redraws/shortcuts emit 0 events.
    runner.settle();
    assert!(!has_key(&runner, "plan-approve-btn"));
    runner.resize(430.0, 860.0);
    runner.settle();
    assert!(!has_key(&runner, "plan-approve-btn"));
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Back to run returns to Route::Run(run_id).
    click_control(&mut runner, "plan-back-run-btn");
    runner.settle();
    let route = runner.state().with_workspace(|ws| ws.route().clone());
    assert_eq!(route, Route::Run(run_id));
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn plan_screen_approves_plan_first_with_exact_version_and_hides_when_denied() {
    let run_id = RunId("retry-after".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_plan_screen_root(&mut state);
    let run = with_plan_first(
        make_plan_run(
            "retry-after",
            "Honor retry-after",
            "1. Parse Retry-After header.",
        ),
        "proposed",
        2,
        "1. Parse seconds and HTTP date.",
        false,
    );
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.navigate_workspace(Route::Plan(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    assert!(has_key(&runner, "plan-approve-btn"));
    assert!(has_text(&runner, "Approve v2"));

    click_control(&mut runner, "plan-approve-btn");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(
        events.len(),
        1,
        "expected exactly one PluginAct event: {events:?}"
    );
    match &events[0] {
        WorkspaceEvent::PluginAct { plugin, action, .. } => {
            assert_eq!(plugin, "heiko-luau-plugins");
            assert_eq!(action["act"], "action");
            assert_eq!(action["plugin"], "heiko-plan");
            assert_eq!(action["action"], "approve");
            assert_eq!(action["args"]["version"], 2);
            assert_eq!(action["run"], "retry-after");
        }
        other => panic!("expected WorkspaceEvent::PluginAct, got {other:?}"),
    }

    // Once approved or drafting or editing, Approve is hidden.
    runner.settle();
    assert!(!has_key(&runner, "plan-approve-btn"));

    let editing_run = with_plan_first(
        make_plan_run(
            "retry-after",
            "Honor retry-after",
            "1. Parse Retry-After header.",
        ),
        "proposed",
        3,
        "1. Draft in editor.",
        true,
    );
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(editing_run)), 2);
    runner.settle();
    assert!(!has_key(&runner, "plan-approve-btn"));

    let approved_run = with_plan_first(
        make_plan_run(
            "retry-after",
            "Honor retry-after",
            "1. Parse Retry-After header.",
        ),
        "approved",
        3,
        "1. Approved plan.",
        false,
    );
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(approved_run)), 3);
    runner.settle();
    assert!(!has_key(&runner, "plan-approve-btn"));
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn plan_screen_refuses_stale_plan_run_switch_and_double_send() {
    let run_a = RunId("run-a".into());
    let run_b = RunId("run-b".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_plan_screen_root(&mut state);
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_plan_run(
            "run-a",
            "Run A",
            "Step A v1",
        ))),
        1,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_plan_run(
            "run-b",
            "Run B",
            "Step B v1",
        ))),
        2,
    );
    state.navigate_workspace(Route::Plan(run_a.clone()));

    let mut approved = BTreeSet::new();
    let captured_v1 =
        crate::shell::luau_root::plan_screen::PlanScreen::capture(
            &state, &approved,
        )
        .expect("plan screen on run-a");
    let binding_v1 = captured_v1
        .view
        .bind(Action::Approve {
            run: "run-a".into(),
            plan_version: captured_v1.view.plan_version.clone(),
        })
        .expect("binding v1");
    assert!(captured_v1.admits(&binding_v1));

    // Replacing the plan on run-a rejects binding_v1.
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_plan_run(
            "run-a",
            "Run A",
            "Step A v2 (replaced)",
        ))),
        3,
    );
    let captured_v2 =
        crate::shell::luau_root::plan_screen::PlanScreen::capture(
            &state, &approved,
        )
        .expect("plan screen on run-a v2");
    assert_ne!(captured_v1.view.plan_version, captured_v2.view.plan_version);
    assert!(!captured_v2.admits(&binding_v1));

    // Switching to run-b rejects run-a's binding.
    state.navigate_workspace(Route::Plan(run_b.clone()));
    let captured_b = crate::shell::luau_root::plan_screen::PlanScreen::capture(
        &state, &approved,
    )
    .expect("plan screen on run-b");
    assert!(!captured_b.admits(&binding_v1));

    // Applying a valid binding on run-b once emits 1 event; a second apply on
    // the same (run, plan_version) emits 0 events.
    let binding_b = captured_b
        .view
        .bind(Action::Approve {
            run: "run-b".into(),
            plan_version: captured_b.view.plan_version.clone(),
        })
        .expect("binding run-b");
    captured_b.apply(&mut state, &binding_b, &mut approved);
    assert_eq!(state.take_workspace_events().len(), 1);

    let captured_b_after =
        crate::shell::luau_root::plan_screen::PlanScreen::capture(
            &state, &approved,
        )
        .expect("plan screen on run-b after approval");
    assert!(captured_b_after.view.approval.is_none());
    assert!(!captured_b_after.admits(&binding_b));
    assert!(state.take_workspace_events().is_empty());
}

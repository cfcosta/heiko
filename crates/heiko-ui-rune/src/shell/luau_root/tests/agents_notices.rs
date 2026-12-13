use heiko_ui_client::agents_notices::{
    Action,
    NoticeKind,
    Surface,
    answer_draft_key,
    answer_input_id,
};
use heiko_ui_plugin::{PluginValue, ProjectId};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;

const NOTICES_ROOT: &str = r#"
local ui = require("heiko").ui
local agents_notices = require("agents-notices")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.agents_notices then
        return agents_notices.render(window.agents_notices, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const SECRET_CANARY: &str = "SUPER_SECRET_NOTICE_TOKEN_361";

fn agents_route() -> Route {
    Route::Plugin {
        plugin: "heiko-agents".into(),
        page: "agents".into(),
        params: Default::default(),
    }
}

fn inbox_route() -> Route {
    Route::Inbox {
        done: false,
        item: None,
    }
}

fn install_notices_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), NOTICES_ROOT.into()),
                (
                    "agents-notices".into(),
                    include_str!(
                        "../../../../../../client/default/src/agents-notices.luau"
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

fn notice_json(
    id: &str,
    at: i64,
    text: &str,
    choices: Option<Vec<&str>>,
) -> Value {
    json!({
        "id": id,
        "at": at,
        "text": text,
        "choices": choices,
    })
}

fn agent_json(name: &str, notices: Vec<Value>) -> Value {
    json!({
        "name": name,
        "purpose": format!("Agent {name}"),
        "status": { "state": "waiting" },
        "triggers": [],
        "versions": [],
        "used_today": 0,
        "cap_today": 1_000_000,
        "queued": 0,
        "last": null,
        "model": "gpt-6-luna",
        "effort": "low",
        "chat": format!("run-{name}"),
        "secrets": [
            { "name": "API_KEY", "set": true, "value": SECRET_CANARY }
        ],
        "sandbox": null,
        "notices": notices,
        "scheduled": []
    })
}

fn make_catalog(agents: Vec<Value>) -> Catalog {
    let mut catalog = Catalog {
        projects: vec![Project::new("home", "Home", [])],
        ..Catalog::default()
    };
    catalog.plugin_data.insert(
        "heiko-agents".into(),
        PluginValue::from_json(json!({ "agents": agents })),
    );
    catalog
}

fn control_handle(live: &Mutex<Live>, key: &str) -> Handle {
    let live = live.lock().unwrap();
    let current = live.rendered.as_ref().unwrap();
    live.registry
        .handle(
            current.mount,
            &heiko_ui_client::binding::LocalControl {
                key: NodeKey(key.to_owned()),
                entity: None,
            },
        )
        .unwrap_or_else(|| panic!("missing agents notices control {key:?}"))
}

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    runner
        .elements()
        .into_iter()
        .any(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn has_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner
        .elements()
        .into_iter()
        .any(|el| !el.exiting && el.text.as_deref() == Some(needle))
}

fn type_into(runner: &mut RuneScreenRunner, key: &str, suffix: &str) {
    runner.click(key).unwrap();
    for ch in suffix.chars() {
        runner.send_key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
    }
    runner.settle();
}

fn setup_runner(
    width: f32,
    catalog: Catalog,
    route: Route,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = RuneShellState::new_workspace(width);
    state.window_size = (width, 900.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    state.select_workspace_project(&ProjectId::from("home"));
    state.navigate_workspace(route);
    state.take_workspace_events();
    install_notices_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("agents notices root should be installed")
    };
    let live = Arc::clone(live);
    (runner, live)
}

#[test]
fn client_agents_notices_answer_dismiss_reject_draft_and_converge_across_surfaces()
 {
    for width in [1440.0_f32, 390.0_f32] {
        // Seed two identical questions on different agents + a note.
        let initial_agents = vec![
            agent_json(
                "alpha",
                vec![notice_json(
                    "q-1",
                    1_700_000_001,
                    "Deploy to production now?",
                    Some(vec!["Yes", "Wait"]),
                )],
            ),
            agent_json(
                "beta",
                vec![notice_json(
                    "q-1",
                    1_700_000_002,
                    "Deploy to production now?",
                    Some(vec![]),
                )],
            ),
            agent_json(
                "gamma",
                vec![notice_json(
                    "n-1",
                    1_700_000_003,
                    "Nightly build completed.",
                    None,
                )],
            ),
        ];

        let (mut runner, live) =
            setup_runner(width, make_catalog(initial_agents), agents_route());

        assert!(runner.overflow_boxes().is_empty(), "width={width}");
        assert!(has_key(&runner, "luau-window-root"));
        assert!(!has_key(&runner, "legacy-root-body"));
        match runner.root() {
            Choice::Installed(id) => {
                assert_eq!(id.package.as_str(), "heiko-default-root");
                assert_eq!(id.contribution.as_str(), "window");
            }
            Choice::Bundled => panic!("expected installed default root"),
        }

        let captured =
            crate::shell::luau_root::agents_notices::AgentsNotices::capture(
                runner.state(),
            )
            .expect("agents notices projection");
        assert_eq!(captured.view.surface, Surface::Overview);
        assert_eq!(captured.view.waiting_count, 3);
        assert_eq!(captured.view.notices.len(), 3);
        assert_eq!(captured.view.notices[0].kind, NoticeKind::Choices);
        assert_eq!(captured.view.notices[1].kind, NoticeKind::FreeText);
        assert_eq!(captured.view.notices[2].kind, NoticeKind::Note);

        // Secret canary must never leak.
        assert!(
            !serde_json::to_string(&captured.view)
                .unwrap()
                .contains(SECRET_CANARY)
        );
        assert!(
            !runner
                .accessibility_json()
                .to_string()
                .contains(SECRET_CANARY)
        );

        // 1. Answer alpha's choices question -> exact PluginAct with request ID.
        let yes_handle =
            control_handle(&live, "agent-notice-choice-alpha-q-1-Yes");
        live.lock().unwrap().press(runner.state_mut(), yes_handle);
        let events = runner.state_mut().take_workspace_events();
        assert_eq!(events.len(), 1);
        let alpha_request = match &events[0] {
            WorkspaceEvent::PluginAct {
                plugin,
                action,
                request,
                ..
            } => {
                assert_eq!(plugin, "heiko-agents");
                assert_eq!(
                    action,
                    &json!({
                        "act": "answer",
                        "agent": "alpha",
                        "notice": "q-1",
                        "answer": "Yes",
                    })
                );
                request.clone().expect("tracked request id")
            }
            other => panic!("expected PluginAct, got {other:?}"),
        };

        // Waiting count stays at provider's 3 until provider Overview updates.
        let while_pending =
            crate::shell::luau_root::agents_notices::AgentsNotices::capture(
                runner.state(),
            )
            .unwrap();
        assert_eq!(while_pending.view.waiting_count, 3);
        assert!(while_pending.view.notices[0].pending);

        // Pressing the same handle again while pending emits nothing.
        live.lock().unwrap().press(runner.state_mut(), yes_handle);
        assert!(runner.state_mut().take_workspace_events().is_empty());

        // 2. Dismiss gamma's note -> exact Dismiss PluginAct with request ID.
        let dismiss_handle =
            control_handle(&live, "agent-notice-dismiss-gamma-n-1");
        live.lock()
            .unwrap()
            .press(runner.state_mut(), dismiss_handle);
        let dismiss_events = runner.state_mut().take_workspace_events();
        assert_eq!(dismiss_events.len(), 1);
        let gamma_request = match &dismiss_events[0] {
            WorkspaceEvent::PluginAct {
                plugin,
                action,
                request,
                ..
            } => {
                assert_eq!(plugin, "heiko-agents");
                assert_eq!(
                    action,
                    &json!({
                        "act": "dismiss",
                        "agent": "gamma",
                        "notice": "n-1",
                    })
                );
                request.clone().expect("tracked request id")
            }
            other => panic!("expected Dismiss PluginAct, got {other:?}"),
        };

        // 3. Type draft for beta's free-text question, submit, then reject -> draft retained.
        let beta_input = answer_input_id("beta", "q-1");
        type_into(&mut runner, &beta_input, "Wait for canary");
        let answer_handle =
            control_handle(&live, "agent-notice-answer-beta-q-1");
        live.lock()
            .unwrap()
            .press(runner.state_mut(), answer_handle);
        let beta_events = runner.state_mut().take_workspace_events();
        assert_eq!(beta_events.len(), 1);
        let beta_request = match &beta_events[0] {
            WorkspaceEvent::PluginAct {
                plugin,
                action,
                request,
                ..
            } => {
                assert_eq!(plugin, "heiko-agents");
                assert_eq!(
                    action,
                    &json!({
                        "act": "answer",
                        "agent": "beta",
                        "notice": "q-1",
                        "answer": "Wait for canary",
                    })
                );
                request.clone().expect("tracked request id")
            }
            other => panic!("expected Answer PluginAct, got {other:?}"),
        };

        // Reject beta's answer.
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: "heiko-agents".into(),
                request: beta_request,
                error: Some("Agent busy, try again".into()),
            },
            2,
        );
        runner.invalidate();
        runner.settle();

        let after_reject =
            crate::shell::luau_root::agents_notices::AgentsNotices::capture(
                runner.state(),
            )
            .unwrap();
        let beta_row = after_reject
            .view
            .notices
            .iter()
            .find(|r| r.agent == "beta" && r.notice_id == "q-1")
            .unwrap();
        assert!(!beta_row.pending);
        assert_eq!(beta_row.draft, "Wait for canary");
        assert_eq!(beta_row.error.as_deref(), Some("Agent busy, try again"));
        assert!(has_text(&runner, "Agent busy, try again"));
        assert_eq!(
            runner
                .state()
                .local_plugin_ui
                .get("heiko-agents")
                .and_then(|m| m.get(&answer_draft_key("beta", "q-1")))
                .and_then(Value::as_str),
            Some("Wait for canary")
        );

        // 4. Complete alpha and gamma + publish updated provider Overview -> Overview & Inbox converge.
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: "heiko-agents".into(),
                request: alpha_request.clone(),
                error: None,
            },
            3,
        );
        // Duplicate completion for alpha is a safe no-op.
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: "heiko-agents".into(),
                request: alpha_request,
                error: None,
            },
            4,
        );
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: "heiko-agents".into(),
                request: gamma_request,
                error: None,
            },
            5,
        );
        runner.state_mut().apply_host_update(
            &HostUpdate::Catalog(Box::new(make_catalog(vec![
                agent_json("alpha", vec![]),
                agent_json(
                    "beta",
                    vec![notice_json(
                        "q-1",
                        1_700_000_002,
                        "Deploy to production now?",
                        Some(vec![]),
                    )],
                ),
                agent_json("gamma", vec![]),
            ]))),
            6,
        );
        runner.invalidate();
        runner.settle();

        let overview_converged =
            crate::shell::luau_root::agents_notices::AgentsNotices::capture(
                runner.state(),
            )
            .unwrap();
        assert_eq!(overview_converged.view.waiting_count, 1);
        assert_eq!(overview_converged.view.notices.len(), 1);
        assert_eq!(overview_converged.view.notices[0].agent, "beta");
        assert_eq!(overview_converged.view.notices[0].draft, "Wait for canary");

        // Switch to Inbox -> exact same convergence (waiting_count == 1, beta's draft intact).
        runner.state_mut().navigate_workspace(inbox_route());
        runner.invalidate();
        runner.settle();
        let inbox_converged =
            crate::shell::luau_root::agents_notices::AgentsNotices::capture(
                runner.state(),
            )
            .unwrap();
        assert_eq!(inbox_converged.view.surface, Surface::Inbox);
        assert_eq!(inbox_converged.view.waiting_count, 1);
        assert_eq!(inbox_converged.view.notices.len(), 1);
        assert_eq!(inbox_converged.view.notices[0].agent, "beta");
        assert_eq!(inbox_converged.view.notices[0].draft, "Wait for canary");
    }
}

#[test]
fn client_agents_notices_remote_resolution_and_reorder_preserve_identity_and_draft()
 {
    let initial_agents = vec![
        agent_json(
            "alpha",
            vec![notice_json(
                "q-shared",
                1_700_000_001,
                "Ship release?",
                Some(vec![]),
            )],
        ),
        agent_json(
            "beta",
            vec![notice_json(
                "q-shared",
                1_700_000_002,
                "Ship release?",
                Some(vec![]),
            )],
        ),
    ];

    let (mut runner, live) =
        setup_runner(1440.0, make_catalog(initial_agents), agents_route());

    // Edit beta's free-text draft while alpha is index 0 and beta is index 1.
    let beta_input = answer_input_id("beta", "q-shared");
    type_into(&mut runner, &beta_input, "Beta-only answer");

    // Reorder notices (beta -> index 0, alpha -> index 1) while editing.
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(make_catalog(vec![
            agent_json(
                "beta",
                vec![notice_json(
                    "q-shared",
                    1_700_000_002,
                    "Ship release?",
                    Some(vec![]),
                )],
            ),
            agent_json(
                "alpha",
                vec![notice_json(
                    "q-shared",
                    1_700_000_001,
                    "Ship release?",
                    Some(vec![]),
                )],
            ),
        ]))),
        2,
    );
    runner.invalidate();
    runner.settle();

    // Draft stayed strictly on (beta, q-shared), never bled into alpha.
    let after_reorder =
        crate::shell::luau_root::agents_notices::AgentsNotices::capture(
            runner.state(),
        )
        .unwrap();
    assert_eq!(after_reorder.view.notices[0].agent, "beta");
    assert_eq!(after_reorder.view.notices[0].draft, "Beta-only answer");
    assert_eq!(after_reorder.view.notices[1].agent, "alpha");
    assert_eq!(after_reorder.view.notices[1].draft, "");

    // Capture beta's Answer handle, then remotely resolve beta on another client before click lands.
    let stale_beta_answer =
        control_handle(&live, "agent-notice-answer-beta-q-shared");
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(make_catalog(vec![
            agent_json("beta", vec![]),
            agent_json(
                "alpha",
                vec![notice_json(
                    "q-shared",
                    1_700_000_001,
                    "Ship release?",
                    Some(vec![]),
                )],
            ),
        ]))),
        3,
    );
    runner.state_mut().take_workspace_events();

    // Pressing the stale handle MUST refuse (no cross-notice answer to alpha!).
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_beta_answer);
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Direct SetDraft for beta is also refused now that beta's notice is gone.
    let current =
        crate::shell::luau_root::agents_notices::AgentsNotices::capture(
            runner.state(),
        )
        .unwrap();
    assert_eq!(current.view.waiting_count, 1);
    assert!(
        current
            .view
            .bind(Action::SetDraft {
                agent: "beta".into(),
                notice_id: "q-shared".into(),
                text: "too late".into(),
            })
            .is_none()
    );
}

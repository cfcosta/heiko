use heiko_agent::tool::RunId;
use heiko_ui_client::agent_panel::{Action, StatusKind, VersionState};
use heiko_ui_plugin::{PluginValue, ProjectId};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
    view::{Item, RunStatus, RunView},
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;

const PANEL_ROOT: &str = r#"
local ui = require("heiko").ui
local agent_panel = require("agent-panel")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.agent_panel then
        return agent_panel.render(window.agent_panel, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const DIAGNOSTIC_CANARY: &str = "PRIVATE_DIAGNOSTIC_CANARY_362";
const SECRET_CANARY: &str = "PRIVATE_SECRET_CANARY_362";
const ACTOR_CANARY: &str = "PRIVATE_ACTOR_PTR_362";

fn install_panel_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), PANEL_ROOT.into()),
                (
                    "agent-panel".into(),
                    include_str!(
                        "../../../../../../client/default/src/agent-panel.luau"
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

fn long_event_message() -> String {
    let long_payload = format!(
        r#"{{"number":412,"title":"Very long pull request title that wraps inside a narrow phone viewport without overflowing horizontally","body":"{}"}}"#,
        "abcdefghij".repeat(40),
    );
    format!(
        "[events · 2 · 14:27:03–14:27:31]\n\
         - evening · schedule · evening:1791900000 · 14:27:03\n  {{\"due\":1791900000}}\n\
         - triage · command · cmd:9f2c · 14:27:31\n  {long_payload}"
    )
}

fn agent_json(
    name: &str,
    chat: Option<&str>,
    status: Value,
    used_today: u64,
    cap_today: u64,
    sandbox: Option<&str>,
) -> Value {
    json!({
        "name": name,
        "purpose": format!("Watch PRs for {name}"),
        "status": status,
        "triggers": [],
        "versions": [
            {
                "commit": "a1b2c3d4e5f67890",
                "summary": "Live version newest",
                "tests": [
                    { "name": "t1", "passed": true },
                    { "name": "t2", "passed": true }
                ],
                "live": true,
                "error": null
            },
            {
                "commit": "deadbeef12345678",
                "summary": "Failed draft",
                "tests": [
                    { "name": "t1", "passed": true },
                    { "name": "t2", "passed": false }
                ],
                "live": false,
                "error": format!("syntax error\n{DIAGNOSTIC_CANARY}")
            },
            {
                "commit": "0011223344556677",
                "summary": "Earlier baseline",
                "tests": [
                    { "name": "t1", "passed": true }
                ],
                "live": false,
                "error": null
            }
        ],
        "used_today": used_today,
        "cap_today": cap_today,
        "queued": 2,
        "last": null,
        "model": "gpt-6-luna",
        "effort": "low",
        "chat": chat,
        "secrets": [
            { "name": "GITHUB_TOKEN", "set": true, "value": SECRET_CANARY }
        ],
        "actor": { "mailbox": ACTOR_CANARY },
        "sandbox": sandbox,
        "notices": [
            { "id": "q-1", "at": 1_700_000_000, "text": "Approve?", "choices": ["Yes"] }
        ],
        "scheduled": []
    })
}

fn make_catalog(agents: Vec<Value>, project_agent: Option<&str>) -> Catalog {
    let mut agent_project = Project::new("proj-agent", "pr-triage", []);
    if let Some(name) = project_agent {
        agent_project.plugins.insert(
            "heiko-agents".into(),
            PluginValue::from_json(json!({ "agent": name })),
        );
    }
    let ordinary_project = Project::new("proj-home", "Home", []);
    let mut catalog = Catalog {
        projects: vec![agent_project, ordinary_project],
        ..Catalog::default()
    };
    catalog.plugin_data.insert(
        "heiko-agents".into(),
        PluginValue::from_json(json!({ "agents": agents })),
    );
    catalog
}

fn make_run(id: &str, project: &str, items: Vec<Item>) -> RunView {
    let mut run = RunView::new(
        RunId(id.into()),
        format!("Run {id}"),
        "coder",
        "gpt-6-luna",
    );
    run.project = ProjectId::from(project);
    run.status = RunStatus::Running;
    run.items = items;
    run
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
        .unwrap_or_else(|| panic!("missing agent panel control {key:?}"))
}

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    runner
        .elements()
        .into_iter()
        .any(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn setup_runner(
    width: f32,
    catalog: Catalog,
    runs: Vec<RunView>,
    active_run: &str,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = RuneShellState::new_workspace(width);
    state.window_size = (width, 900.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    for (idx, run) in runs.into_iter().enumerate() {
        state
            .apply_host_update(&HostUpdate::Run(Box::new(run)), idx as u64 + 2);
    }
    state.navigate_workspace(Route::Run(RunId(active_run.into())));
    state.take_workspace_events();
    install_panel_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("agent panel root should be installed")
    };
    let live = Arc::clone(live);
    (runner, live)
}

#[test]
fn client_agent_panel_banner_inspector_events_versions_and_actions_desktop_and_phone()
 {
    for width in [1440.0_f32, 390.0_f32] {
        let sandbox = format!("Sandbox disabled.\n{DIAGNOSTIC_CANARY}");
        let catalog = make_catalog(
            vec![agent_json(
                "pr-triage",
                Some("run-agent-1"),
                json!({ "state": "working" }),
                400_000,
                1_000_000,
                Some(&sandbox),
            )],
            Some("pr-triage"),
        );
        let runs = vec![make_run(
            "run-agent-1",
            "proj-agent",
            vec![
                Item::User("Ordinary chat message".into()),
                Item::User(long_event_message()),
            ],
        )];

        let (mut runner, live) =
            setup_runner(width, catalog, runs, "run-agent-1");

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
            crate::shell::luau_root::agent_panel::AgentPanel::capture(
                runner.state(),
            )
            .expect("agent panel projection");
        assert_eq!(captured.view.agent, "pr-triage");
        assert_eq!(captured.view.run_id, "run-agent-1");
        assert_eq!(captured.view.status, StatusKind::Working);
        assert_eq!(captured.view.allowance_percent, "40%");
        assert_eq!(captured.view.allowance_lit, 10);
        assert_eq!(captured.view.allowance_total, 25);
        assert!(captured.view.can_pause);
        assert!(!captured.view.can_resume);
        assert!(!captured.view.can_allow_more);
        assert!(captured.view.has_wakes_slot);
        assert!(captured.view.has_keys_slot);

        // Version order preserved: Live, Failed, Earlier.
        assert_eq!(captured.view.versions.len(), 3);
        assert_eq!(captured.view.versions[0].state, VersionState::Live);
        assert_eq!(captured.view.versions[0].commit_short, "a1b2c3d4");
        assert_eq!(captured.view.versions[0].passed_tests, 2);
        assert_eq!(captured.view.versions[0].total_tests, 2);
        assert_eq!(captured.view.versions[1].state, VersionState::Failed);
        assert_eq!(captured.view.versions[1].passed_tests, 1);
        assert_eq!(captured.view.versions[1].total_tests, 2);
        assert_eq!(captured.view.versions[2].state, VersionState::Earlier);

        // Only the [events · ...] message is parsed into latest_events.
        assert_eq!(captured.view.latest_events.len(), 1);
        assert_eq!(captured.view.latest_events[0].count, 2);
        assert_eq!(captured.view.latest_events[0].events.len(), 2);
        assert!(
            captured.view.latest_events[0].events[1].data_preview.len()
                <= heiko_ui_client::agent_panel::MAX_DATA_PREVIEW_BYTES + 4
        );

        // Private diagnostics, secrets, and actor objects must never leak.
        let serialized = serde_json::to_string(&captured.view).unwrap();
        let a11y = runner.accessibility_json().to_string();
        for canary in [DIAGNOSTIC_CANARY, SECRET_CANARY, ACTOR_CANARY] {
            assert!(!serialized.contains(canary), "leaked {canary} in view");
            assert!(!a11y.contains(canary), "leaked {canary} in a11y");
        }
        assert_eq!(
            captured.view.sandbox_warning.as_deref(),
            Some("Sandbox disabled.")
        );

        // 1. Pause emits exact Pause PluginAct.
        let pause_handle = control_handle(&live, "agent-panel-pause-pr-triage");
        live.lock().unwrap().press(runner.state_mut(), pause_handle);
        let pause_events = runner.state_mut().take_workspace_events();
        assert_eq!(pause_events.len(), 1);
        match &pause_events[0] {
            WorkspaceEvent::PluginAct { plugin, action, .. } => {
                assert_eq!(plugin, "heiko-agents");
                assert_eq!(
                    action,
                    &json!({ "act": "pause", "agent": "pr-triage" })
                );
            }
            other => panic!("expected Pause PluginAct, got {other:?}"),
        }

        // 2. Switch status to Paused -> Resume emits exact Resume PluginAct.
        runner.state_mut().apply_host_update(
            &HostUpdate::Catalog(Box::new(make_catalog(
                vec![agent_json(
                    "pr-triage",
                    Some("run-agent-1"),
                    json!({ "state": "paused" }),
                    400_000,
                    1_000_000,
                    None,
                )],
                Some("pr-triage"),
            ))),
            10,
        );
        runner.invalidate();
        runner.settle();
        let resume_handle =
            control_handle(&live, "agent-panel-resume-pr-triage");
        live.lock()
            .unwrap()
            .press(runner.state_mut(), resume_handle);
        let resume_events = runner.state_mut().take_workspace_events();
        assert_eq!(resume_events.len(), 1);
        match &resume_events[0] {
            WorkspaceEvent::PluginAct { plugin, action, .. } => {
                assert_eq!(plugin, "heiko-agents");
                assert_eq!(
                    action,
                    &json!({ "act": "resume", "agent": "pr-triage" })
                );
            }
            other => panic!("expected Resume PluginAct, got {other:?}"),
        }

        // 3. Switch status to AtCap -> AllowMore emits exact AllowMore PluginAct.
        runner.state_mut().apply_host_update(
            &HostUpdate::Catalog(Box::new(make_catalog(
                vec![agent_json(
                    "pr-triage",
                    Some("run-agent-1"),
                    json!({ "state": "at_cap" }),
                    1_000_000,
                    1_000_000,
                    None,
                )],
                Some("pr-triage"),
            ))),
            11,
        );
        runner.invalidate();
        runner.settle();
        assert!(runner.overflow_boxes().is_empty(), "width={width}");
        let allow_handle =
            control_handle(&live, "agent-panel-allow-more-pr-triage");
        live.lock().unwrap().press(runner.state_mut(), allow_handle);
        let allow_events = runner.state_mut().take_workspace_events();
        assert_eq!(allow_events.len(), 1);
        match &allow_events[0] {
            WorkspaceEvent::PluginAct { plugin, action, .. } => {
                assert_eq!(plugin, "heiko-agents");
                assert_eq!(
                    action,
                    &json!({ "act": "allow_more", "agent": "pr-triage" })
                );
            }
            other => panic!("expected AllowMore PluginAct, got {other:?}"),
        }

        // 4. On phone, pressing OpenDetails opens the inspector drawer.
        if width < 720.0 {
            assert!(!runner.state().overlay.is_inspector());
            let details_handle =
                control_handle(&live, "agent-panel-open-details");
            live.lock()
                .unwrap()
                .press(runner.state_mut(), details_handle);
            assert!(runner.state().overlay.is_inspector());
        }
    }
}

#[test]
fn client_agent_panel_absent_for_ordinary_runs_and_side_chats() {
    let catalog = make_catalog(
        vec![agent_json(
            "pr-triage",
            Some("run-agent-1"),
            json!({ "state": "waiting" }),
            100_000,
            1_000_000,
            None,
        )],
        Some("pr-triage"),
    );
    let runs = vec![
        make_run("run-ordinary", "proj-home", vec![]),
        make_run("run-side-chat", "proj-agent", vec![]),
    ];

    let (mut runner, _) = setup_runner(1440.0, catalog, runs, "run-ordinary");
    assert!(
        crate::shell::luau_root::agent_panel::AgentPanel::capture(
            runner.state()
        )
        .is_none(),
        "ordinary non-agent run must not have an agent panel"
    );

    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-side-chat".into())));
    runner.invalidate();
    runner.settle();
    assert!(
        crate::shell::luau_root::agent_panel::AgentPanel::capture(
            runner.state()
        )
        .is_none(),
        "side chat in agent project must not have an agent panel"
    );
}

#[test]
fn client_agent_panel_rejects_revoked_agent_replaced_run_and_stale_allow_more()
{
    let broken_err =
        format!("src/agent.luau: syntax error\n{DIAGNOSTIC_CANARY}");
    let catalog = make_catalog(
        vec![agent_json(
            "pr-triage",
            Some("run-agent-1"),
            json!({ "state": "at_cap" }),
            1_000_000,
            1_000_000,
            None,
        )],
        Some("pr-triage"),
    );
    let runs = vec![
        make_run("run-agent-1", "proj-agent", vec![]),
        make_run("run-agent-2", "proj-agent", vec![]),
    ];

    let (mut runner, live) = setup_runner(1440.0, catalog, runs, "run-agent-1");

    // Capture AllowMore handle while AtCap.
    let stale_allow_more =
        control_handle(&live, "agent-panel-allow-more-pr-triage");

    // 1. Replace active run with run-agent-2 -> replaying old AllowMore emits nothing.
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-agent-2".into())));
    runner.state_mut().take_workspace_events();
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_allow_more);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "replaying old AllowMore after run replacement must emit nothing"
    );

    // Navigate back to run-agent-1, but switch status to Broken with canary trailer.
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-agent-1".into())));
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(make_catalog(
            vec![agent_json(
                "pr-triage",
                Some("run-agent-1"),
                json!({ "state": "broken", "error": broken_err }),
                1_000_000,
                1_000_000,
                None,
            )],
            Some("pr-triage"),
        ))),
        20,
    );
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();

    let broken_view =
        crate::shell::luau_root::agent_panel::AgentPanel::capture(
            runner.state(),
        )
        .expect("broken agent panel");
    assert_eq!(
        broken_view.view.broken_error.as_deref(),
        Some("src/agent.luau: syntax error")
    );
    assert!(
        !serde_json::to_string(&broken_view.view)
            .unwrap()
            .contains(DIAGNOSTIC_CANARY)
    );
    assert!(
        !runner
            .accessibility_json()
            .to_string()
            .contains(DIAGNOSTIC_CANARY)
    );

    // Cross-agent action is rejected by bind.
    assert!(
        broken_view
            .view
            .bind(Action::Pause {
                agent: "other-agent".into(),
            })
            .is_none()
    );

    // 2. Revoke agent from catalog -> capture returns None and stale handle emits nothing.
    let stale_pause = control_handle(&live, "agent-panel-pause-pr-triage");
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(make_catalog(vec![], None))),
        21,
    );
    runner.state_mut().take_workspace_events();
    assert!(
        crate::shell::luau_root::agent_panel::AgentPanel::capture(
            runner.state()
        )
        .is_none(),
        "revoked agent must drop agent panel"
    );
    live.lock().unwrap().press(runner.state_mut(), stale_pause);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale pause after agent revocation must emit nothing"
    );
}

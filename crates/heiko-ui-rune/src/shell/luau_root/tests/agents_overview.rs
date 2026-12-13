use heiko_agent::tool::RunId;
use heiko_ui_plugin::{PluginValue, ProjectId};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;

const OVERVIEW_ROOT: &str = r#"
local ui = require("heiko").ui
local agents_overview = require("agents-overview")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.agents_overview then
        return agents_overview.render(window.agents_overview, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const SECRET_CANARY: &str = "SUPER_SECRET_AGENT_API_KEY_99182";

fn agents_route() -> Route {
    Route::Plugin {
        plugin: "heiko-agents".into(),
        page: "agents".into(),
        params: Default::default(),
    }
}

fn install_overview_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), OVERVIEW_ROOT.into()),
                (
                    "agents-overview".into(),
                    include_str!(
                        "../../../../../../client/default/src/agents-overview.luau"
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

fn agent_project(project_id: &str, agent_name: &str, hidden: bool) -> Project {
    let mut project = Project::new(project_id, agent_name, []);
    project.hidden = hidden;
    project.plugins.insert(
        "heiko-agents".into(),
        PluginValue::from_json(json!({ "agent": agent_name })),
    );
    project
}

fn agent_json(
    name: &str,
    purpose: &str,
    status: Value,
    chat: Option<&str>,
    used_today: u64,
    cap_today: u64,
) -> Value {
    json!({
        "name": name,
        "purpose": purpose,
        "status": status,
        "triggers": [
            {
                "name": "tick",
                "kind": { "kind": "schedule", "every": "15m", "days": [] },
                "next": 1_800_000_000_i64
            }
        ],
        "versions": [],
        "used_today": used_today,
        "cap_today": cap_today,
        "queued": 2,
        "last": { "at": 1_700_000_000_i64, "line": format!("Checked {name}") },
        "model": "gpt-6-luna",
        "effort": "low",
        "chat": chat,
        "secrets": [
            { "name": "GITHUB_TOKEN", "set": true, "value": SECRET_CANARY }
        ],
        "sandbox": null,
        "notices": [],
        "scheduled": []
    })
}

fn make_catalog(projects: Vec<Project>, agents: Vec<Value>) -> Catalog {
    let mut catalog = Catalog {
        projects,
        ..Catalog::default()
    };
    catalog.plugin_data.insert(
        "heiko-agents".into(),
        PluginValue::from_json(json!({ "agents": agents })),
    );
    catalog
}

fn make_run(id: &str, project: &str) -> RunView {
    let mut run = RunView::new(RunId(id.into()), id, "coder", "gpt-6-luna");
    run.project = ProjectId::from(project);
    run.status = RunStatus::Running;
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
        .unwrap_or_else(|| panic!("missing agents overview control {key:?}"))
}

fn has_control(live: &Mutex<Live>, key: &str) -> bool {
    let live = live.lock().unwrap();
    let Some(current) = live.rendered.as_ref() else {
        return false;
    };
    live.registry
        .handle(
            current.mount,
            &heiko_ui_client::binding::LocalControl {
                key: NodeKey(key.to_owned()),
                entity: None,
            },
        )
        .is_some()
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

fn setup_runner(
    width: f32,
    catalog: Catalog,
    runs: Vec<RunView>,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = RuneShellState::new_workspace(width);
    state.window_size = (width, 900.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    for run in runs {
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
    }
    state.select_workspace_project(&ProjectId::from("home"));
    state.navigate_workspace(agents_route());
    state.take_workspace_events();
    install_overview_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("agents overview root should be installed")
    };
    let live = Arc::clone(live);
    (runner, live)
}

#[test]
fn client_agents_overview_opens_second_similar_agent_and_project_entry_across_reorder()
 {
    for width in [1440.0_f32, 390.0_f32] {
        let projects = vec![
            Project::new("home", "Home", []),
            agent_project("proj-triage-1", "triage-bot-alpha", false),
            agent_project("proj-triage-2", "triage-bot-beta", false),
            agent_project("proj-triage-3", "triage-bot-pending", false),
        ];
        let agents_initial = vec![
            agent_json(
                "triage-bot-alpha",
                "First similar triage bot",
                json!({ "state": "waiting" }),
                Some("run-triage-1"),
                200_000,
                1_000_000,
            ),
            agent_json(
                "triage-bot-beta",
                "Second similar triage bot",
                json!({ "state": "at_cap" }),
                Some("run-triage-2"),
                1_000_000,
                1_000_000,
            ),
            agent_json(
                "triage-bot-pending",
                "Temporarily missing chat",
                json!({ "state": "waiting" }),
                None,
                0,
                1_000_000,
            ),
        ];
        let (mut runner, live) = setup_runner(
            width,
            make_catalog(projects.clone(), agents_initial),
            vec![
                make_run("run-triage-1", "proj-triage-1"),
                make_run("run-triage-2", "proj-triage-2"),
            ],
        );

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

        let projected = runner.state().with_workspace(|ws| {
            crate::shell::luau_root::agents_overview::AgentsOverview::capture(
                runner.state(),
                ws,
            )
            .expect("agents overview projection")
        });
        assert_eq!(projected.view.rows.len(), 3);
        let second_id = projected.view.rows[1].id.clone();
        let pending_id = projected.view.rows[2].id.clone();
        assert!(projected.view.rows[1].has_chat);
        assert!(projected.view.rows[1].can_allow_more);
        assert!(!projected.view.rows[2].has_chat);
        assert!(!has_control(&live, &format!("agent-chat-{pending_id}")));
        assert!(has_text(&runner, "No chat yet"));

        // Allow more on the 2nd agent emits PluginAct("heiko-agents", { act: "allow_more", agent }).
        let allow = control_handle(&live, &format!("agent-allow-{second_id}"));
        live.lock().unwrap().press(runner.state_mut(), allow);
        let events = runner.state_mut().take_workspace_events();
        assert!(
            events.iter().any(|ev| matches!(
                ev,
                WorkspaceEvent::PluginAct { plugin, action, .. }
                    if plugin == "heiko-agents"
                        && action == &json!({ "act": "allow_more", "agent": "triage-bot-beta" })
            )),
            "expected allow_more PluginAct, got {events:?}"
        );

        // Open chat for the 2nd of 2 similarly named agents -> selects project + opens exact run.
        let open_chat =
            control_handle(&live, &format!("agent-chat-{second_id}"));
        live.lock().unwrap().press(runner.state_mut(), open_chat);
        let (route, project, back_stack) =
            runner.state().with_workspace(|ws| {
                (
                    ws.route().clone(),
                    ws.project.clone(),
                    ws.back_stack().cloned().collect::<Vec<_>>(),
                )
            });
        assert_eq!(route, Route::Run(RunId("run-triage-2".into())));
        assert_eq!(project, Some(ProjectId::from("proj-triage-2")));
        assert_eq!(back_stack.last(), Some(&agents_route()));

        // Back returns to Agents overview.
        runner.state_mut().update_workspace(|ws| ((), ws.go_back()));
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            agents_route()
        );
        runner.invalidate();
        runner.settle();

        // Reorder catalog so triage-bot-beta moves to index 0, then open its project entry.
        let agents_reordered = vec![
            agent_json(
                "triage-bot-beta",
                "Second similar triage bot",
                json!({ "state": "waiting" }),
                Some("run-triage-2"),
                250_000,
                1_000_000,
            ),
            agent_json(
                "triage-bot-alpha",
                "First similar triage bot",
                json!({ "state": "waiting" }),
                Some("run-triage-1"),
                200_000,
                1_000_000,
            ),
        ];
        runner.state_mut().apply_host_update(
            &HostUpdate::Catalog(Box::new(make_catalog(
                projects.clone(),
                agents_reordered,
            ))),
            5,
        );
        runner.invalidate();
        runner.settle();
        assert!(runner.overflow_boxes().is_empty(), "width={width}");

        let open_project =
            control_handle(&live, &format!("agent-project-{second_id}"));
        live.lock().unwrap().press(runner.state_mut(), open_project);
        assert_eq!(
            runner.state().with_workspace(|ws| ws.project.clone()),
            Some(ProjectId::from("proj-triage-2"))
        );

        // Return to overview and verify New agent navigates to new-agent page.
        runner.state_mut().navigate_workspace(agents_route());
        runner.invalidate();
        runner.settle();
        let new_agent = control_handle(&live, "agents-new");
        live.lock().unwrap().press(runner.state_mut(), new_agent);
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Plugin {
                plugin: "heiko-agents".into(),
                page: "new-agent".into(),
                params: Default::default(),
            }
        );
    }

    // Empty state renders cleanly.
    let (runner, _) = setup_runner(
        1440.0,
        make_catalog(vec![Project::new("home", "Home", [])], vec![]),
        vec![],
    );
    assert!(runner.overflow_boxes().is_empty());
    assert!(has_key(&runner, "luau-window-root"));
    assert!(has_text(&runner, "No agents yet."));
}

#[test]
fn client_agents_overview_rejects_stale_catalog_removed_agent_and_redacts_keys()
{
    let projects = vec![
        Project::new("home", "Home", []),
        agent_project("proj-a", "triage-bot-alpha", false),
        agent_project("proj-b", "triage-bot-beta", false),
    ];
    let agents = vec![
        agent_json(
            "triage-bot-alpha",
            "Alpha",
            json!({ "state": "waiting" }),
            Some("run-a"),
            100_000,
            1_000_000,
        ),
        agent_json(
            "triage-bot-beta",
            "Beta",
            json!({ "state": "at_cap" }),
            Some("run-b"),
            1_000_000,
            1_000_000,
        ),
    ];
    let (mut runner, live) = setup_runner(
        1440.0,
        make_catalog(projects, agents),
        vec![make_run("run-a", "proj-a"), make_run("run-b", "proj-b")],
    );

    // 1. Private key values must be completely absent from projection, props, and accessibility.
    let projected = runner.state().with_workspace(|ws| {
        crate::shell::luau_root::agents_overview::AgentsOverview::capture(
            runner.state(),
            ws,
        )
        .expect("agents overview projection")
    });
    let view_json = serde_json::to_string(&projected.view).unwrap();
    assert!(!view_json.contains(SECRET_CANARY));
    assert!(!view_json.contains("GITHUB_TOKEN"));

    let (input, _) = Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new("heiko-default-root"),
        None,
    );
    assert!(!input.props().to_string().contains(SECRET_CANARY));
    assert!(
        !runner
            .accessibility_json()
            .to_string()
            .contains(SECRET_CANARY)
    );

    let beta_id = projected.view.rows[1].id.clone();
    let stale_chat = control_handle(&live, &format!("agent-chat-{beta_id}"));
    let stale_project =
        control_handle(&live, &format!("agent-project-{beta_id}"));
    let stale_allow = control_handle(&live, &format!("agent-allow-{beta_id}"));

    // 2. Remove triage-bot-beta from the catalog before the click lands.
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(make_catalog(
            vec![
                Project::new("home", "Home", []),
                agent_project("proj-a", "triage-bot-alpha", false),
            ],
            vec![agent_json(
                "triage-bot-alpha",
                "Alpha",
                json!({ "state": "waiting" }),
                Some("run-a"),
                100_000,
                1_000_000,
            )],
        ))),
        10,
    );
    runner.state_mut().take_workspace_events();

    // 3. Pressing stale handles must refuse: no guessed chat, no first-row fallback,
    // no duplicate creation, and no project drift.
    for handle in [stale_chat, stale_project, stale_allow] {
        live.lock().unwrap().press(runner.state_mut(), handle);
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            agents_route()
        );
        assert_eq!(
            runner.state().with_workspace(|ws| ws.project.clone()),
            Some(ProjectId::from("home"))
        );
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }
}

use heiko_agent::tool::RunId;
use heiko_ui_client::agent_wakes::{Action, Placement};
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

const WAKES_ROOT: &str = r#"
local ui = require("heiko").ui
local agent_wakes = require("agent-wakes")
return ui.root { id = "window", render = function(window, nav, body, _children)
    if window.agent_wakes then
        return agent_wakes.render(window.agent_wakes, window, nav)
    end
    return ui.stack({ body })
end }
"#;

const SECRET_CANARY: &str = "SUPER_SECRET_WAKES_KEY_363";

fn install_wakes_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), WAKES_ROOT.into()),
                (
                    "agent-wakes".into(),
                    include_str!(
                        "../../../../../../client/default/src/agent-wakes.luau"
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

fn agent_project(project_id: &str, agent_name: &str) -> Project {
    let mut project = Project::new(project_id, agent_name, []);
    project.plugins.insert(
        "heiko-agents".into(),
        PluginValue::from_json(json!({ "agent": agent_name })),
    );
    project
}

fn trigger_json(name: &str, source: &str, every: &str) -> Value {
    json!({
        "name": name,
        "kind": { "kind": "poll", "source": source, "every": every },
        "next": 1_700_000_300_i64,
        "last": 1_700_000_000_i64,
        "error": null,
        "live": null
    })
}

fn scheduled_json(name: &str, note: &str, next: i64, repeating: bool) -> Value {
    let when = if repeating {
        json!({ "kind": "daily", "at": "09:00", "days": ["Mon", "Fri"] })
    } else {
        json!({ "kind": "once", "at": next })
    };
    json!({
        "name": name,
        "note": note,
        "when": when,
        "next": next,
        "last": null
    })
}

fn agent_json(
    name: &str,
    chat: &str,
    triggers: Vec<Value>,
    scheduled: Vec<Value>,
) -> Value {
    json!({
        "name": name,
        "purpose": format!("Agent {name}"),
        "status": { "state": "waiting" },
        "triggers": triggers,
        "versions": [],
        "used_today": 0,
        "cap_today": 1_000_000,
        "queued": 0,
        "last": null,
        "model": "gpt-6-luna",
        "effort": "low",
        "chat": chat,
        "secrets": [
            { "name": "API_KEY", "set": true, "value": SECRET_CANARY }
        ],
        "sandbox": null,
        "notices": [],
        "scheduled": scheduled
    })
}

fn make_catalog(agents: Vec<Value>) -> Catalog {
    let mut catalog = Catalog {
        projects: vec![
            Project::new("home", "Home", []),
            agent_project("proj-alpha", "alpha"),
            agent_project("proj-beta", "beta"),
        ],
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

fn wakes_full_route(project_id: &str) -> Route {
    let mut params = BTreeMap::new();
    params.insert("project".into(), project_id.into());
    params.insert("section".into(), "wakes".into());
    Route::Plugin {
        plugin: "heiko-agents".into(),
        page: "agents".into(),
        params,
    }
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
        .unwrap_or_else(|| panic!("missing agent wakes control {key:?}"))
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
    route: Route,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = RuneShellState::new_workspace(width);
    state.window_size = (width, 900.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run("run-alpha", "proj-alpha"))),
        2,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run("run-beta", "proj-beta"))),
        3,
    );
    state.select_workspace_project(&ProjectId::from("proj-beta"));
    state.navigate_workspace(route);
    state.take_workspace_events();
    install_wakes_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("agent wakes root should be installed")
    };
    let live = Arc::clone(live);
    (runner, live)
}

#[test]
fn client_agent_wakes_preview_to_full_cancel_pending_and_back_on_desktop_and_phone()
 {
    for width in [1440.0_f32, 390.0_f32] {
        // Seed identical schedule name "daily-digest" on two agents (alpha and beta).
        let initial_agents = vec![
            agent_json(
                "alpha",
                "run-alpha",
                vec![trigger_json("alpha-poll", "github", "10m")],
                vec![scheduled_json(
                    "daily-digest",
                    "Alpha digest",
                    1_700_000_500,
                    true,
                )],
            ),
            agent_json(
                "beta",
                "run-beta",
                vec![trigger_json("pr-poll", "github-prs", "5m")],
                vec![scheduled_json(
                    "daily-digest",
                    "Beta digest",
                    1_700_000_600,
                    true,
                )],
            ),
        ];

        let (mut runner, live) = setup_runner(
            width,
            make_catalog(initial_agents),
            Route::Run(RunId("run-beta".into())),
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

        let preview =
            crate::shell::luau_root::agent_wakes::AgentWakes::capture(
                runner.state(),
            )
            .expect("agent wakes preview projection");
        assert_eq!(preview.view.placement, Placement::InspectorPreview);
        assert_eq!(preview.view.agent, "beta");
        assert_eq!(preview.view.project_id, "proj-beta");
        assert_eq!(preview.view.total_count, 2);
        assert!(preview.view.can_open_full);
        assert!(!preview.view.can_go_back);

        // Secret canary must never leak.
        assert!(
            !serde_json::to_string(&preview.view)
                .unwrap()
                .contains(SECRET_CANARY)
        );
        assert!(
            !runner
                .accessibility_json()
                .to_string()
                .contains(SECRET_CANARY)
        );

        // 1. Navigate preview -> full wakes page.
        let open_full =
            control_handle(&live, "agent-wakes-open-full-proj-beta");
        live.lock().unwrap().press(runner.state_mut(), open_full);
        runner.invalidate();
        runner.settle();

        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            wakes_full_route("proj-beta")
        );
        assert!(runner.overflow_boxes().is_empty(), "width={width}");
        let full = crate::shell::luau_root::agent_wakes::AgentWakes::capture(
            runner.state(),
        )
        .expect("agent wakes full page projection");
        assert_eq!(full.view.placement, Placement::FullPage);
        assert_eq!(full.view.total_count, 2);
        assert!(full.view.can_go_back);
        assert!(!full.view.can_open_full);

        // Trigger row has no cancel control and refuses binding.
        assert!(!has_control(&live, "agent-wake-cancel-beta-pr-poll"));
        assert!(
            full.view
                .bind(Action::RequestUnschedule {
                    agent: "beta".into(),
                    name: "pr-poll".into(),
                })
                .is_none()
        );

        // 2. Request cancel on beta's "daily-digest" -> opens confirmation, 0 host events.
        let cancel_btn =
            control_handle(&live, "agent-wake-cancel-beta-daily-digest");
        live.lock().unwrap().press(runner.state_mut(), cancel_btn);
        assert!(runner.state_mut().take_workspace_events().is_empty());
        runner.invalidate();
        runner.settle();

        let confirming =
            crate::shell::luau_root::agent_wakes::AgentWakes::capture(
                runner.state(),
            )
            .unwrap();
        assert_eq!(confirming.view.confirming.as_deref(), Some("daily-digest"));

        // 3. Confirm cancel -> exact PluginAct for ("beta", "daily-digest"), never alpha.
        let confirm_btn =
            control_handle(&live, "agent-wake-confirm-beta-daily-digest");
        live.lock().unwrap().press(runner.state_mut(), confirm_btn);
        let events = runner.state_mut().take_workspace_events();
        assert_eq!(events.len(), 1);
        let req_id = match &events[0] {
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
                        "act": "unschedule",
                        "agent": "beta",
                        "name": "daily-digest",
                    })
                );
                request.clone().expect("tracked request id")
            }
            other => panic!("expected PluginAct, got {other:?}"),
        };

        // Pending state is active; duplicate press emits nothing.
        runner.invalidate();
        runner.settle();
        let while_pending =
            crate::shell::luau_root::agent_wakes::AgentWakes::capture(
                runner.state(),
            )
            .unwrap();
        assert!(while_pending.view.scheduled[0].pending);
        assert!(has_text(&runner, "Cancelling..."));
        live.lock().unwrap().press(runner.state_mut(), confirm_btn);
        assert!(runner.state_mut().take_workspace_events().is_empty());

        // 4. Complete action + refresh catalog (beta's schedule removed, alpha's untouched).
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: "heiko-agents".into(),
                request: req_id,
                error: None,
            },
            4,
        );
        runner.state_mut().apply_host_update(
            &HostUpdate::Catalog(Box::new(make_catalog(vec![
                agent_json(
                    "alpha",
                    "run-alpha",
                    vec![trigger_json("alpha-poll", "github", "10m")],
                    vec![scheduled_json(
                        "daily-digest",
                        "Alpha digest",
                        1_700_000_500,
                        true,
                    )],
                ),
                agent_json(
                    "beta",
                    "run-beta",
                    vec![trigger_json("pr-poll", "github-prs", "5m")],
                    vec![],
                ),
            ]))),
            5,
        );
        runner.invalidate();
        runner.settle();

        let refreshed =
            crate::shell::luau_root::agent_wakes::AgentWakes::capture(
                runner.state(),
            )
            .unwrap();
        assert_eq!(refreshed.view.total_count, 1);
        assert!(refreshed.view.scheduled.is_empty());
        assert_eq!(refreshed.view.triggers.len(), 1);

        // 5. Back returns to beta's run preview with 0 workspace events.
        let back_btn = control_handle(&live, "agent-wakes-back");
        live.lock().unwrap().press(runner.state_mut(), back_btn);
        assert!(runner.state_mut().take_workspace_events().is_empty());
        runner.invalidate();
        runner.settle();
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Run(RunId("run-beta".into()))
        );
        let back_view =
            crate::shell::luau_root::agent_wakes::AgentWakes::capture(
                runner.state(),
            )
            .unwrap();
        assert_eq!(back_view.view.placement, Placement::InspectorPreview);
    }
}

#[test]
fn client_agent_wakes_stale_confirmation_and_rejected_cancel_leave_state_safe()
{
    let initial_agents = vec![
        agent_json(
            "alpha",
            "run-alpha",
            vec![],
            vec![scheduled_json(
                "daily-digest",
                "Alpha digest",
                1_700_000_500,
                true,
            )],
        ),
        agent_json(
            "beta",
            "run-beta",
            vec![trigger_json("pr-poll", "github-prs", "5m")],
            vec![scheduled_json(
                "daily-digest",
                "Original beta digest",
                1_700_000_600,
                true,
            )],
        ),
    ];

    let (mut runner, live) = setup_runner(
        1440.0,
        make_catalog(initial_agents),
        wakes_full_route("proj-beta"),
    );

    // Open confirmation for ("beta", "daily-digest") and capture confirm handle.
    let cancel_btn =
        control_handle(&live, "agent-wake-cancel-beta-daily-digest");
    live.lock().unwrap().press(runner.state_mut(), cancel_btn);
    runner.invalidate();
    runner.settle();
    let stale_confirm =
        control_handle(&live, "agent-wake-confirm-beta-daily-digest");

    // Replace beta's schedule while confirmation is open -> revision changes.
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(make_catalog(vec![
            agent_json(
                "alpha",
                "run-alpha",
                vec![],
                vec![scheduled_json(
                    "daily-digest",
                    "Alpha digest",
                    1_700_000_500,
                    true,
                )],
            ),
            agent_json(
                "beta",
                "run-beta",
                vec![trigger_json("pr-poll", "github-prs", "5m")],
                vec![scheduled_json(
                    "daily-digest",
                    "Replaced beta digest",
                    1_700_000_900,
                    false,
                )],
            ),
        ]))),
        4,
    );
    runner.state_mut().take_workspace_events();

    // Pressing the stale confirm handle MUST emit 0 events.
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_confirm);
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Capture confirms confirmation auto-cleared on schedule replacement.
    runner.invalidate();
    runner.settle();
    let after_replace =
        crate::shell::luau_root::agent_wakes::AgentWakes::capture(
            runner.state(),
        )
        .unwrap();
    assert_eq!(after_replace.view.confirming, None);

    // Now request & confirm cancel on the replaced schedule, then reject it.
    let new_cancel =
        control_handle(&live, "agent-wake-cancel-beta-daily-digest");
    live.lock().unwrap().press(runner.state_mut(), new_cancel);
    runner.invalidate();
    runner.settle();
    let new_confirm =
        control_handle(&live, "agent-wake-confirm-beta-daily-digest");
    live.lock().unwrap().press(runner.state_mut(), new_confirm);
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    let req_id = match &events[0] {
        WorkspaceEvent::PluginAct { request, .. } => {
            request.clone().expect("request id")
        }
        other => panic!("expected PluginAct, got {other:?}"),
    };

    // Host rejects cancellation -> pending clears, item stays visible, alpha untouched.
    runner.state_mut().apply_host_update(
        &HostUpdate::PluginActionFinished {
            plugin: "heiko-agents".into(),
            request: req_id,
            error: Some("Schedule busy".into()),
        },
        5,
    );
    runner.invalidate();
    runner.settle();

    let after_reject =
        crate::shell::luau_root::agent_wakes::AgentWakes::capture(
            runner.state(),
        )
        .unwrap();
    assert_eq!(after_reject.view.scheduled.len(), 1);
    assert!(!after_reject.view.scheduled[0].pending);
    assert_eq!(after_reject.view.scheduled[0].name, "daily-digest");
    assert_eq!(after_reject.view.total_count, 2);

    // Verify alpha's schedule is still intact in catalog.
    let alpha_still_scheduled = runner.state().with_workspace(|ws| {
        ws.synced
            .catalog
            .plugin_data
            .get("heiko-agents")
            .and_then(|v| v.json().get("agents"))
            .and_then(Value::as_array)
            .and_then(|agents| {
                agents.iter().find(|a| {
                    a.get("name").and_then(Value::as_str) == Some("alpha")
                })
            })
            .and_then(|a| a.get("scheduled"))
            .and_then(Value::as_array)
            .map(Vec::len)
    });
    assert_eq!(alpha_still_scheduled, Some(1));
}

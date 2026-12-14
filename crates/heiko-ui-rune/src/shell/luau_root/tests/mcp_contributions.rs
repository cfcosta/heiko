use std::sync::Arc;

use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::mcp_contributions::{
    Action,
    Binding,
    BodyKind,
    PLUGIN_OWNER,
    StatusTone,
    TARGET_SERVERS_PAGE,
};
use heiko_ui_plugin::{CallData, CallResult, PluginValue};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{Item, RunView, ToolCard, ToolState},
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use serde_json::{Value, json};

use super::*;

const SECRET_CANARY: &str = "mcp-contrib-env-secret-canary-88241";
const HEADER_CANARY: &str = "tok-contrib-header-canary-55190";

const MCP_CONTRIBUTIONS_ROOT: &str = r#"
local ui = require("heiko").ui
local mcp = require("mcp-contributions")
return ui.root { id = "window", render = function(window, nav)
    local view = window.mcp_contributions
    if view then
        local panel = mcp.render(view, nav)
        if panel then
            local items = { panel }
            if view.project then
                table.insert(items, ui.button(
                    "Reconnect alpha",
                    nav.mcp_contributions({
                        kind = "reconnect_server",
                        project = view.project,
                        server = "alpha",
                    }),
                    "mcp-test-reconnect-alpha"
                ))
                table.insert(items, ui.button(
                    "Sign in beta",
                    nav.mcp_contributions({
                        kind = "sign_in_server",
                        project = view.project,
                        server = "beta",
                    }),
                    "mcp-test-signin-beta"
                ))
            end
            return ui.style(ui.stack(items), { spacing = "small" })
        end
    end
    return ui.text("No MCP contributions")
end }
"#;

fn install_mcp_contributions_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), MCP_CONTRIBUTIONS_ROOT.into()),
                (
                    "mcp-contributions".into(),
                    include_str!(
                        "../../../../../../client/default/src/mcp-contributions.luau"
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

fn mcp_plugin_acts(events: &[WorkspaceEvent]) -> Vec<&Value> {
    events
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == PLUGIN_OWNER =>
            {
                Some(action)
            }
            _ => None,
        })
        .collect()
}

fn make_mcp_payload(servers: Vec<Value>, pending: Vec<Value>) -> PluginValue {
    PluginValue::from_json(json!({
        "started": true,
        "servers": servers,
        "pending": pending,
    }))
}

fn server_row(
    name: &str,
    state: &str,
    tool_full: &str,
    tool_short: &str,
    annotations: Value,
    with_auth: bool,
) -> Value {
    json!({
        "name": name,
        "defined": "settings",
        "enabled": true,
        "state": state,
        "transport": format!("https://alice:{SECRET_CANARY}@mcp.example.invalid/{name}?api_key={SECRET_CANARY}"),
        "env": { "API_KEY": SECRET_CANARY },
        "headers": { "Authorization": format!("Bearer {HEADER_CANARY}") },
        "auth": if with_auth {
            json!({ "signed_in": false, "wants_scope": "read" })
        } else {
            Value::Null
        },
        "tools": [
            {
                "name": tool_full,
                "tool": tool_short,
                "exposure": "direct",
                "annotations": annotations,
            }
        ],
    })
}

fn pending_row(name: &str, hash: &str) -> Value {
    json!({
        "name": name,
        "repo": "app",
        "transport": format!("npx -y @example/docs --token={SECRET_CANARY}"),
        "entry": {
            "command": "npx",
            "args": ["-y", "@example/docs"],
            "env": { "DOCS_TOKEN": SECRET_CANARY },
            "headers": { "Authorization": format!("Bearer {HEADER_CANARY}") }
        },
        "hash": hash,
        "later": false,
    })
}

fn mcp_tool_card(
    call_id: &str,
    tool: &str,
    args: Value,
    state: ToolState,
    result: Option<CallResult>,
) -> ToolCard {
    ToolCard {
        call_id: call_id.into(),
        tool: tool.into(),
        summary: String::new(),
        state,
        data: Arc::new(CallData {
            args,
            result,
            ..CallData::default()
        }),
        dropped: None,
        cut: None,
        size: 64,
        anchors: Vec::new(),
    }
}

fn catalog_with_mcp(payload: PluginValue) -> Catalog {
    let mut project = Project::new("proj-a", "Alpha Project", []);
    project.plugins.insert(PLUGIN_OWNER.into(), payload);
    Catalog {
        projects: vec![project],
        ..Default::default()
    }
}

fn assert_no_secrets_leaked(
    runner: &RuneScreenRunner,
    live: &Arc<Mutex<Live>>,
) {
    let view_json = {
        let guard = live.lock().unwrap();
        let view = &guard
            .input
            .as_ref()
            .unwrap()
            .mcp_contributions
            .as_ref()
            .unwrap()
            .view;
        serde_json::to_string(view).unwrap()
    };
    assert!(
        !view_json.contains(SECRET_CANARY),
        "env/credential secret leaked into View: {view_json}"
    );
    assert!(
        !view_json.contains(HEADER_CANARY),
        "auth header secret leaked into View: {view_json}"
    );
    for el in runner.elements() {
        if let Some(text) = &el.text {
            assert!(
                !text.contains(SECRET_CANARY) && !text.contains(HEADER_CANARY),
                "secret leaked into element text: {text}"
            );
        }
        if let Some(label) = &el.label {
            assert!(
                !label.contains(SECRET_CANARY)
                    && !label.contains(HEADER_CANARY),
                "secret leaked into element label: {label}"
            );
        }
    }
}

fn has_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().iter().any(|el| {
        !el.exiting
            && (el.text.as_deref().is_some_and(|t| t.contains(needle))
                || el.label.as_deref().is_some_and(|l| l.contains(needle)))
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

fn click_key(runner: &mut RuneScreenRunner, key: &str) {
    let target = client_control_id(runner, key).unwrap_or_else(|| key.into());
    runner
        .click(&target)
        .unwrap_or_else(|e| panic!("click {key}: {e:?}"));
}

#[test]
fn client_mcp_contributions_same_named_tools_pending_inbox_status_deep_link_and_phone_layout()
 {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([73; 16]));
    let payload = make_mcp_payload(
        vec![
            server_row(
                "alpha",
                "connected",
                "mcp__alpha__search",
                "search",
                json!({ "readOnlyHint": true }),
                false,
            ),
            server_row(
                "beta",
                "needs-auth",
                "mcp__beta__search",
                "search",
                json!({ "destructiveHint": true }),
                true,
            ),
        ],
        vec![pending_row("docs", "hash-docs-1")],
    );
    ws.apply(&HostUpdate::Catalog(Box::new(catalog_with_mcp(payload))), 0);
    ws.select_project(&"proj-a".into());

    let mut run = RunView::new(
        RunId("run-mcp-1".into()),
        "MCP tool run",
        "coder",
        "model",
    )
    .in_project("proj-a", "proj-a");
    run.items = vec![
        Item::Tool(Box::new(mcp_tool_card(
            "call-alpha",
            "mcp__alpha__search",
            json!({ "query": "rust", "api_key": SECRET_CANARY }),
            ToolState::Done { summary: None },
            Some(CallResult {
                text: "2 results".into(),
                details: Some(json!({
                    "server": "alpha",
                    "tool": "search",
                    "annotations": { "readOnlyHint": true },
                    "structuredContent": {
                        "hits": 2,
                        "env": { "LEAK": SECRET_CANARY },
                        "items": ["doc-1", "doc-2"]
                    }
                })),
                error: false,
            }),
        ))),
        Item::Tool(Box::new(mcp_tool_card(
            "call-beta",
            "mcp__beta__search",
            json!({ "query": "prod" }),
            ToolState::Failed("permission denied".into()),
            Some(CallResult {
                text: format!(
                    "permission denied Authorization: Bearer {HEADER_CANARY}\ndetails"
                ),
                details: Some(json!({
                    "server": "beta",
                    "tool": "search",
                    "annotations": { "destructiveHint": true }
                })),
                error: true,
            }),
        ))),
    ];
    ws.apply(&HostUpdate::Run(Box::new(run)), 1);
    ws.navigate(Route::Run(RunId("run-mcp-1".into())));

    let mut state = RuneShellState::from_workspace(ws, 390.0);
    install_mcp_contributions_root(&mut state);

    let mut runner = RuneScreenRunner::new(state, (390.0, 844.0));
    runner.settle();

    // Active owner is heiko-default-root / window without legacy body adapter.
    let live = {
        let ActiveRoot::Installed {
            id,
            client: Some(live),
            ..
        } = &runner.state().window_root
        else {
            panic!("expected installed Luau root");
        };
        assert_eq!(id.package.as_str(), "heiko-default-root");
        assert_eq!(id.contribution.as_str(), "window");
        assert!(
            !runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("legacy-root-body"))
        );
        Arc::clone(live)
    };

    assert_no_secrets_leaked(&runner, &live);

    // Inspect projected View: status, sidebar, pending inbox, and both same-named tool cards.
    {
        let guard = live.lock().unwrap();
        let view = &guard
            .input
            .as_ref()
            .unwrap()
            .mcp_contributions
            .as_ref()
            .unwrap()
            .view;
        assert_eq!(view.project.as_deref(), Some("proj-a"));
        let sidebar = view.sidebar.as_ref().unwrap();
        assert_eq!(sidebar.project, "proj-a");
        assert_eq!(sidebar.target_page, TARGET_SERVERS_PAGE);

        let status = view.status.as_ref().unwrap();
        assert_eq!(status.owner, PLUGIN_OWNER);
        assert_eq!(status.tone, StatusTone::Warn);
        assert!(status.state.contains("2 servers"));
        assert!(status.state.contains("1 connected"));
        assert!(status.state.contains("1 needs sign-in"));
        assert!(status.state.contains("1 needs approval"));

        assert_eq!(view.inbox.len(), 1);
        assert_eq!(view.inbox[0].item_id, "server:docs:hash-docs-1");
        assert_eq!(view.inbox[0].server, "docs");
        assert_eq!(view.inbox[0].hash, "hash-docs-1");

        assert_eq!(view.cards.len(), 2);
        let alpha_card = &view.cards[0];
        assert_eq!(alpha_card.call_id, "call-alpha");
        assert_eq!(alpha_card.server_id, "configured/alpha");
        assert_eq!(alpha_card.server, "alpha");
        assert_eq!(alpha_card.tool, "search");
        assert_eq!(alpha_card.subject, "alpha · search");
        assert_eq!(alpha_card.body_kind, BodyKind::Structured);
        assert!(alpha_card.preview.contains("\"hits\": 2"));
        assert!(alpha_card.failed.is_none());

        let beta_card = &view.cards[1];
        assert_eq!(beta_card.call_id, "call-beta");
        assert_eq!(beta_card.server_id, "configured/beta");
        assert_eq!(beta_card.server, "beta");
        assert_eq!(beta_card.tool, "search");
        assert_eq!(beta_card.subject, "beta · search");
        assert_eq!(beta_card.body_kind, BodyKind::Error);
        assert!(
            beta_card
                .failed
                .as_deref()
                .is_some_and(|f| f.contains("permission denied"))
        );
    }

    assert!(has_text(&runner, "alpha · search"));
    assert!(has_text(&runner, "beta · search"));
    assert!(has_text(&runner, "docs asks to start"));
    assert!(has_text(&runner, "heiko-mcp"));

    // Bounded phone layout: every visible element fits within 390px width.
    for el in runner.elements() {
        let [x, _y, width, _height] = el.rect;
        if !el.exiting && width > 0.0 {
            assert!(
                x >= -1.0 && x + width <= 391.0,
                "phone overflow on {:?} (rect={:?})",
                el.key,
                el.rect
            );
        }
    }

    // Approve pending Inbox item emits exact Act::Approve.
    runner.state_mut().take_workspace_events();
    click_key(&mut runner, "mcp-approve:docs:hash-docs-1");
    let events = runner.state_mut().take_workspace_events();
    let acts = mcp_plugin_acts(&events);
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0]["act"], "approve");
    assert_eq!(acts[0]["project"], "proj-a");
    assert_eq!(acts[0]["server"], "docs");
    assert_eq!(acts[0]["hash"], "hash-docs-1");

    // Defer pending Inbox item emits exact Act::Later.
    click_key(&mut runner, "mcp-defer:docs:hash-docs-1");
    let events = runner.state_mut().take_workspace_events();
    let acts = mcp_plugin_acts(&events);
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0]["act"], "later");
    assert_eq!(acts[0]["project"], "proj-a");
    assert_eq!(acts[0]["server"], "docs");
    assert_eq!(acts[0]["hash"], "hash-docs-1");

    // Reconnect alpha emits exact Act::Reconnect.
    click_key(&mut runner, "mcp-test-reconnect-alpha");
    let events = runner.state_mut().take_workspace_events();
    let acts = mcp_plugin_acts(&events);
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0]["act"], "reconnect");
    assert_eq!(acts[0]["project"], "proj-a");
    assert_eq!(acts[0]["server"], "alpha");

    // Sign in beta emits exact Act::SignIn.
    click_key(&mut runner, "mcp-test-signin-beta");
    let events = runner.state_mut().take_workspace_events();
    let acts = mcp_plugin_acts(&events);
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0]["act"], "sign_in");
    assert_eq!(acts[0]["project"], "proj-a");
    assert_eq!(acts[0]["server"], "beta");

    // Sidebar deep link navigates to the project's MCP Servers page.
    click_key(&mut runner, "mcp-sidebar-servers");
    let route = runner.state().with_workspace(|ws| ws.route().clone());
    match route {
        Route::Plugin {
            plugin,
            page,
            params,
        } => {
            assert_eq!(plugin, PLUGIN_OWNER);
            assert_eq!(page, TARGET_SERVERS_PAGE);
            assert_eq!(
                params.get("project").map(String::as_str),
                Some("proj-a")
            );
        }
        other => panic!("expected MCP Servers plugin route, got {other:?}"),
    }
}

#[test]
fn client_mcp_contributions_withdrawn_server_and_late_response_never_transfer_to_replacement()
 {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([74; 16]));
    let initial = make_mcp_payload(
        vec![server_row(
            "alpha",
            "connected",
            "mcp__alpha__search",
            "search",
            json!({ "readOnlyHint": true }),
            false,
        )],
        vec![],
    );
    ws.apply(&HostUpdate::Catalog(Box::new(catalog_with_mcp(initial))), 0);
    ws.select_project(&"proj-a".into());

    let mut run = RunView::new(
        RunId("run-withdraw".into()),
        "Withdraw test",
        "coder",
        "model",
    )
    .in_project("proj-a", "proj-a");
    run.items = vec![Item::Tool(Box::new(mcp_tool_card(
        "call-0",
        "mcp__alpha__search",
        json!({ "query": "initial" }),
        ToolState::Running,
        None,
    )))];
    ws.apply(&HostUpdate::Run(Box::new(run.clone())), 1);
    ws.navigate(Route::Run(RunId("run-withdraw".into())));

    let mut state = RuneShellState::from_workspace(ws, 1280.0);
    install_mcp_contributions_root(&mut state);

    let mut runner = RuneScreenRunner::new(state, (1280.0, 800.0));
    runner.settle();

    // Capture the live handle for ReconnectServer("alpha") before withdrawal.
    let (live, stale_reconnect_handle) = {
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected installed root");
        };
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        let control = rendered
            .frame
            .targets
            .iter()
            .find_map(|(ctrl, effect)| {
                matches!(
                    effect,
                    Effect::McpContributions(Binding {
                        action: Action::ReconnectServer { server, .. },
                        ..
                    }) if server == "alpha"
                )
                .then_some(ctrl.clone())
            })
            .expect("ReconnectServer control for alpha");
        let handle = guard.registry.handle(rendered.mount, &control).unwrap();
        (Arc::clone(live), handle)
    };

    // Withdraw `alpha` and replace it with `gamma` (also exposing `search`).
    let replaced = make_mcp_payload(
        vec![server_row(
            "gamma",
            "connected",
            "mcp__gamma__search",
            "search",
            json!({ "readOnlyHint": true }),
            false,
        )],
        vec![],
    );
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(catalog_with_mcp(replaced))),
        2,
    );

    // Deliver a late tool response at the same call index (`call-0`) for
    // `mcp__alpha__search`, even carrying a mismatched detail server `"gamma"`.
    run.items = vec![Item::Tool(Box::new(mcp_tool_card(
        "call-0",
        "mcp__alpha__search",
        json!({ "query": "initial" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: format!("late response token={SECRET_CANARY}"),
            details: Some(json!({
                "server": "gamma",
                "tool": "search",
            })),
            error: false,
        }),
    )))];
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(run)), 3);
    runner.invalidate();
    runner.settle();

    // Card remains pinned to withdrawn `alpha`, NEVER transferred to `gamma`.
    {
        let guard = live.lock().unwrap();
        let view = &guard
            .input
            .as_ref()
            .unwrap()
            .mcp_contributions
            .as_ref()
            .unwrap()
            .view;
        assert_eq!(view.cards.len(), 1);
        assert_eq!(view.cards[0].call_id, "call-0");
        assert_eq!(view.cards[0].server, "alpha");
        assert_eq!(view.cards[0].server_id, "withdrawn/alpha");
        assert_eq!(view.cards[0].subject, "alpha · search");
    }

    assert_no_secrets_leaked(&runner, &live);

    // Activating the stale ReconnectServer("alpha") handle emits ZERO events
    // and never transfers the action to replacement server `gamma`.
    runner.state_mut().take_workspace_events();
    live.lock().unwrap().activate(
        runner.state_mut(),
        stale_reconnect_handle,
        Source::Pointer,
    );
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale reconnect for withdrawn server must emit zero host events"
    );
}

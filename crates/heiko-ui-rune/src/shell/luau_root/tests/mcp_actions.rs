use heiko_crdt::dot::ReplicaId;
use heiko_remote::outbox::ClientScope;
use heiko_ui_client::mcp_actions::{Action, Scope, entry_hash};
use heiko_ui_plugin::PluginValue;
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;

const CANARY: &str = "mcp-actions-secret-canary-44102";
const MCP_ACTIONS_ROOT: &str = r#"
local ui = require("heiko").ui
local mcp_actions = require("mcp-actions")
return ui.root { id = "window", render = function(window, nav)
    local actions = window.mcp_actions
    if actions then
        local panel = mcp_actions.render(actions, nav)
        if panel then
            return panel
        end
    end
    return ui.text("No MCP actions")
end }
"#;

fn install_mcp_actions_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), MCP_ACTIONS_ROOT.into()),
                (
                    "mcp-actions".into(),
                    include_str!(
                        "../../../../../../client/default/src/mcp-actions.luau"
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

fn resolve_control_key(runner: &RuneScreenRunner, key: &str) -> Option<String> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        return None;
    };
    let guard = live.lock().unwrap();
    let rendered = guard.rendered.as_ref()?;
    let local = rendered
        .frame
        .bindings
        .values()
        .find(|local| local.key.0 == key)?;
    let ctrl = guard.registry.control_key(rendered.mount, local)?;
    Some(heiko_ui_tree_rune::client::control_id(&ctrl))
}

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    let resolved = resolve_control_key(runner, key);
    let target = resolved.as_deref().unwrap_or(key);
    runner
        .elements()
        .into_iter()
        .any(|el| !el.exiting && el.key.as_deref() == Some(target))
}

fn click_key(runner: &mut RuneScreenRunner, key: &str) {
    let target = resolve_control_key(runner, key).unwrap_or_else(|| key.into());
    runner.click(&target).unwrap();
}

fn mcp_plugin_acts(events: &[WorkspaceEvent]) -> Vec<&Value> {
    events
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == "heiko-mcp" =>
            {
                Some(action)
            }
            _ => None,
        })
        .collect()
}

fn settings_row(name: &str, url_suffix: &str, state: &str) -> Value {
    json!({
        "name": name,
        "defined": "settings",
        "enabled": true,
        "state": state,
        "transport": format!("https://example.invalid/{CANARY}/{url_suffix}"),
        "description": CANARY,
        "error": CANARY,
        "entry": {
            "url": format!("https://example.invalid/{url_suffix}"),
            "headers": { "Authorization": CANARY }
        },
        "tools": [{ "tool": "read", "description": CANARY }],
    })
}

fn user_row(name: &str, state: &str) -> Value {
    json!({
        "name": name,
        "defined": "user",
        "enabled": true,
        "state": state,
        "transport": format!("https://example.invalid/{CANARY}/user"),
        "entry": { "headers": { "Authorization": CANARY } },
    })
}

fn oauth_row(name: &str) -> Value {
    json!({
        "name": name,
        "defined": "user",
        "enabled": true,
        "state": "needs-auth",
        "auth": { "signed_in": false, "wants_scope": "repo" },
        "transport": format!("https://example.invalid/{CANARY}/oauth"),
    })
}

fn seed_catalog(
    runner: &mut RuneScreenRunner,
    global_rows: Vec<Value>,
    work_rows: Vec<Value>,
) {
    let state = runner.state_mut();
    let mut catalog = state.with_workspace(|ws| ws.synced.catalog.clone());
    catalog.plugin_data.insert(
        "heiko-mcp".into(),
        PluginValue::from_json(json!({ "servers": global_rows })),
    );
    if let Some(work) = catalog
        .projects
        .iter_mut()
        .find(|project| project.id.as_str() == "work")
    {
        work.plugins.insert(
            "heiko-mcp".into(),
            PluginValue::from_json(json!({ "servers": work_rows })),
        );
    }
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    runner.invalidate();
    runner.settle();
}

fn capture(
    runner: &RuneScreenRunner,
) -> crate::shell::luau_root::mcp_actions::McpActions {
    runner
        .state()
        .with_workspace(|ws| {
            crate::shell::luau_root::mcp_actions::McpActions::capture(
                runner.state(),
                ws,
            )
        })
        .expect("mcp_actions projection")
}

#[test]
fn mcp_actions_desktop_and_phone_remove_cancel_confirm_and_connection_actions()
{
    let mut state = workspace(1440.0);
    install_mcp_actions_root(&mut state);
    state.navigate_workspace(Route::Plugin {
        plugin: "heiko-mcp".into(),
        page: "servers".into(),
        params: Default::default(),
    });

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    let git_entry = json!({
        "url": "https://example.invalid/git-v1",
        "headers": { "Authorization": CANARY }
    });
    let expected_hash = entry_hash(&git_entry);
    seed_catalog(
        &mut runner,
        vec![
            settings_row("git", "git-v1", "connected"),
            user_row("readonly-user", "connected"),
            oauth_row("oauth-srv"),
        ],
        vec![],
    );

    assert!(has_key(&runner, "luau-window-root"));
    assert!(!has_key(&runner, "legacy-root-body"));

    // No secret canary in props, accessibility tree, or elements.
    let a11y = runner.accessibility_json().to_string();
    assert!(!a11y.contains(CANARY));
    assert!(!format!("{:?}", runner.elements()).contains(CANARY));

    // Read-only user server MUST NOT offer Remove.
    assert!(has_key(&runner, "mcp-remove:git"));
    assert!(!has_key(&runner, "mcp-remove:readonly-user"));
    assert!(!has_key(&runner, "mcp-remove:oauth-srv"));
    assert!(has_key(&runner, "mcp-authorize:oauth-srv"));
    assert!(has_key(&runner, "mcp-connect:git"));
    assert!(has_key(&runner, "mcp-toggle:git"));

    // Arm removal -> 0 PluginAct events, confirmation buttons appear.
    click_key(&mut runner, "mcp-remove:git");
    assert!(
        mcp_plugin_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );
    runner.settle();
    assert!(has_key(&runner, "mcp-confirm-remove:git"));
    assert!(has_key(&runner, "mcp-cancel-remove:git"));

    // Cancel removal -> 0 PluginAct events, confirmation buttons disappear.
    click_key(&mut runner, "mcp-cancel-remove:git");
    assert!(
        mcp_plugin_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );
    runner.settle();
    assert!(!has_key(&runner, "mcp-confirm-remove:git"));
    assert!(has_key(&runner, "mcp-remove:git"));

    // Arm on desktop, resize to phone -> pending removal survives resize cleanly.
    click_key(&mut runner, "mcp-remove:git");
    assert!(
        mcp_plugin_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );
    runner.settle();
    runner.resize(390.0, 844.0);
    runner.settle();
    assert!(has_key(&runner, "mcp-confirm-remove:git"));
    assert!(
        mcp_plugin_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // Capture armed confirm binding to test replay rejection after confirm.
    let armed = capture(&runner);
    let confirm_binding = armed
        .view
        .bind(Action::ConfirmRemove {
            server_id: "configured/git".into(),
            name: "git".into(),
            scope: Scope::Global,
            entry_hash: expected_hash.clone(),
            revision: armed.view.revision.clone(),
        })
        .expect("armed confirm binds");

    // Confirm on phone -> emits exactly 1 Act::Remove with exact 64-char hash.
    click_key(&mut runner, "mcp-confirm-remove:git");
    let events = runner.state_mut().take_workspace_events();
    let acts = mcp_plugin_acts(&events);
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0]["act"], "remove");
    assert_eq!(acts[0]["name"], "git");
    assert_eq!(acts[0]["expected"], expected_hash);
    runner.settle();
    assert!(!has_key(&runner, "mcp-confirm-remove:git"));

    // Replaying the prior ConfirmRemove binding MUST emit 0 events.
    let after_confirm = capture(&runner);
    assert!(!after_confirm.admits(&confirm_binding));
    after_confirm.apply(runner.state_mut(), &confirm_binding);
    assert!(
        mcp_plugin_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // Reconnect action targets exact server.
    click_key(&mut runner, "mcp-connect:git");
    let events = runner.state_mut().take_workspace_events();
    let acts = mcp_plugin_acts(&events);
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0]["act"], "reconnect");
    assert_eq!(acts[0]["server"], "git");
    assert!(acts[0]["project"].is_null());

    // Authorize action delegates to host Act::SignIn (trusted native OAuth flow).
    click_key(&mut runner, "mcp-authorize:oauth-srv");
    let events = runner.state_mut().take_workspace_events();
    let acts = mcp_plugin_acts(&events);
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0]["act"], "sign_in");
    assert_eq!(acts[0]["server"], "oauth-srv");

    // Toggle enable emits exact Act::Enable.
    click_key(&mut runner, "mcp-toggle:git");
    let events = runner.state_mut().take_workspace_events();
    let acts = mcp_plugin_acts(&events);
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0]["act"], "enable");
    assert_eq!(acts[0]["name"], "git");
    assert_eq!(acts[0]["enabled"], false);
}

#[test]
fn mcp_actions_rejects_stale_confirm_after_replacement_scope_switch_offline_denied_and_shared_ui()
 {
    let mut state = workspace(1440.0);
    install_mcp_actions_root(&mut state);
    state.navigate_workspace(Route::Plugin {
        plugin: "heiko-mcp".into(),
        page: "servers".into(),
        params: Default::default(),
    });

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    let git_v1_hash = entry_hash(&json!({
        "url": "https://example.invalid/git-v1",
        "headers": { "Authorization": CANARY }
    }));
    seed_catalog(
        &mut runner,
        vec![
            settings_row("git", "git-v1", "connected"),
            settings_row("alpha", "alpha-v1", "connected"),
        ],
        vec![
            settings_row("git", "git-v1", "connected"),
            json!({
                "name": "repo-srv",
                "defined": "repo",
                "enabled": true,
                "state": "connected",
            }),
        ],
    );

    // 1. Shared HostUpdate::Ui MUST NOT pre-arm removal.
    for key in [
        "removing",
        "removing.global",
        "client-mcp-actions-removing.global",
    ] {
        runner.state_mut().apply_host_update(
            &HostUpdate::Ui(heiko_ui_plugin::UiEvent {
                plugin: "heiko-mcp".into(),
                key: key.into(),
                value: Some(json!({
                    "server_id": "configured/git",
                    "name": "git",
                    "scope": { "kind": "global" },
                    "entry_hash": git_v1_hash,
                    "revision": "forged",
                })),
            }),
            2,
        );
    }
    runner.settle();
    assert!(capture(&runner).view.pending_removal.is_none());
    assert!(!has_key(&runner, "mcp-confirm-remove:git"));

    // 2. Arm removal on `git`, then reorder rows -> stays bound to `git` only.
    click_key(&mut runner, "mcp-remove:git");
    runner.state_mut().take_workspace_events();
    runner.settle();
    let armed_before_reorder = capture(&runner);
    assert_eq!(
        armed_before_reorder
            .view
            .pending_removal
            .as_ref()
            .map(|p| p.name.as_str()),
        Some("git")
    );
    let stale_confirm = armed_before_reorder
        .view
        .bind(Action::ConfirmRemove {
            server_id: "configured/git".into(),
            name: "git".into(),
            scope: Scope::Global,
            entry_hash: git_v1_hash.clone(),
            revision: armed_before_reorder.view.revision.clone(),
        })
        .expect("armed confirm binds");

    seed_catalog(
        &mut runner,
        vec![
            settings_row("alpha", "alpha-v1", "connected"),
            settings_row("git", "git-v1", "connected"),
        ],
        vec![settings_row("git", "git-v1", "connected")],
    );
    assert_eq!(
        capture(&runner)
            .view
            .pending_removal
            .as_ref()
            .map(|p| p.name.as_str()),
        Some("git")
    );

    // 3. Record replacement (new entry hash) invalidates pending removal & stale confirm.
    seed_catalog(
        &mut runner,
        vec![
            settings_row("alpha", "alpha-v1", "connected"),
            settings_row("git", "git-v2", "connected"),
        ],
        vec![settings_row("git", "git-v2", "connected")],
    );
    let after_replace = capture(&runner);
    assert!(after_replace.view.pending_removal.is_none());
    assert!(!after_replace.admits(&stale_confirm));
    after_replace.apply(runner.state_mut(), &stale_confirm);
    assert!(
        mcp_plugin_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // 4. Scope switch to project: inherited `git` and `repo` servers cannot be removed.
    runner.state_mut().navigate_workspace(Route::Plugin {
        plugin: "heiko-mcp".into(),
        page: "servers".into(),
        params: [("project".into(), "work".into())].into(),
    });
    runner.invalidate();
    runner.settle();
    let project_view = capture(&runner);
    assert_eq!(
        project_view.view.scope,
        Scope::Project {
            project: "work".into()
        }
    );
    assert!(project_view.view.rows.iter().all(|row| !row.can_remove));
    assert!(!project_view.admits(&stale_confirm));
    project_view.apply(runner.state_mut(), &stale_confirm);
    assert!(
        mcp_plugin_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // 5. Offline phone disables all mutating actions.
    runner.state_mut().navigate_workspace(Route::Plugin {
        plugin: "heiko-mcp".into(),
        page: "servers".into(),
        params: Default::default(),
    });
    let client_scope = ClientScope {
        host: ReplicaId::from_bytes([42; 16]),
        pairing: "test-phone".into(),
    };
    runner.state_mut().use_remote_legacy_pages();
    runner.state_mut().set_legacy_page_connection(false);
    runner.state_mut().client_scope = Some(client_scope.clone());
    runner.state_mut().update_workspace(|ws| {
        ws.bind_client_graph_peer(Some(client_scope));
        ((), Vec::new())
    });
    runner.invalidate();
    runner.settle();
    let offline_view = capture(&runner);
    assert!(offline_view.view.offline);
    assert!(offline_view.view.rows.iter().all(|row| {
        !row.can_remove
            && !row.can_connect
            && !row.can_authorize
            && !row.can_toggle
    }));
    offline_view.apply(runner.state_mut(), &stale_confirm);
    assert!(
        mcp_plugin_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // 6. Withdrawn grant clears rows completely.
    runner.state_mut().set_legacy_page_connection(true);
    runner.state_mut().update_workspace(|ws| {
        ws.bind_client_graph_peer(None);
        ((), Vec::new())
    });
    runner.invalidate();
    runner.settle();
    let denied_view = capture(&runner);
    assert!(denied_view.view.rows.is_empty());
    denied_view.apply(runner.state_mut(), &stale_confirm);
    assert!(
        mcp_plugin_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );
}

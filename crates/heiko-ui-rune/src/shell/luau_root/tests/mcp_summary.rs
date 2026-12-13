use heiko_ui_client::mcp_summary::{Phase, Scope, Status};
use heiko_ui_plugin::PluginValue;

use super::*;

const CANARY: &str = "only-in-native-MCP-config-20381";
const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window)
    local view = window.mcp_summary
    assert(view ~= nil)
    assert(view.entry == nil and view.errors == nil)
    local rows = {}
    for _, server in view.servers do
        assert(server.entry == nil and server.description == nil and server.transport == nil)
        assert(server.tools == (if server.status == "needs_approval" then 0 else 1))
        table.insert(rows, ui.text(server.name .. " " .. server.status))
    end
    return ui.stack(rows)
end }
"#;

fn row(name: &str, status: &str) -> serde_json::Value {
    serde_json::json!({
        "name": name, "defined": "user", "state": status, "enabled": true,
        "entry": { "headers": {"Authorization": CANARY} },
        "transport": format!("https://example.invalid/{CANARY}"),
        "description": CANARY, "error": CANARY,
        "tools": [{ "name": CANARY }]
    })
}

fn update(runner: &mut RuneScreenRunner, ordered: bool, global_status: &str) {
    let state = runner.state_mut();
    let mut catalog =
        state.with_workspace(|workspace| workspace.synced.catalog.clone());
    let mut rows =
        vec![row("shared-name", "connecting"), row("second", "connected")];
    if !ordered {
        rows.reverse();
    }
    catalog.plugin_data.insert(
        "heiko-mcp".into(),
        PluginValue::from_json(
            serde_json::json!({"servers": [row("shared-name", global_status)]}),
        ),
    );
    catalog
        .projects
        .iter_mut()
        .find(|project| project.id.as_str() == "work")
        .unwrap()
        .plugins
        .insert(
            "heiko-mcp".into(),
            PluginValue::from_json(
            serde_json::json!({"servers": rows, "errors": [CANARY],
                "pending": [
                    {"name": "waiting", "repo": "one", "entry": {"authorization": CANARY}},
                    {"name": "waiting", "repo": "two", "entry": {"authorization": CANARY}}
                ]}),
            ),
        );
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
    runner.invalidate();
    runner.settle();
}

fn snapshot(runner: &RuneScreenRunner) -> Input {
    Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new("mcp-summary"),
        None,
    )
    .0
}

#[test]
fn client_mcp_summary_removes_private_data_before_luau_and_accessibility() {
    let mut state = workspace(1440.);
    state.navigate_workspace(Route::Plugin {
        plugin: "heiko-mcp".into(),
        page: "servers".into(),
        params: [("project".into(), "work".into())].into(),
    });
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("mcp-summary"),
            [("client".into(), ROOT.into())].into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
    let mut runner = RuneScreenRunner::new(state, (1440., 900.));
    update(&mut runner, true, "connected");
    let before = snapshot(&runner);
    update(&mut runner, false, "failed");
    let after = snapshot(&runner);
    let summary = after.mcp_summary.as_ref().unwrap();
    assert_eq!(summary.phase, Phase::Ready);
    assert_eq!(
        summary.scope,
        Scope::Project {
            project: "work".into()
        }
    );
    assert_eq!(summary.revision, before.mcp_summary.unwrap().revision);
    assert_eq!(summary.servers[1].status, Status::Connecting);
    assert!(summary.servers[..2].iter().all(|server| server.inherited));
    assert_eq!(summary.servers.len(), 4);
    assert_ne!(summary.servers[2].id, summary.servers[3].id);
    assert_eq!(summary.servers[2].status, Status::NeedsApproval);
    let props = after.props().to_string();
    assert!(!props.contains(CANARY) && !props.contains("transport"));
    let a11y = runner.accessibility_json().to_string();
    assert!(a11y.contains("shared-name connecting"));
    assert!(!a11y.contains(CANARY));
    assert!(!format!("{:?}", runner.elements()).contains(CANARY));
    runner.state_mut().phone_preview = true;
    runner.invalidate();
    runner.settle();
    assert!(!snapshot(&runner).mcp_summary.unwrap().can_manage);
    assert!(!runner.accessibility_json().to_string().contains(CANARY));
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

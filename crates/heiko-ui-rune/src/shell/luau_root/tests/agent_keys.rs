use std::collections::BTreeMap;

use heiko_crdt::ReplicaId;
use heiko_ui_client::agent_keys::{
    Action,
    KEYS_SECTION,
    OVERVIEW_PAGE,
    PLUGIN_NAME,
    Placement,
    SECTION_KEY,
};
use heiko_ui_plugin::PluginValue;
use heiko_ui_state::{catalog::Project, pairing::ClientScope, view::RunView};
use serde_json::json;

use super::*;

const CANARY_ADD: &str = "sk-agent-keys-canary-364-add-never-leak";
const CANARY_REPLACE: &str = "sk-agent-keys-canary-364-replace-never-leak";
const CANARY_CANCEL: &str = "sk-agent-keys-canary-364-cancel-never-leak";
const CANARY_SCOPE_SWITCH: &str = "sk-agent-keys-canary-364-switch-never-leak";
const CANARY_INJECTED_DATA: &str =
    "sk-agent-keys-canary-364-plugin-data-never-leak";

const AGENT_KEYS_ROOT: &str = r#"
local ui = require("heiko").ui
local agent_keys = require("agent-keys")

return ui.root { id = "window", render = function(window, nav, body, children)
    if window.agent_keys then
        return agent_keys.render(window.agent_keys, window, nav, children)
    end
    return body
end }
"#;

fn install_agent_keys_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), AGENT_KEYS_ROOT.into()),
                (
                    "agent-keys".into(),
                    include_str!(
                        "../../../../../../client/default/src/agent-keys.luau"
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

fn keys_route(project_id: &str) -> Route {
    let mut params = BTreeMap::new();
    params.insert("project".into(), project_id.into());
    params.insert(SECTION_KEY.into(), KEYS_SECTION.into());
    Route::Plugin {
        plugin: PLUGIN_NAME.into(),
        page: OVERVIEW_PAGE.into(),
        params,
    }
}

fn agent_project(id: &str, agent: &str) -> Project {
    let mut project = Project::new(id, agent, Vec::new());
    project.plugins.insert(
        PLUGIN_NAME.into(),
        PluginValue::from_json(json!({ "agent": agent })),
    );
    project
}

fn make_agent_run(run_id: &str, project_id: &str) -> RunView {
    let mut run = RunView::new(RunId(run_id.into()), run_id, "coder", "model");
    run.project = project_id.into();
    run
}

fn publish_agents(
    runner: &mut RuneScreenRunner,
    triage_secrets: serde_json::Value,
    release_secrets: serde_json::Value,
) {
    let state = runner.state_mut();
    let mut catalog =
        state.with_workspace(|workspace| workspace.synced.catalog.clone());
    catalog.projects = vec![
        agent_project("proj-triage", "triage-bot"),
        agent_project("proj-release", "release-bot"),
    ];
    catalog.plugin_data.insert(
        PLUGIN_NAME.into(),
        PluginValue::from_json(json!({
            "agents": [
                {
                    "name": "triage-bot",
                    "purpose": "Triage pull requests",
                    "status": { "state": "waiting" },
                    "triggers": [],
                    "versions": [],
                    "used_today": 0,
                    "cap_today": 1000000,
                    "queued": 0,
                    "model": "gpt-6-luna",
                    "effort": "low",
                    "chat": "run-triage",
                    "secrets": triage_secrets,
                    "notices": [],
                    "scheduled": []
                },
                {
                    "name": "release-bot",
                    "purpose": "Cut releases",
                    "status": { "state": "waiting" },
                    "triggers": [],
                    "versions": [],
                    "used_today": 0,
                    "cap_today": 1000000,
                    "queued": 0,
                    "model": "gpt-6-luna",
                    "effort": "low",
                    "chat": "run-release",
                    "secrets": release_secrets,
                    "notices": [],
                    "scheduled": []
                }
            ]
        })),
    );
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_agent_run("run-triage", "proj-triage"))),
        0,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_agent_run(
            "run-release",
            "proj-release",
        ))),
        0,
    );
    runner.invalidate();
    runner.settle();
}

fn type_text(runner: &mut RuneScreenRunner, text: &str) {
    runner.send_key(rune::KeyEvent {
        key: rune::Key::Text(text.into()),
        mods: rune::Mods::default(),
    });
}

fn click_luau_key(runner: &mut RuneScreenRunner, key: &str) {
    let target = {
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected installed Luau root");
        };
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().expect("rendered frame");
        let local = rendered
            .frame
            .bindings
            .values()
            .find(|local| local.key.0 == key)
            .unwrap_or_else(|| panic!("missing Luau control {key:?}"));
        let ctrl = guard
            .registry
            .control_key(rendered.mount, local)
            .expect("control key");
        heiko_ui_tree_rune::client::control_id(&ctrl)
    };
    runner.click(&target).unwrap();
}

fn capture_view(
    runner: &RuneScreenRunner,
) -> Option<heiko_ui_client::agent_keys::View> {
    let (input, _) = Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new("heiko-default-root"),
        None,
    );
    input.agent_keys
}

fn assert_canary_absent(runner: &RuneScreenRunner, canary: &str) {
    let (input, _) = Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new("heiko-default-root"),
        None,
    );
    let props = input.props().to_string();
    assert!(!props.contains(canary), "canary leaked into Luau props");
    let a11y = runner.accessibility_json().to_string();
    assert!(
        !a11y.contains(canary),
        "canary leaked into accessibility tree"
    );
    assert!(
        !format!("{:?}", runner.elements()).contains(canary),
        "canary leaked into rendered elements"
    );
    assert!(
        runner.state().synced_plugin_inputs.is_empty(),
        "agent key input must never enter synced_plugin_inputs"
    );
}

#[test]
fn client_agent_keys_adds_replaces_cancels_and_removes_through_trusted_slot() {
    let mut state = workspace(1440.0);
    install_agent_keys_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));

    publish_agents(
        &mut runner,
        json!([
            { "name": "github", "set": true, "value": CANARY_INJECTED_DATA },
            { "name": "linear", "set": false }
        ]),
        json!([
            { "name": "github", "set": true }
        ]),
    );
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-triage".into())));
    runner.invalidate();
    runner.settle();

    // 1. Inspector preview shows safe status and opens the FullPage route.
    let preview = capture_view(&runner).expect("inspector preview view");
    assert_eq!(preview.placement, Placement::InspectorPreview);
    assert_eq!(preview.agent, "triage-bot");
    assert!(preview.can_manage);
    assert_eq!(preview.secrets.len(), 2);
    assert_canary_absent(&runner, CANARY_INJECTED_DATA);

    click(&mut runner, "Manage keys");
    assert_eq!(route(runner.state()), keys_route("proj-triage"));
    let full = capture_view(&runner).expect("full page view");
    assert_eq!(full.placement, Placement::FullPage);
    assert_eq!(full.agent, "triage-bot");

    // Verify active owner is the installed Luau root.
    if let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    {
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        assert_eq!(rendered.owner.package.as_str(), "heiko-default-root");
    } else {
        panic!("expected installed Luau root");
    }

    // 2. Add a new key through the trusted native slot.
    runner.state_mut().take_workspace_events();
    click(&mut runner, "Add key");
    runner.click("agent-keys-name-input").unwrap();
    type_text(&mut runner, "slack");
    runner.click("agent-keys-value-input").unwrap();
    type_text(&mut runner, CANARY_ADD);
    assert_canary_absent(&runner, CANARY_ADD);
    runner.click("agent-keys-save").unwrap();

    let add_events = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::PluginAct {
            plugin,
            action: add_action,
            ..
        },
    ] = add_events.as_slice()
    else {
        panic!("expected single PluginAct on add, got {add_events:?}");
    };
    assert_eq!(plugin, PLUGIN_NAME);
    assert_eq!(
        *add_action,
        json!({
            "act": "set_secret",
            "agent": "triage-bot",
            "name": "slack",
            "value": CANARY_ADD
        })
    );
    assert_canary_absent(&runner, CANARY_ADD);
    assert!(
        !runner
            .state()
            .plugin_inputs
            .values()
            .any(|edit| edit.text.contains(CANARY_ADD)),
        "submitted secret must be wiped from plugin_inputs"
    );

    // Refresh catalog with slack set -> safe status only in full page & preview.
    publish_agents(
        &mut runner,
        json!([
            { "name": "github", "set": true },
            { "name": "linear", "set": false },
            { "name": "slack", "set": true }
        ]),
        json!([{ "name": "github", "set": true }]),
    );
    let refreshed = capture_view(&runner).expect("refreshed full page");
    assert!(
        refreshed
            .secrets
            .iter()
            .any(|row| row.name == "slack" && row.is_set && !row.pending)
    );
    assert_canary_absent(&runner, CANARY_ADD);

    // 3. Replace an existing key (github) through the trusted native slot.
    runner.state_mut().take_workspace_events();
    click_luau_key(&mut runner, "agent-key-set-github");
    runner.click("agent-keys-value-input").unwrap();
    type_text(&mut runner, CANARY_REPLACE);
    assert_canary_absent(&runner, CANARY_REPLACE);
    runner.click("agent-keys-save").unwrap();

    let replace_events = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::PluginAct {
            plugin,
            action: replace_action,
            ..
        },
    ] = replace_events.as_slice()
    else {
        panic!("expected single PluginAct on replace, got {replace_events:?}");
    };
    assert_eq!(plugin, PLUGIN_NAME);
    assert_eq!(
        *replace_action,
        json!({
            "act": "set_secret",
            "agent": "triage-bot",
            "name": "github",
            "value": CANARY_REPLACE
        })
    );
    assert_canary_absent(&runner, CANARY_REPLACE);

    // 4. Cancel entry wipes secret buffer and emits zero actions.
    publish_agents(
        &mut runner,
        json!([
            { "name": "github", "set": true },
            { "name": "slack", "set": true }
        ]),
        json!([{ "name": "github", "set": true }]),
    );
    runner.state_mut().take_workspace_events();
    click(&mut runner, "Add key");
    runner.click("agent-keys-name-input").unwrap();
    type_text(&mut runner, "pagerduty");
    runner.click("agent-keys-value-input").unwrap();
    type_text(&mut runner, CANARY_CANCEL);
    assert_canary_absent(&runner, CANARY_CANCEL);
    runner.click("agent-keys-cancel").unwrap();
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(
        !runner
            .state()
            .plugin_inputs
            .values()
            .any(|edit| edit.text.contains(CANARY_CANCEL)),
        "cancelled secret must be wiped from plugin_inputs"
    );

    // 5. Remove key requires confirmation inside the trusted native slot.
    runner.state_mut().take_workspace_events();
    click_luau_key(&mut runner, "agent-key-remove-github");
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "request_remove must open confirmation before emitting RemoveSecret"
    );
    runner.click("agent-keys-confirm-remove").unwrap();
    let remove_events = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::PluginAct {
            plugin,
            action: remove_action,
            ..
        },
    ] = remove_events.as_slice()
    else {
        panic!("expected single PluginAct on remove, got {remove_events:?}");
    };
    assert_eq!(plugin, PLUGIN_NAME);
    assert_eq!(
        *remove_action,
        json!({
            "act": "remove_secret",
            "agent": "triage-bot",
            "name": "github"
        })
    );
}

#[test]
fn client_agent_keys_rejects_agent_or_host_switch_expired_binding_and_remote_restrictions()
 {
    let mut state = workspace(1440.0);
    state.navigate_workspace(keys_route("proj-triage"));
    install_agent_keys_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));

    publish_agents(
        &mut runner,
        json!([
            { "name": "github", "set": true, "value": CANARY_INJECTED_DATA }
        ]),
        json!([{ "name": "github", "set": true }]),
    );

    // Capture a valid RequestRemove handle for triage-bot/github before switching.
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("expected installed Luau root");
    };
    let live = Arc::clone(live);
    let stale_remove = {
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        let control = rendered
            .frame
            .base_controls
            .iter()
            .find(|control| {
                matches!(
                    &rendered.frame.targets[*control],
                    Effect::AgentKeys(binding)
                        if matches!(
                            &binding.action,
                            Action::RequestRemove { agent, name }
                                if agent == "triage-bot" && name == "github"
                        )
                )
            })
            .expect("request_remove control");
        guard.registry.handle(rendered.mount, control).unwrap()
    };

    // 1. Typing a secret on triage-bot then switching to release-bot wipes buffer
    //    and emits zero events (no cross-agent save).
    runner.state_mut().take_workspace_events();
    click(&mut runner, "Add key");
    runner.click("agent-keys-name-input").unwrap();
    type_text(&mut runner, "deploy");
    runner.click("agent-keys-value-input").unwrap();
    type_text(&mut runner, CANARY_SCOPE_SWITCH);
    assert_canary_absent(&runner, CANARY_SCOPE_SWITCH);

    runner
        .state_mut()
        .navigate_workspace(keys_route("proj-release"));
    runner.invalidate();
    runner.settle();
    assert!(
        runner
            .state_mut()
            .take_workspace_events()
            .into_iter()
            .all(|ev| !matches!(ev, WorkspaceEvent::PluginAct { .. })),
        "switching agents must not emit any secret PluginAct"
    );
    assert!(
        !runner
            .state()
            .plugin_inputs
            .values()
            .any(|edit| edit.text.contains(CANARY_SCOPE_SWITCH)),
        "agent switch must wipe pending secret input"
    );
    let release_view = capture_view(&runner).expect("release-bot view");
    assert_eq!(release_view.agent, "release-bot");
    assert!(!release_view.has_entry_slot);

    // 2. Replaying expired triage-bot RequestRemove handle on release-bot emits nothing.
    runner.state_mut().take_workspace_events();
    live.lock().unwrap().activate(
        runner.state_mut(),
        stale_remove,
        Source::Pointer,
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // 3. Switching host/peer (client_scope) while typing wipes buffer and blocks mutations.
    click(&mut runner, "Add key");
    runner.click("agent-keys-name-input").unwrap();
    type_text(&mut runner, "deploy");
    runner.click("agent-keys-value-input").unwrap();
    type_text(&mut runner, CANARY_SCOPE_SWITCH);
    assert_canary_absent(&runner, CANARY_SCOPE_SWITCH);

    runner.state_mut().client_scope = Some(ClientScope {
        host: ReplicaId::from_bytes([64; 16]),
        pairing: "paired-phone".into(),
    });
    crate::shell::luau_root::reconcile_account_slices(runner.state_mut());
    runner.invalidate();
    runner.settle();
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(
        !runner
            .state()
            .plugin_inputs
            .values()
            .any(|edit| edit.text.contains(CANARY_SCOPE_SWITCH)),
        "host/peer switch must wipe pending secret input"
    );
    let remote_view = capture_view(&runner).expect("remote view");
    assert!(!remote_view.can_manage);
    assert!(remote_view.offline_reason.is_some());
    assert!(!remote_view.has_entry_slot);
    assert_canary_absent(&runner, CANARY_INJECTED_DATA);

    // 4. Phone preview cannot manage host agent keys.
    runner.state_mut().client_scope = None;
    runner.state_mut().phone_preview = true;
    runner.invalidate();
    runner.settle();
    let preview_view = capture_view(&runner).expect("phone preview view");
    assert!(!preview_view.can_manage);
    assert!(preview_view.offline_reason.is_some());
    assert!(!preview_view.has_entry_slot);
}

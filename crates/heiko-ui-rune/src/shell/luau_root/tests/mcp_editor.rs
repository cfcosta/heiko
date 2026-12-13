use heiko_ui_client::mcp_editor::{Action, Mode, SavePhase, Scope};
use heiko_ui_plugin::PluginValue;
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use serde_json::json;

use super::*;
use crate::shell::luau_root::mcp_editor::{McpEditor, finish_save, record_ack};

const SECRET_CANARY: &str = "super-secret-canary-token-77319";

const MCP_EDITOR_ROOT: &str = r#"
local ui = require("heiko").ui
local mcp_editor = require("mcp-editor")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.mcp_editor then
        return mcp_editor.render(window.mcp_editor, nav, children)
    end
    return ui.stack({ body })
end }
"#;

fn install_mcp_editor_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), MCP_EDITOR_ROOT.into()),
                (
                    "mcp-editor".into(),
                    include_str!(
                        "../../../../../../client/default/src/mcp-editor.luau"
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

fn seed_mcp_catalog(runner: &mut RuneScreenRunner, project: &str) {
    let state = runner.state_mut();
    let mut catalog = state.with_workspace(|ws| ws.synced.catalog.clone());
    let payload = PluginValue::from_json(json!({
        "servers": [
            {
                "name": "git",
                "defined": "settings",
                "state": "connected",
                "enabled": true,
                "entry": {
                    "url": "https://example.invalid/git",
                    "headers": { "Authorization": format!("Bearer {SECRET_CANARY}") }
                },
                "tools": []
            }
        ],
        "user_names": ["reserved-user-server"]
    }));
    catalog
        .plugin_data
        .insert("heiko-mcp".into(), payload.clone());
    if let Some(row) = catalog
        .projects
        .iter_mut()
        .find(|row| row.id.as_str() == project)
    {
        row.plugins.insert("heiko-mcp".into(), payload);
    }
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
    runner.invalidate();
    runner.settle();
}

fn plugin_acts(
    events: &[WorkspaceEvent],
) -> Vec<(&str, &serde_json::Value, Option<&str>)> {
    events
        .iter()
        .filter_map(|ev| match ev {
            WorkspaceEvent::PluginAct {
                plugin,
                action,
                request,
                ..
            } => Some((plugin.as_str(), action, request.as_deref())),
            _ => None,
        })
        .collect()
}

fn capture(runner: &RuneScreenRunner) -> McpEditor {
    runner
        .state()
        .with_workspace(|ws| McpEditor::capture(runner.state(), ws))
        .expect("mcp_editor projection")
}

fn snapshot_props(runner: &RuneScreenRunner) -> String {
    Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new("heiko-default-root"),
        None,
    )
    .0
    .props()
    .to_string()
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

fn click_key(runner: &mut RuneScreenRunner, key: &str) {
    let target = resolve_control_key(runner, key).unwrap_or_else(|| key.into());
    runner.click(&target).unwrap();
}

fn set_native_text(runner: &mut RuneScreenRunner, key: &str, value: &str) {
    runner.click(key).unwrap();
    // Clear any existing content (including masked/secure fields) and type the new value.
    let existing_len = runner
        .state()
        .plugin_inputs
        .values()
        .map(|edit| edit.text.chars().count())
        .max()
        .unwrap_or(0);
    for _ in 0..existing_len {
        runner.send_key(rune::KeyEvent {
            key: rune::Key::Right,
            mods: rune::Mods::default(),
        });
    }
    for _ in 0..existing_len {
        runner.send_key(rune::KeyEvent {
            key: rune::Key::Backspace,
            mods: rune::Mods::default(),
        });
    }
    if !value.is_empty() {
        runner.send_key(rune::KeyEvent {
            key: rune::Key::Text(value.into()),
            mods: rune::Mods::default(),
        });
    }
    runner.settle();
}

fn setup_window(project: &str) -> RuneScreenRunner {
    let mut state = workspace(1280.);
    install_mcp_editor_root(&mut state);
    state.navigate_workspace(Route::Plugin {
        plugin: "heiko-mcp".into(),
        page: "servers".into(),
        params: [("project".into(), project.into())].into(),
    });
    let mut runner = RuneScreenRunner::new(state, (1280., 860.));
    seed_mcp_catalog(&mut runner, project);
    runner.state_mut().take_workspace_events();
    runner
}

#[test]
fn client_mcp_save_two_windows_same_name_edit_during_save_reversed_replies_and_retry()
 {
    let mut win_a = setup_window("work");
    let mut win_b = setup_window("work");

    let cap_a = capture(&win_a);
    let cap_b = capture(&win_b);
    assert_ne!(cap_a.view.window_id, cap_b.view.window_id);

    // Open Add in both windows for the same server name `temp`.
    click_key(&mut win_a, "mcp-editor-open-add");
    win_a.settle();
    click_key(&mut win_b, "mcp-editor-open-add");
    win_b.settle();

    set_native_text(&mut win_a, "mcp-editor-name-input-project.work", "temp");
    set_native_text(
        &mut win_a,
        "mcp-editor-entry-input-project.work",
        r#"{"url":"https://a.example.invalid/mcp"}"#,
    );
    set_native_text(&mut win_b, "mcp-editor-name-input-project.work", "temp");
    set_native_text(
        &mut win_b,
        "mcp-editor-entry-input-project.work",
        r#"{"url":"https://b.example.invalid/mcp"}"#,
    );

    // Confirm and submit in window A.
    click_key(&mut win_a, "mcp-editor-save");
    win_a.settle();
    assert_eq!(capture(&win_a).view.phase, SavePhase::Confirming);
    assert!(plugin_acts(&win_a.state_mut().take_workspace_events()).is_empty());

    click_key(&mut win_a, "mcp-editor-confirm-save");
    let events_a = win_a.state_mut().take_workspace_events();
    let acts_a = plugin_acts(&events_a);
    assert_eq!(acts_a.len(), 1);
    assert_eq!(acts_a[0].0, "heiko-mcp");
    assert_eq!(acts_a[0].1["act"], "add");
    assert_eq!(acts_a[0].1["name"], "temp");
    assert_eq!(acts_a[0].1["entry"]["url"], "https://a.example.invalid/mcp");
    let req_a1 = acts_a[0].2.expect("request id").to_owned();
    win_a.settle();

    // Window B is completely independent and still Idle.
    assert_eq!(capture(&win_b).view.phase, SavePhase::Idle);

    // Reject req_a1 -> window A enters Rejected and preserves its draft.
    assert!(finish_save(
        win_a.state_mut(),
        "heiko-mcp",
        &req_a1,
        Some("Could not save settings"),
    ));
    win_a.invalidate();
    win_a.settle();
    assert_eq!(
        capture(&win_a).view.phase,
        SavePhase::Rejected {
            message: "Could not save settings".into(),
        }
    );

    // Retry in window A -> emits req_a2 with a fresh request_id.
    click_key(&mut win_a, "mcp-editor-retry-save");
    let retry_events = win_a.state_mut().take_workspace_events();
    let retry_acts = plugin_acts(&retry_events);
    assert_eq!(retry_acts.len(), 1);
    let req_a2 = retry_acts[0].2.expect("retry request id").to_owned();
    assert_ne!(req_a1, req_a2);
    win_a.settle();

    // Reversed/stale reply for req_a1 MUST be ignored while req_a2 is in flight.
    assert!(!finish_save(win_a.state_mut(), "heiko-mcp", &req_a1, None));
    win_a.invalidate();
    win_a.settle();
    assert!(matches!(
        capture(&win_a).view.phase,
        SavePhase::Saving { ref request_id, .. } if request_id == &req_a2
    ));

    // Edit during save in window A -> draft_version advances beyond submitted_version.
    set_native_text(
        &mut win_a,
        "mcp-editor-entry-input-project.work",
        r#"{"url":"https://a-newer.example.invalid/mcp"}"#,
    );
    assert!(finish_save(win_a.state_mut(), "heiko-mcp", &req_a2, None));
    win_a.invalidate();
    win_a.settle();

    // Newer draft MUST survive and editor stays open in Idle.
    let after_edit_save = capture(&win_a);
    assert_eq!(after_edit_save.view.mode, Some(Mode::Add));
    assert_eq!(after_edit_save.view.phase, SavePhase::Idle);

    // Meanwhile window B submits cleanly and settles on exact match.
    click_key(&mut win_b, "mcp-editor-save");
    win_b.settle();
    click_key(&mut win_b, "mcp-editor-confirm-save");
    let events_b = win_b.state_mut().take_workspace_events();
    let acts_b = plugin_acts(&events_b);
    assert_eq!(acts_b.len(), 1);
    assert_eq!(acts_b[0].1["entry"]["url"], "https://b.example.invalid/mcp");
    let req_b = acts_b[0].2.expect("window B request id").to_owned();
    win_b.settle();

    assert!(finish_save(win_b.state_mut(), "heiko-mcp", &req_b, None));
    win_b.invalidate();
    win_b.settle();
    assert_eq!(capture(&win_b).view.mode, None);
    assert_eq!(capture(&win_b).view.phase, SavePhase::Saved);
}

#[test]
fn client_mcp_save_stale_project_switch_offline_malformed_credentials_and_ack_only()
 {
    let mut runner = setup_window("work");

    // 1. Open Edit on `git` (which has SECRET_CANARY in its entry) and assert
    // zero secrets ever leak into View JSON or accessibility tree.
    click_key(&mut runner, "mcp-editor-open-edit-git");
    runner.settle();
    assert!(!snapshot_props(&runner).contains(SECRET_CANARY));
    assert!(
        !runner
            .accessibility_json()
            .to_string()
            .contains(SECRET_CANARY)
    );

    // 2. Malformed credential JSON -> safe redacted validation error, zero
    // secret echo, zero PluginAct events.
    let malformed = format!(
        r#"{{"url":"https://example.invalid/mcp","headers":{{"Authorization":"Bearer {SECRET_CANARY}"}}"#
    );
    set_native_text(
        &mut runner,
        "mcp-editor-entry-input-project.work",
        &malformed,
    );
    click_key(&mut runner, "mcp-editor-save");
    runner.settle();
    assert!(
        plugin_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );
    let invalid = capture(&runner);
    assert!(invalid.view.validation_error.is_some());
    assert!(
        !invalid
            .view
            .validation_error
            .as_deref()
            .unwrap()
            .contains(SECRET_CANARY)
    );
    assert!(!snapshot_props(&runner).contains(SECRET_CANARY));

    // Fix JSON and submit.
    set_native_text(
        &mut runner,
        "mcp-editor-entry-input-project.work",
        r#"{"url":"https://example.invalid/mcp"}"#,
    );
    click_key(&mut runner, "mcp-editor-save");
    runner.settle();
    click_key(&mut runner, "mcp-editor-confirm-save");
    let events = runner.state_mut().take_workspace_events();
    let acts = plugin_acts(&events);
    assert_eq!(acts.len(), 1);
    let req_work = acts[0].2.expect("work request id").to_owned();
    runner.settle();

    // 3. ACK-only MUST NOT settle or clear the draft.
    assert!(record_ack(runner.state_mut(), "heiko-mcp", &req_work));
    runner.invalidate();
    runner.settle();
    assert!(matches!(
        capture(&runner).view.phase,
        SavePhase::Saving { ref request_id, .. } if request_id == &req_work
    ));
    assert_eq!(
        capture(&runner).view.mode,
        Some(Mode::Edit { name: "git".into() })
    );

    // 4. Switch to Global scope, open Add, and deliver stale success for `work`.
    runner.state_mut().navigate_workspace(Route::Plugin {
        plugin: "heiko-mcp".into(),
        page: "servers".into(),
        params: Default::default(),
    });
    runner.invalidate();
    runner.settle();
    assert_eq!(capture(&runner).view.scope, Scope::Global);

    click_key(&mut runner, "mcp-editor-open-add");
    runner.settle();
    set_native_text(&mut runner, "mcp-editor-name-input-global", "global-srv");
    set_native_text(
        &mut runner,
        "mcp-editor-entry-input-global",
        r#"{"url":"https://global.example.invalid/mcp"}"#,
    );

    // Stale success for project `work` MUST NOT touch Global scope's open draft.
    assert!(finish_save(
        runner.state_mut(),
        "heiko-mcp",
        &req_work,
        None
    ));
    runner.invalidate();
    runner.settle();
    let global_cap = capture(&runner);
    assert_eq!(global_cap.view.scope, Scope::Global);
    assert_eq!(global_cap.view.mode, Some(Mode::Add));
    assert_eq!(global_cap.view.phase, SavePhase::Idle);

    // 5. Offline mode rejects Save bindings and emits zero writes.
    let online_binding = global_cap
        .view
        .bind(Action::RequestSave {
            scope: Scope::Global,
            draft_version: global_cap.view.draft_version,
            revision: global_cap.view.revision.clone(),
        })
        .expect("online request save binds");
    runner.state_mut().use_remote_legacy_pages();
    runner.state_mut().set_legacy_page_connection(false);
    runner.invalidate();
    runner.settle();
    let offline_cap = capture(&runner);
    assert!(offline_cap.view.offline);
    assert!(!offline_cap.admits(&online_binding));
    offline_cap.apply(runner.state_mut(), &online_binding);
    assert!(
        plugin_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );
}

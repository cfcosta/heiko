//! Rendered MCP server settings journeys against the host's saved configuration.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use heiko_mcp::ui::Act;
use heiko_testing::scripted::ScriptedModel;
use heiko_ui_state::{
    HostCommand,
    WorkspaceEvent,
    route::Route,
    update::HostUpdate,
};
use rune::{Key, KeyEvent, Mods};
use serde_json::{Value, json};

use crate::common::{
    host::{host_config, host_on, runtime},
    screen::{HostScreen, click_button, shows_text, type_into, type_text},
};

const PLUGIN: &str = "heiko-mcp";
const NAME_INPUT: &str = "mcp-editor-name";
const ENTRY_INPUT: &str = "mcp-editor-entry";
const SERVER_NAME: &str = "journey-test";

fn save(ui: &mut HostScreen, expected: Act, description: &str) {
    click_button(&mut ui.screen, "Save");
    click_button(&mut ui.screen, "Confirm save");
    let outgoing = ui.screen.state_mut().take_workspace_events();
    let actual: Vec<Act> = outgoing
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::Command(HostCommand::PluginAct {
                plugin,
                action,
                ..
            }) if plugin == PLUGIN => Some(
                serde_json::from_value(action.clone())
                    .expect("typed MCP action"),
            ),
            _ => None,
        })
        .collect();
    assert_eq!(actual, [expected]);
    ui.send(outgoing);
    let edit_heading = format!("Edit server · {SERVER_NAME}");
    ui.wait_for(|screen, _| {
        (shows_text(screen, SERVER_NAME)
            && shows_text(screen, "Saved MCP server configuration.")
            && !shows_text(screen, "Add server")
            && !shows_text(screen, &edit_heading))
        .then_some(())
    });
    let saved = ui
        .host
        .host_cx()
        .scoped(PLUGIN, &[])
        .settings::<heiko_mcp::config::Settings>(PLUGIN);
    assert_eq!(
        saved
            .servers
            .get(SERVER_NAME)
            .and_then(|entry| entry.get("description"))
            .and_then(Value::as_str),
        Some(description)
    );
}

fn entry(description: &str) -> Value {
    json!({ "url": "http://127.0.0.1:9", "description": description })
}

#[test]
fn saving_a_new_or_edited_server_updates_the_listing() {
    let root = tempfile::tempdir().unwrap();
    let (host, events) = host_on(ScriptedModel::new(), root.path());
    let mut ui = HostScreen::new(
        host,
        events,
        Route::Plugin {
            plugin: PLUGIN.into(),
            page: "servers".into(),
            params: Default::default(),
        },
    );
    ui.screen.state_mut().take_workspace_events();

    click_button(&mut ui.screen, "Add a server");
    type_into(&mut ui.screen, NAME_INPUT, SERVER_NAME);
    click_button(&mut ui.screen, "Save");
    assert!(ui.screen.elements().iter().any(|el| {
        el.text
            .as_deref()
            .is_some_and(|text| text.starts_with("The entry is not valid JSON"))
    }));

    let first = entry("First description");
    type_into(&mut ui.screen, ENTRY_INPUT, &first.to_string());
    save(
        &mut ui,
        Act::Add {
            name: SERVER_NAME.into(),
            entry: first,
        },
        "First description",
    );
    assert!(!shows_text(&ui.screen, "Add server"));

    click_button(&mut ui.screen, &format!("Edit {SERVER_NAME}"));
    assert!(
        ui.screen
            .state()
            .plugin_inputs
            .values()
            .any(|edit| edit.text.contains("First description"))
    );
    ui.screen.click(ENTRY_INPUT).unwrap();
    ui.screen.send_key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ..Default::default()
        },
    });
    let edited = entry("Edited description");
    type_text(&mut ui.screen, &edited.to_string());
    save(
        &mut ui,
        Act::Edit {
            name: SERVER_NAME.into(),
            expected: heiko_mcp::config::entry_hash(
                &heiko_mcp::ui::server_entry(
                    SERVER_NAME,
                    &entry("First description"),
                )
                .unwrap(),
            ),
            entry: edited,
        },
        "Edited description",
    );
    assert!(!shows_text(
        &ui.screen,
        &format!("Edit server · {SERVER_NAME}")
    ));
}

#[test]
fn mcp_editor_recovers_from_a_real_settings_write_failure() {
    use heiko_agent::agent::Agent;
    use heiko_ui::host::{Host, HostOut};

    heiko::install();
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let settings = heiko_ui::host::HostConfig::settings_in(path);
    let rt = runtime();
    let store = rt.block_on(heiko_store_sqlite::memory()).unwrap();
    let (host, events) = Host::with_agent_no_jobs(
        rt,
        Agent::new(ScriptedModel::new()).name("coder"),
        store,
        host_config(path),
    )
    .unwrap();
    let mut ui = HostScreen::new(
        host,
        events,
        Route::Plugin {
            plugin: PLUGIN.into(),
            page: "servers".into(),
            params: Default::default(),
        },
    );
    ui.screen.state_mut().take_workspace_events();

    std::fs::create_dir(&settings).unwrap();
    let original = entry("Should outlive a rejected write").to_string();
    click_button(&mut ui.screen, "Add a server");
    type_into(&mut ui.screen, NAME_INPUT, SERVER_NAME);
    type_into(&mut ui.screen, ENTRY_INPUT, &original);
    assert!(ui.screen.state_mut().take_workspace_events().is_empty());
    click_button(&mut ui.screen, "Save");
    assert!(ui.screen.state_mut().take_workspace_events().is_empty());
    click_button(&mut ui.screen, "Confirm save");
    let outgoing = ui.screen.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::Command(HostCommand::PluginAct {
            plugin,
            request: Some(request),
            ..
        }),
    ] = outgoing.as_slice()
    else {
        panic!("expected one tracked settings write");
    };
    assert_eq!(plugin, PLUGIN);
    let request = *request;
    ui.send(outgoing);
    ui.wait_for(|screen, out| {
        if let HostOut::Update(HostUpdate::PluginActionFinished(
            heiko_ui_plugin::client_surface::PluginActionFinished {
                request: id,
                error: Some(_),
                ..
            },
        )) = out
            && id == &request
        {
            assert!(shows_text(screen, "Retry save"));
            assert!(
                screen
                    .state()
                    .plugin_inputs
                    .values()
                    .any(|edit| edit.text == original)
            );
            return Some(());
        }
        None
    });
    let before = ui
        .host
        .host_cx()
        .scoped(PLUGIN, &[])
        .settings::<heiko_mcp::config::Settings>(PLUGIN);
    assert!(!before.servers.contains_key(SERVER_NAME));

    std::fs::remove_dir(&settings).unwrap();
    click_button(&mut ui.screen, "Retry save");
    ui.wait_for(|screen, out| {
        if let HostOut::Update(HostUpdate::PluginActionFinished(
            heiko_ui_plugin::client_surface::PluginActionFinished {
                request: id,
                error: None,
                ..
            },
        )) = out
        {
            assert_ne!(id, &request);
            assert!(!shows_text(screen, "Add server"));
            return Some(());
        }
        None
    });
    let saved = ui
        .host
        .host_cx()
        .scoped(PLUGIN, &[])
        .settings::<heiko_mcp::config::Settings>(PLUGIN);
    assert!(saved.servers.contains_key(SERVER_NAME));
    assert!(settings.is_file());
}

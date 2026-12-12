//! Rendered MCP server settings journeys against the host's saved configuration.

use heiko_mcp::ui::Act;
use heiko_testing::scripted::ScriptedModel;
use heiko_ui_state::{WorkspaceEvent, route::Route, update::HostUpdate};
use rune::{Key, KeyEvent, Mods};
use serde_json::{Value, json};

use crate::common::{
    host::host_on,
    screen::{HostScreen, click_button, shows_text, type_into, type_text},
};

const PLUGIN: &str = "heiko-mcp";
const NAME_INPUT: &str = "plugin-input-heiko-mcp-mcp-name.global.draft";
const ENTRY_INPUT: &str = "plugin-input-heiko-mcp-mcp-entry.global.draft";
const SERVER_NAME: &str = "journey-test";

fn save(ui: &mut HostScreen, expected: Act, description: &str) {
    click_button(&mut ui.screen, "Save");
    let outgoing = ui.screen.state_mut().take_workspace_events();
    let actual: Vec<Act> = outgoing
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == PLUGIN =>
            {
                Some(
                    serde_json::from_value(action.clone())
                        .expect("typed MCP action"),
                )
            }
            _ => None,
        })
        .collect();
    assert_eq!(actual, [expected]);
    ui.send(outgoing);
    ui.wait_for(|screen, _| {
        (shows_text(screen, description)
            && !shows_text(screen, "Add server")
            && !shows_text(screen, "Edit server"))
        .then_some(())
    });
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
    click_button(&mut ui.screen, "Save");
    assert!(ui.screen.elements().iter().any(|el| {
        el.text
            .as_deref()
            .is_some_and(|text| text.starts_with("The entry is not JSON"))
    }));

    let first = entry("First description");
    type_into(&mut ui.screen, NAME_INPUT, SERVER_NAME);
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

    click_button(&mut ui.screen, "Edit");
    assert!(ui.screen.elements().iter().any(|el| {
        el.key.as_deref() == Some(ENTRY_INPUT)
            && el
                .text
                .as_deref()
                .is_some_and(|text| text.contains("First description"))
    }));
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
            entry: edited,
        },
        "Edited description",
    );
    assert!(!shows_text(&ui.screen, "Edit server"));
}

#[test]
fn mcp_editor_recovers_from_a_real_settings_write_failure() {
    use heiko_agent::agent::Agent;
    use heiko_ui::{
        accounts::Credentials,
        host::{Host, HostConfig, HostOut},
    };

    heiko::install();
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let settings = path.join("models.json");
    std::fs::create_dir(&settings).unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let (host, events) = Host::with_agent_no_jobs(
        runtime,
        Agent::new(ScriptedModel::new()).name("coder"),
        store,
        HostConfig {
            credentials: Credentials::new(path.join("config")),
            model: Some("gpt-6-luna".into()),
            store: path.join("runs.db"),
            repos: path.join("repos"),
            settings: settings.clone(),
            project_list: path.join("projects.json"),
            home: Some(path.join("home")),
            services: Default::default(),
        },
    );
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

    let original = entry("Should outlive a rejected write");
    click_button(&mut ui.screen, "Add a server");
    type_into(&mut ui.screen, NAME_INPUT, SERVER_NAME);
    type_into(&mut ui.screen, ENTRY_INPUT, &original.to_string());
    assert!(ui.screen.state_mut().take_workspace_events().is_empty());
    click_button(&mut ui.screen, "Save");
    let outgoing = ui.screen.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::PluginAct {
            plugin,
            request: Some(request),
            ..
        },
    ] = outgoing.as_slice()
    else {
        panic!("expected one tracked settings write");
    };
    assert_eq!(plugin, PLUGIN);
    let request = request.clone();
    ui.send(outgoing);
    ui.wait_for(|screen, out| {
        if let HostOut::Update(HostUpdate::PluginActionFinished {
            request: id,
            error: Some(_),
            ..
        }) = out
            && id == &request
        {
            assert!(shows_text(screen, "Retry save"));
            assert!(screen.elements().iter().any(|el| {
                el.key.as_deref() == Some(ENTRY_INPUT)
                    && el.text.as_deref() == Some(&original.to_string())
            }));
            return Some(());
        }
        None
    });
    let before = ui
        .host
        .host_cx()
        .settings::<heiko_mcp::config::Settings>(PLUGIN);
    assert!(!before.servers.contains_key(SERVER_NAME));

    std::fs::remove_dir(&settings).unwrap();
    click_button(&mut ui.screen, "Retry save");
    ui.wait_for(|screen, out| {
        if let HostOut::Update(HostUpdate::PluginActionFinished {
            request: id,
            error: None,
            ..
        }) = out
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
        .settings::<heiko_mcp::config::Settings>(PLUGIN);
    assert!(saved.servers.contains_key(SERVER_NAME));
    assert!(settings.is_file());
}

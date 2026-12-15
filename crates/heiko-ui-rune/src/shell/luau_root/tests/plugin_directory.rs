use heiko_ui_state::{catalog::SlotInfo, models::ModelChoice};
use serde_json::json;

use super::{harness::*, *};

fn inventory(digest: &str) -> Catalog {
    let mut catalog = Catalog {
        projects: vec![Project::new("work", "Work layout", [])],
        slots: vec![SlotInfo {
            name: "heiko.provider".into(),
            candidates: vec!["provider-one".into(), "provider-two".into()],
        }],
        ..Catalog::default()
    };
    catalog.models.settings.set_default(
        "coder",
        ModelChoice::new(
            "model-to-keep",
            heiko_ui_state::models::Effort::Medium,
        ),
    );
    catalog.plugin_data.insert("heiko-luau-plugins".into(), heiko_ui_plugin::PluginValue::from_json(json!({
        "plugins": [
            {
                "name": "waiting-plugin", "version": "1.0.0", "approval_digest": digest,
                "standing": { "state": "waiting", "grown": ["ui"] }
            },
            {
                "name": "disabled-override", "version": "1.0.0", "built_in": true, "overrides_built_in": true,
                "standing": { "state": "disabled" }
            },
        ],
    })));
    catalog
}

#[test]
fn client_plugins_directory_rejects_a_stale_card_and_keeps_role_choice_separate()
 {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("directory-fixture"),
            [
                ("client".into(), r#"
local ui = require("heiko").ui
local directory = require("plugin-directory")
return ui.root { id = "window", render = function(window, nav, body)
    if not window.plugin_directory then return body end
    return directory.render(window.plugin_directory, window.virtual_lists["plugin-directory"], nav, nil)
end }
"#.into()),
                ("plugin-directory".into(), include_str!("../../../../../../client/default/src/plugin-directory.luau").into()),
            ].into(),
        ),
        "client".into(),
    ).unwrap();
    let mut state = workspace(1440.0);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(inventory("before"))),
        0,
    );
    state.apply(ShellAction::Navigate(crate::ShellRoute::Plugins));
    let (input, _) = Input::capture(
        &state,
        (1440.0, 900.0),
        None,
        &root.identity().package,
        None,
    );
    root.render(&input.props())
        .unwrap_or_else(|failure| panic!("{failure}"));
    state.install_local_root(root).unwrap();
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    let live = live_root(&runner);
    let stale = {
        let live = live.lock().unwrap();
        let rendered = live.rendered.as_ref().unwrap();
        assert_eq!(rendered.owner.package.as_str(), "directory-fixture");
        assert_eq!(rendered.owner.contribution.as_str(), "window");
        let control = rendered.frame.base_controls.iter().find(|control| {
            matches!(
                &rendered.frame.targets[*control],
                Effect::Dispatch(value)
                    if value.get("kind").and_then(serde_json::Value::as_str)
                        == Some("plugin_directory_set_enabled")
                        && value.get("enabled").and_then(serde_json::Value::as_bool)
                            == Some(false)
            )
        }).unwrap();
        live.registry.handle(rendered.mount, control).unwrap()
    };

    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(inventory("replacement"))),
        0,
    );
    runner.state_mut().take_workspace_events();
    live.lock()
        .unwrap()
        .activate(runner.state_mut(), stale, Source::Pointer);
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert_eq!(route(runner.state()), Route::Plugins);
    assert!(
        runner
            .state()
            .plugins
            .iter()
            .find(|plugin| plugin.name == "waiting-plugin")
            .unwrap()
            .enabled
    );

    runner.resize(390.0, 844.0);
    click(&mut runner, "provider-two");
    let actions = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::Ui {
            event,
            class_a: Some(_),
        },
    ] = actions.as_slice()
    else {
        panic!("role produced {actions:?}");
    };
    assert_eq!(event.plugin, "heiko.slots");
    assert_eq!(event.key, "heiko.provider");
    assert_eq!(event.value, Some(json!("provider-two")));
    assert_eq!(route(runner.state()), Route::Plugins);
    assert!(
        runner
            .state()
            .plugins
            .iter()
            .find(|plugin| plugin.name == "waiting-plugin")
            .unwrap()
            .enabled
    );
    assert!(runner.state().plugins.iter().any(|plugin| plugin.name == "disabled-override" && !plugin.enabled));
    runner.state().with_workspace(|workspace| {
        assert_eq!(
            workspace
                .synced
                .catalog
                .models
                .settings
                .defaults
                .iter()
                .find(|(agent, _)| agent == "coder")
                .unwrap()
                .1
                .model,
            "model-to-keep"
        );
    });
}

#[test]
fn client_plugins_directory_renders_desktop_two_pane_split_with_groups_and_counts()
 {
    let mut catalog = Catalog {
        projects: vec![Project::new("work", "Work layout", [])],
        slots: vec![SlotInfo {
            name: "heiko.provider".into(),
            candidates: vec!["heiko-chatgpt".into(), "heiko-google".into()],
        }],
        plugins: vec![
            heiko_ui_plugin::PluginInfo {
                name: "heiko-agents".into(),
                description: "Agents, each a conversation of its own".into(),
                group: heiko_ui_plugin::Group::Tools,
                ..Default::default()
            },
            heiko_ui_plugin::PluginInfo {
                name: "heiko-direnv".into(),
                description: "Loads project direnv environments".into(),
                group: heiko_ui_plugin::Group::Environment,
                ..Default::default()
            },
            heiko_ui_plugin::PluginInfo {
                name: "heiko-decide".into(),
                description: "Decision helper".into(),
                group: heiko_ui_plugin::Group::App,
                ..Default::default()
            },
        ],
        ..Catalog::default()
    };
    catalog.plugin_data.insert(
        "heiko-luau-plugins".into(),
        heiko_ui_plugin::PluginValue::from_json(json!({
            "plugins": [
                {
                    "name": "my-helper",
                    "description": "Custom helper",
                    "version": "1.0.0",
                    "approval_digest": "digest-1",
                    "standing": { "state": "active" }
                }
            ]
        })),
    );

    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("directory-split-fixture"),
            [
                (
                    "client".into(),
                    r#"
local ui = require("heiko").ui
local directory = require("plugin-directory")
return ui.root { id = "window", render = function(window, nav, body, children)
    if not window.plugin_directory then return body end
    return directory.render(window.plugin_directory, window.virtual_lists["plugin-directory"], nav, nil, window, children)
end }
"#
                    .into(),
                ),
                (
                    "plugin-directory".into(),
                    include_str!("../../../../../../client/default/src/plugin-directory.luau")
                        .into(),
                ),
            ]
            .into(),
        ),
        "client".into(),
    )
    .unwrap();

    let mut state = workspace(1440.0);
    state.window_size = (1440.0, 900.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
    state.apply(ShellAction::Navigate(crate::ShellRoute::Plugins));

    let view = state
        .with_workspace(|ws| {
            super::super::plugin_directory::Index::capture(&state, ws)
                .map(|index| index.view(None))
        })
        .expect("plugin directory view");
    assert_eq!(view.built_in_count, 3);
    assert_eq!(view.user_count, 1);
    assert!(!view.compact);

    let headings: Vec<&str> = view
        .rows
        .iter()
        .filter_map(|row| match &row.item {
            heiko_ui_client::plugin_directory::Item::Heading { label } => {
                Some(label.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        headings,
        vec![
            "Roles",
            "heiko.provider",
            "Tools",
            "Environment",
            "App",
            "Luau plugins"
        ]
    );

    let selected_packages: Vec<&str> = view
        .rows
        .iter()
        .filter_map(|row| match &row.item {
            heiko_ui_client::plugin_directory::Item::Package {
                name,
                selected: true,
                ..
            } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(selected_packages, vec!["heiko-agents"]);

    state.install_local_root(root).unwrap();
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.settle();

    for expected in [
        "Plugins",
        "Built in",
        "3",
        "Your own",
        "Roles",
        "heiko.provider",
        "Tools",
        "Environment",
        "App",
        "Luau plugins",
        "heiko-agents",
        "Agents, each a conversation of its own",
        "Select a plugin to view its settings.",
        "Write a plugin",
    ] {
        assert!(
            has_text_substr(&runner, expected),
            "expected desktop 2-pane split to render {expected:?}"
        );
    }

    // Compact viewport drops the desktop rail header and switches to compact single-column layout.
    runner.resize(390.0, 844.0);
    runner.settle();
    assert!(!has_text_substr(&runner, "Built in"));
    assert!(has_text_substr(&runner, "heiko-agents"));
    assert!(has_text_substr(&runner, "Write a plugin"));
}

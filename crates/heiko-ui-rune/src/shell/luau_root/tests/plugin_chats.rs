use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::plugin_chats::Action;
use heiko_ui_plugin::{PluginInfo, PluginValue, ProjectId};
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;
use crate::state::ShellAction;

const PLUGIN_CHATS_ROOT: &str = r#"
local ui = require("heiko").ui
local plugin_details = require("plugin-details")
local plugin_chats = require("plugin-chats")
return ui.root { id = "window", render = function(window, nav, body, children)
    local items = {}
    if window.plugin_details then
        table.insert(items, plugin_details.render(window.plugin_details, window, nav, children))
    elseif window.plugin_chats then
        local piece = plugin_chats.render(window.plugin_chats, window, nav)
        if piece then
            table.insert(items, piece)
        end
    end
    if #items > 0 then
        return ui.stack(items)
    end
    return ui.stack({ body })
end }
"#;

fn install_plugin_chats_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("plugin-chats-fixture"),
            [
                ("client".into(), PLUGIN_CHATS_ROOT.into()),
                (
                    "plugin-details".into(),
                    include_str!(
                        "../../../../../../client/default/src/plugin-details.luau"
                    )
                    .into(),
                ),
                (
                    "plugin-chats".into(),
                    include_str!(
                        "../../../../../../client/default/src/plugin-chats.luau"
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

fn sample_catalog(
    own_project: Option<&str>,
    has_manager_access: bool,
    own_hidden: bool,
) -> Catalog {
    let mut own = Project::new("plugins-ws", "Plugins", []);
    own.hidden = own_hidden;
    let mut catalog = Catalog {
        agent: "coder".into(),
        agent_source: Some(
            "/home/alice/.config/heiko/agent-secret-cfg.toml".into(),
        ),
        projects: vec![
            Project::new("acme-app", "Acme", []),
            Project::new("acme-api", "Acme API", []),
            own,
        ],
        repos: vec![
            Repo::new("heiko-plugins", "/home/alice/secret/heiko-plugins")
                .in_project("plugins-ws"),
        ],
        ..Catalog::default()
    };
    if has_manager_access {
        catalog.plugins.push(PluginInfo {
            name: "heiko-luau-plugins".into(),
            description: "Luau plugins".into(),
            ui: true,
            ..Default::default()
        });
    }
    let overview: Value = json!({
        "own_project": own_project,
        "plugins": [
            {
                "name": "todo-helper",
                "description": "Tracks todos",
                "version": "1.0.0",
                "standing": { "state": "active" },
                "keeps_earlier": false,
                "tests": [
                    { "file": "tests/todo.luau", "name": "adds item", "passed": true }
                ]
            }
        ]
    });
    catalog.plugin_data.insert(
        "heiko-luau-plugins".into(),
        PluginValue::from_json(overview),
    );
    catalog
}

fn make_run(id: &str, project: &str, title: &str, live: bool) -> RunView {
    let mut run = RunView::new(RunId(id.into()), title, "coder", "gpt-6.2-sol");
    run.project = ProjectId(project.into());
    run.status = if live {
        RunStatus::Running
    } else {
        RunStatus::Interrupted
    };
    run
}

fn overview_route() -> Route {
    Route::Plugin {
        plugin: "heiko-luau-plugins".into(),
        page: "luau-plugins".into(),
        params: BTreeMap::new(),
    }
}

fn entry_route(entry: &str) -> Route {
    Route::Plugin {
        plugin: "heiko-luau-plugins".into(),
        page: "luau-plugins".into(),
        params: BTreeMap::from([("entry".into(), entry.into())]),
    }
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

fn click_control(runner: &mut RuneScreenRunner, key: &str) {
    let id = client_control_id(runner, key)
        .unwrap_or_else(|| panic!("missing client control {key:?}"));
    runner.click(&id).unwrap();
}

fn all_visible_text(runner: &RuneScreenRunner) -> Vec<String> {
    runner
        .elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .flat_map(|el| [el.text, el.label].into_iter().flatten())
        .collect()
}

#[test]
fn client_plugin_chats_switches_scope_opens_existing_chat_and_starts_write_plugin()
 {
    for (width, height) in [(1440.0, 900.0), (390.0, 844.0)] {
        let mut state = workspace(width);
        state.window_size = (width, height);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(sample_catalog(
                Some("plugins-ws"),
                true,
                false,
            ))),
            1,
        );
        state.apply_host_update(
            &HostUpdate::Run(Box::new(make_run(
                "plugin-chat-1",
                "plugins-ws",
                "Build todo plugin",
                false,
            ))),
            2,
        );
        state.apply_host_update(
            &HostUpdate::Run(Box::new(make_run(
                "other-run-1",
                "acme-app",
                "Unrelated app run",
                true,
            ))),
            3,
        );

        // Seed an existing draft in `acme-app` to prove Write a plugin never
        // overwrites another project's draft.
        state.apply(ShellAction::SelectProject("acme-app".into()));
        state.navigate_workspace(Route::NewRun);
        state.set_composer_text("keep my acme draft");

        state.navigate_workspace(entry_route("todo-helper"));
        install_plugin_chats_root(&mut state);

        let mut runner = RuneScreenRunner::new(state, (width, height));
        runner.settle();

        // Confirm active Luau owner.
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected installed Luau root");
        };
        {
            let guard = live.lock().unwrap();
            let rendered = guard.rendered.as_ref().expect("rendered frame");
            assert_eq!(rendered.owner.package.as_str(), "plugin-chats-fixture");
            assert_eq!(rendered.owner.contribution.as_str(), "window");
        }

        // Detail page omits `own_project` from scopes and distinguishes similar
        // project names (`Acme` vs `Acme API`) by exact opaque `project_id`.
        let detail_capture = runner
            .state()
            .with_workspace(super::super::plugin_chats::PluginChats::capture)
            .expect("detail plugin_chats projection");
        let scope_ids: Vec<&str> = detail_capture
            .view
            .scopes
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(scope_ids, vec!["", "acme-app", "acme-api"]);
        assert!(!scope_ids.contains(&"plugins-ws"));

        click_control(&mut runner, "plugin-scope-acme-api");
        runner.settle();
        assert_eq!(
            route(runner.state()),
            Route::Plugin {
                plugin: "heiko-luau-plugins".into(),
                page: "luau-plugins".into(),
                params: BTreeMap::from([
                    ("entry".into(), "todo-helper".into()),
                    ("scope".into(), "acme-api".into()),
                ]),
            }
        );

        // Return to overview and verify only plugin workspace chats appear.
        runner.state_mut().navigate_workspace(overview_route());
        runner.settle();
        let overview_capture = runner
            .state()
            .with_workspace(super::super::plugin_chats::PluginChats::capture)
            .expect("overview plugin_chats projection");
        assert_eq!(overview_capture.view.chats.len(), 1);
        assert_eq!(overview_capture.view.chats[0].run_id, "plugin-chat-1");
        assert_eq!(overview_capture.view.chats[0].title, "Build todo plugin");

        // Open existing plugin chat.
        click_control(&mut runner, "plugin-chat-plugin-chat-1");
        runner.settle();
        assert_eq!(
            route(runner.state()),
            Route::Run(RunId("plugin-chat-1".into()))
        );

        // Return to overview and start writing a plugin.
        runner.state_mut().navigate_workspace(overview_route());
        runner.settle();
        runner.state_mut().take_workspace_events();

        click_control(&mut runner, "plugin-chats-write");
        runner.settle();

        assert_eq!(route(runner.state()), Route::NewRun);
        assert_eq!(
            runner
                .state()
                .with_workspace(|ws| ws.active_project_id())
                .as_ref()
                .map(|id| id.as_str()),
            Some("plugins-ws")
        );
        assert_eq!(runner.state().composer_text(), "/plugin ");

        // No auto-publish or unsolicited run launch.
        let events = runner.state_mut().take_workspace_events();
        assert!(
            events.iter().all(|ev| !matches!(
                ev,
                WorkspaceEvent::NewRun { .. }
                    | WorkspaceEvent::PluginAct { .. }
            )),
            "Write a plugin must not auto-launch or auto-publish: {events:?}"
        );

        // Switching back to `acme-app` proves its draft was never overwritten.
        runner
            .state_mut()
            .apply(ShellAction::SelectProject("acme-app".into()));
        runner.state_mut().navigate_workspace(Route::NewRun);
        assert_eq!(runner.state().composer_text(), "keep my acme draft");
    }
}

#[test]
fn client_plugin_chats_rejects_removed_workspace_revoked_access_and_delayed_actions()
 {
    let mut state = workspace(1440.0);
    state.window_size = (1440.0, 900.0);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(sample_catalog(
            Some("plugins-ws"),
            true,
            false,
        ))),
        1,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run(
            "plugin-chat-1",
            "plugins-ws",
            "Build todo plugin",
            false,
        ))),
        2,
    );
    state.navigate_workspace(overview_route());
    install_plugin_chats_root(&mut state);

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.settle();

    let initial = runner
        .state()
        .with_workspace(super::super::plugin_chats::PluginChats::capture)
        .expect("initial plugin_chats");

    // Private workspace path and agent config MUST NOT leak into View JSON or
    // rendered text.
    let serialized = serde_json::to_string(&initial.view).unwrap();
    let visible = all_visible_text(&runner).join("\n");
    for forbidden in [
        "/home/alice/secret/heiko-plugins",
        "agent-secret-cfg.toml",
        "plugins-ws",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "private host value leaked into View: {forbidden:?} in {serialized}"
        );
        assert!(
            !visible.contains(forbidden),
            "private host value leaked into UI: {forbidden:?} in {visible}"
        );
    }

    let write_binding = initial
        .view
        .bind(Action::WritePlugin {})
        .expect("initial write binding");
    let open_binding = initial
        .view
        .bind(Action::OpenChat {
            run_id: "plugin-chat-1".into(),
        })
        .expect("initial open chat binding");

    // 1. Remove workspace after menu opens -> both WritePlugin and OpenChat
    //    must be rejected with zero side effects.
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(sample_catalog(None, true, false))),
        3,
    );
    runner.state_mut().take_workspace_events();
    let after_remove = runner
        .state()
        .with_workspace(super::super::plugin_chats::PluginChats::capture)
        .unwrap();
    assert!(!after_remove.view.workspace_available);
    assert!(!after_remove.admits(&write_binding));
    assert!(!after_remove.admits(&open_binding));
    after_remove.apply(runner.state_mut(), &write_binding);
    assert_eq!(route(runner.state()), overview_route());
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // 2. Revoke manager access after menu opens -> WritePlugin rejected.
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(sample_catalog(
            Some("plugins-ws"),
            false,
            false,
        ))),
        4,
    );
    let after_revoke = runner
        .state()
        .with_workspace(super::super::plugin_chats::PluginChats::capture)
        .unwrap();
    assert!(!after_revoke.view.can_write_plugin);
    assert!(!after_revoke.admits(&write_binding));
    after_revoke.apply(runner.state_mut(), &write_binding);
    assert_eq!(route(runner.state()), overview_route());
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // 3. Delayed action after user moved away and started typing elsewhere
    //    MUST NOT redirect or overwrite their draft.
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(sample_catalog(
            Some("plugins-ws"),
            true,
            false,
        ))),
        5,
    );
    let fresh_before_leave = runner
        .state()
        .with_workspace(super::super::plugin_chats::PluginChats::capture)
        .unwrap();
    let delayed_write = fresh_before_leave
        .view
        .bind(Action::WritePlugin {})
        .unwrap();

    runner
        .state_mut()
        .apply(ShellAction::SelectProject("acme-app".into()));
    runner.state_mut().navigate_workspace(Route::NewRun);
    runner
        .state_mut()
        .set_composer_text("typing in another project");
    runner.state_mut().take_workspace_events();

    fresh_before_leave.apply(runner.state_mut(), &delayed_write);
    assert_eq!(route(runner.state()), Route::NewRun);
    assert_eq!(
        runner
            .state()
            .with_workspace(|ws| ws.active_project_id())
            .as_ref()
            .map(|id| id.as_str()),
        Some("acme-app")
    );
    assert_eq!(runner.state().composer_text(), "typing in another project");
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

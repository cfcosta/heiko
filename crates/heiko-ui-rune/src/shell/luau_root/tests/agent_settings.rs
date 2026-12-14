use std::collections::BTreeMap;

use heiko_ui_client::agent_settings::{Action, Field};
use heiko_ui_plugin::PluginValue;
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;

const AGENT_SETTINGS_ROOT: &str = r#"
local ui = require("heiko").ui
local agent_settings = require("agent-settings")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.agent_settings then
        return agent_settings.render(window.agent_settings, window, nav)
    end
    return ui.stack({ body })
end }
"#;

const LONG_MODEL: &str =
    "provider-namespace/very-long-reasoning-model-identifier-2026-preview";

fn install_agent_settings_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), AGENT_SETTINGS_ROOT.into()),
                (
                    "agent-settings".into(),
                    include_str!(
                        "../../../../../../client/default/src/agent-settings.luau"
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

fn settings_route(project: Option<&str>) -> Route {
    let mut params = BTreeMap::new();
    if let Some(project) = project {
        params.insert("project".to_owned(), project.to_owned());
    }
    Route::Plugin {
        plugin: "heiko-agents".to_owned(),
        page: "settings".to_owned(),
        params,
    }
}

fn make_catalog(
    models: &[&str],
    default_model: &str,
    global_settings: Option<Value>,
    project_settings: Option<(&str, Value)>,
) -> Catalog {
    let mut catalog = Catalog::default();
    catalog.projects.push(Project::new("heiko", "heiko", []));
    catalog
        .projects
        .push(Project::new("agent-proj", "agent-proj", []));
    catalog.plugin_data.insert(
        "heiko-agents".to_owned(),
        PluginValue::from_json(json!({
            "agents": [],
            "models": models,
            "default_model": default_model,
        })),
    );
    if let Some(settings) = global_settings {
        catalog.plugin_settings.insert(
            "heiko-agents".to_owned(),
            PluginValue::from_json(settings),
        );
    }
    if let Some((project, settings)) = project_settings {
        catalog
            .project_plugin_settings
            .entry(project.to_owned())
            .or_default()
            .insert(
                "heiko-agents".to_owned(),
                PluginValue::from_json(settings),
            );
    }
    catalog
}

fn choice_handle(live: &Mutex<Live>, key: &str) -> Handle {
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
        .unwrap_or_else(|| panic!("missing agent settings control {key:?}"))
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
    project: Option<&str>,
    catalog: Catalog,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = RuneShellState::new_workspace(width);
    state.window_size = (width, 900.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    state.navigate_workspace(settings_route(project));
    state.take_workspace_events();
    install_agent_settings_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("agent settings root should be installed");
    };
    let live = live.clone();
    (runner, live)
}

#[test]
fn client_agent_settings_selects_every_offered_choice_and_preserves_neighbors()
{
    let models = ["gpt-6-luna", "gpt-6.2-sol", LONG_MODEL];
    let initial_settings = json!({
        "model": "gpt-6-luna",
        "effort": "low",
        "daily_cap": 1_000_000_u64,
        "window_secs": 30_u64,
        "extra_today": 123_456_u64,
        "extra_day": "2026-12-13",
    });

    for width in [1440.0_f32, 390.0_f32] {
        let mut stored = initial_settings.clone();
        let catalog =
            make_catalog(&models, "gpt-6-luna", Some(stored.clone()), None);
        let (mut runner, live) = setup_runner(width, None, catalog);
        assert!(runner.overflow_boxes().is_empty(), "width={width}");

        // Headless Rune owner is heiko-default-root/window without legacy adapter.
        assert!(has_key(&runner, "luau-window-root"));
        assert!(!has_key(&runner, "legacy-root-body"));
        match runner.root() {
            Choice::Installed(id) => {
                assert_eq!(id.package.as_str(), "heiko-default-root");
                assert_eq!(id.contribution.as_str(), "window");
            }
            Choice::Bundled => panic!("expected installed default root"),
        }

        // Verify all 4 row titles and captions match pane.rs.
        for expected in [
            "Model",
            "What its turns run on.",
            "Effort",
            "How hard each turn thinks.",
            "Most it may use a day",
            "At the cap it stops until tomorrow, or until you allow more.",
            "Gather events for",
            "An event waits this long for others, so a burst is one turn.",
        ] {
            assert!(
                has_text(&runner, expected),
                "missing text {expected:?} at width={width}"
            );
        }

        let initial_view = runner.state().with_workspace(|ws| {
            crate::shell::luau_root::agent_settings::AgentSettings::capture(
                runner.state(),
                ws,
            )
            .expect("agent settings projection")
            .view
        });
        assert_eq!(initial_view.rows.len(), 4);

        let mut seq = 2_u64;
        for row in &initial_view.rows {
            for choice in &row.choices {
                let control_key = format!(
                    "agent-settings-{}-{}",
                    row.field.as_str(),
                    choice.id
                );
                let handle = choice_handle(&live, &control_key);
                live.lock().unwrap().press(runner.state_mut(), handle);

                let events = runner.state_mut().take_workspace_events();
                assert_eq!(
                    events.len(),
                    1,
                    "selecting {}={} must emit exactly one event",
                    row.field.as_str(),
                    choice.id
                );
                let WorkspaceEvent::PluginSettings {
                    plugin,
                    project,
                    settings: Some(next_settings),
                } = &events[0]
                else {
                    panic!("expected PluginSettings, got {events:?}");
                };
                assert_eq!(plugin, "heiko-agents");
                assert_eq!(project, &None);

                // Neighboring fields are unchanged.
                for neighbor in [
                    "model",
                    "effort",
                    "daily_cap",
                    "window_secs",
                    "extra_today",
                    "extra_day",
                ] {
                    if neighbor != row.field.as_str() {
                        assert_eq!(
                            next_settings.get(neighbor),
                            stored.get(neighbor),
                            "neighbor {neighbor} drifted when changing {}",
                            row.field.as_str()
                        );
                    }
                }
                let expected_value = match row.field {
                    Field::Model | Field::Effort => json!(choice.value),
                    Field::DailyCap | Field::WindowSecs => {
                        json!(choice.value.parse::<u64>().unwrap())
                    }
                };
                assert_eq!(
                    next_settings.get(row.field.as_str()),
                    Some(&expected_value)
                );

                // Persist updated settings back into Catalog and verify active marker.
                stored = next_settings.clone();
                let updated = make_catalog(
                    &models,
                    "gpt-6-luna",
                    Some(stored.clone()),
                    None,
                );
                runner.state_mut().apply_host_update(
                    &HostUpdate::Catalog(Box::new(updated)),
                    seq,
                );
                seq += 1;
                runner.invalidate();
                runner.settle();
                assert!(
                    runner.overflow_boxes().is_empty(),
                    "overflow at width={width} after {}={}",
                    row.field.as_str(),
                    choice.id
                );
                assert!(
                    has_text(&runner, &format!("✓ {}", choice.label)),
                    "expected active marker for {}={} at width={width}",
                    row.field.as_str(),
                    choice.label
                );
            }
        }

        // Refresh model list and verify new offered models replace old ones.
        let refreshed = make_catalog(
            &["gpt-6.3-nova", "claude-4.5-sonnet"],
            "gpt-6.3-nova",
            Some(json!({
                "model": "gpt-6.3-nova",
                "effort": "high",
                "daily_cap": 5_000_000_u64,
                "window_secs": 300_u64,
            })),
            None,
        );
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::Catalog(Box::new(refreshed)), seq);
        runner.invalidate();
        runner.settle();
        assert!(runner.overflow_boxes().is_empty(), "width={width}");
        assert!(has_control(&live, "agent-settings-model-gpt-6.3-nova"));
        assert!(has_control(&live, "agent-settings-model-claude-4.5-sonnet"));
        assert!(!has_control(&live, "agent-settings-model-gpt-6-luna"));
        assert!(has_text(&runner, "✓ gpt-6.3-nova"));
    }

    // Verify project-scoped settings emit `project: Some("agent-proj")`.
    let project_catalog = make_catalog(
        &models,
        "gpt-6-luna",
        Some(initial_settings.clone()),
        Some((
            "agent-proj",
            json!({
                "model": "gpt-6.2-sol",
                "effort": "medium",
                "daily_cap": 500_000_u64,
                "window_secs": 60_u64,
            }),
        )),
    );
    let (mut runner, live) =
        setup_runner(1440.0, Some("agent-proj"), project_catalog);
    let handle = choice_handle(&live, "agent-settings-effort-high");
    live.lock().unwrap().press(runner.state_mut(), handle);
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    let WorkspaceEvent::PluginSettings {
        plugin,
        project,
        settings: Some(saved),
    } = &events[0]
    else {
        panic!("expected project PluginSettings, got {events:?}");
    };
    assert_eq!(plugin, "heiko-agents");
    assert_eq!(project.as_deref(), Some("agent-proj"));
    assert_eq!(saved["effort"], json!("high"));
    assert_eq!(saved["model"], json!("gpt-6.2-sol"));
    assert_eq!(saved["daily_cap"], json!(500_000_u64));
    assert_eq!(saved["window_secs"], json!(60_u64));
}

#[test]
fn client_agent_settings_rejects_unknown_field_unavailable_choice_and_stale_failure()
 {
    // 1. Unknown field is rejected by the closed Action schema.
    let unknown: Result<Action, _> = serde_json::from_str(
        r#"{"kind":"select","field":"nope","choice_id":"1"}"#,
    );
    assert!(unknown.is_err());

    let catalog = make_catalog(
        &["gpt-6-luna", "gpt-6.2-sol"],
        "gpt-6-luna",
        Some(json!({
            "model": "gpt-6-luna",
            "effort": "medium",
            "daily_cap": 1_000_000_u64,
            "window_secs": 30_u64,
        })),
        None,
    );
    let (mut runner, live) = setup_runner(1440.0, None, catalog);

    // 2. Unavailable choice cannot bind on the current projection.
    let projected = runner.state().with_workspace(|ws| {
        crate::shell::luau_root::agent_settings::AgentSettings::capture(
            runner.state(),
            ws,
        )
        .expect("agent settings projection")
    });
    assert!(
        projected
            .view
            .bind(Action::Select {
                field: Field::Model,
                choice_id: "removed-model".into(),
            })
            .is_none()
    );
    assert!(
        projected
            .view
            .bind(Action::Select {
                field: Field::DailyCap,
                choice_id: "42".into(),
            })
            .is_none()
    );

    // 3. Stale handle after model list refresh removes the choice emits nothing.
    let stale_model = choice_handle(&live, "agent-settings-model-gpt-6.2-sol");
    let refreshed = make_catalog(
        &["gpt-6-luna", "gpt-6.3-nova"],
        "gpt-6-luna",
        Some(json!({
            "model": "gpt-6-luna",
            "effort": "medium",
            "daily_cap": 1_000_000_u64,
            "window_secs": 30_u64,
        })),
        None,
    );
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Catalog(Box::new(refreshed)), 2);
    live.lock().unwrap().press(runner.state_mut(), stale_model);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale unavailable model handle must not emit PluginSettings"
    );

    runner.invalidate();
    runner.settle();
    assert!(has_text(&runner, "✓ gpt-6-luna"));
    assert!(has_text(&runner, "✓ medium"));

    // 4. Stale failure for another change does not mutate state, emit actions,
    //    or clobber the valid selection.
    runner.state_mut().apply_host_update(
        &HostUpdate::PluginActionFinished {
            plugin: "heiko-agents".to_owned(),
            request: "unrelated-change-99".to_owned(),
            error: Some("stale failure for another change".to_owned()),
        },
        3,
    );
    runner.invalidate();
    runner.settle();
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale failure must not trigger any action"
    );
    assert!(
        !has_text(&runner, "stale failure for another change"),
        "stale failure from another change must not overwrite settings view"
    );
    assert!(has_text(&runner, "✓ gpt-6-luna"));
    assert!(has_text(&runner, "✓ medium"));

    // 5. Scope change invalidates handles captured on the previous scope.
    let global_effort = choice_handle(&live, "agent-settings-effort-high");
    runner
        .state_mut()
        .navigate_workspace(settings_route(Some("agent-proj")));
    runner.state_mut().take_workspace_events();
    live.lock()
        .unwrap()
        .press(runner.state_mut(), global_effort);
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "handle captured on global scope must not apply to project scope"
    );
}

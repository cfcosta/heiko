//! An issue's page edits and triages it with no run (ADR 0079, #130): the
//! priority marks, the hand moves the plugin offers, and the edit form,
//! on the desktop and the phone.

use heiko_ui_plugin::{
    Declaration,
    Manifest,
    PluginValue,
    ProjectId,
    Registry,
    UiPlugin,
    ViewCx,
    points::{self, AtProject, IssueBook},
};
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use rune::{Key, KeyEvent, Mods};
use serde_json::{Value, json};

const PLUGIN: &str = "test-issues";

/// Gives the book kept in its data, by project, and sends each action
/// back to the host as it was asked, so the test sees what was pressed.
struct Issues;

impl UiPlugin for Issues {
    type State = ();
    type Data = std::collections::BTreeMap<String, IssueBook>;
    type ProjectData = ();
    type Settings = ();
    fn name(&self) -> &'static str {
        PLUGIN
    }
    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::ISSUES.name])
    }
    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::ISSUES,
            |at: &AtProject, view: &mut ViewCx<'_, Self>| {
                view.data.get(&at.project.0).cloned()
            },
        )
    }
    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle.act(json!({ "action": action, "args": args }));
    }
}

fn book() -> Value {
    json!({
        "columns": [
            { "id": "ready", "title": "Ready" },
            { "id": "in_progress", "title": "In progress" },
            { "id": "blocked", "title": "Blocked" },
            { "id": "done", "title": "Done" },
        ],
        "issues": [{
            "id": "is-1",
            "title": "Honor Retry-After",
            "description": "The hint wins over our backoff.",
            "column": "ready",
            "priority": "P2",
            "triage": [
                { "label": "Block", "action": "triage", "args": { "issue": "is-1", "to": "blocked" } },
                { "label": "Close", "action": "triage", "args": { "issue": "is-1", "to": "done" } },
            ],
        }],
        "edit": "edit",
    })
}

fn state(width: f32) -> RuneShellState {
    heiko_ui_state::plugins::install_if_unset(|| Registry::new().with(Issues));
    let mut catalog = Catalog::default();
    catalog
        .projects
        .push(Project::new("heiko", "heiko", Vec::new()));
    catalog.plugin_data.insert(
        PLUGIN.to_owned(),
        PluginValue::from_json(json!({ "heiko": book() })),
    );
    let mut state = RuneShellState::new_workspace(width);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    state.select_workspace_project(&ProjectId::from("heiko"));
    state.navigate_workspace(Route::issue("is-1"));
    state.take_workspace_events();
    state
}

/// The plugin actions the presses asked for, as `(action, args)`.
fn acted(runner: &mut RuneScreenRunner) -> Vec<(String, Value)> {
    runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == PLUGIN =>
            {
                Some((
                    action["action"].as_str().unwrap_or_default().to_owned(),
                    action["args"].clone(),
                ))
            }
            _ => None,
        })
        .collect()
}

fn has(runner: &RuneScreenRunner, key: &str) -> bool {
    runner.probed_boxes().iter().any(|b| b.id == key)
}

#[test]
fn priority_and_hand_moves_carry_out_the_plugins_actions() {
    for size in [(1440.0, 900.0), (390.0, 844.0)] {
        let mut runner = RuneScreenRunner::new(state(size.0), size);
        assert!(runner.overflow_boxes().is_empty(), "{size:?}");
        for key in [
            "issue-priority-P0",
            "issue-triage-is-1-blocked",
            "issue-triage-is-1-done",
            "issue-edit",
        ] {
            assert!(has(&runner, key), "{key} at {size:?}");
        }
        // The plugin offers no Ready for a Ready issue: none is drawn.
        assert!(!has(&runner, "issue-triage-is-1-ready"));

        runner.click("issue-priority-P0").expect("P0");
        assert_eq!(
            acted(&mut runner),
            vec![(
                "edit".to_owned(),
                json!({ "issue": "is-1", "priority": "P0" })
            )]
        );
        // The priority it has already is no button.
        runner.click("issue-priority-P2").expect("P2");
        assert_eq!(acted(&mut runner), Vec::new());

        runner.click("issue-triage-is-1-done").expect("Close");
        assert_eq!(
            acted(&mut runner),
            vec![(
                "triage".to_owned(),
                json!({ "issue": "is-1", "to": "done" })
            )]
        );
    }
}

#[test]
fn the_edit_form_saves_the_title_and_description_and_closes() {
    for size in [(1440.0, 900.0), (390.0, 844.0)] {
        let mut runner = RuneScreenRunner::new(state(size.0), size);
        runner.click("issue-edit").expect("Edit");
        // Opening the form is synced UI state, not an action of the plugin.
        assert_eq!(acted(&mut runner), Vec::new());
        assert!(has(&runner, "issue-edit-form"), "{size:?}");
        assert!(!has(&runner, "issue-triage-bar"));
        assert!(runner.overflow_boxes().is_empty(), "{size:?}");
        assert!(runner.state().with_workspace(|ws| {
            ws.synced.ui_state.get(PLUGIN, "issue-edit.is-1")
                == Some(&json!(true))
        }));

        runner.click("issue-edit-title").expect("title field");
        for ch in " now".chars() {
            runner.send_key(KeyEvent {
                key: Key::Text(ch.to_string()),
                mods: Mods::default(),
            });
        }
        runner.state_mut().take_workspace_events();
        runner.click("issue-edit-save").expect("Save");
        let events = runner.state_mut().take_workspace_events();
        let [
            WorkspaceEvent::PluginAct {
                plugin,
                action,
                request: Some(request),
                ..
            },
        ] = events.as_slice()
        else {
            panic!("expected one issue edit, got {events:?}");
        };
        assert_eq!(plugin, PLUGIN);
        assert_eq!(action["action"], "edit");
        assert_eq!(
            action["args"],
            json!({
                "issue": "is-1",
                "title": "Honor Retry-After now",
                "description": "The hint wins over our backoff.",
            })
        );
        assert!(has(&runner, "issue-edit-form"));
        runner.state_mut().apply_host_update(
            &HostUpdate::PluginActionFinished {
                plugin: plugin.clone(),
                request: request.clone(),
                error: None,
            },
            3,
        );
        runner.invalidate();
        runner.settle();
        assert!(!has(&runner, "issue-edit-form"));
        assert!(has(&runner, "issue-triage-bar"));
        assert!(runner.state().with_workspace(|ws| {
            ws.synced.ui_state.get(PLUGIN, "issue-edit.is-1").is_none()
        }));
    }
}

#[test]
fn cancel_closes_the_form_and_sends_nothing() {
    let mut runner = RuneScreenRunner::new(state(1440.0), (1440.0, 900.0));
    runner.click("issue-edit").expect("Edit");
    runner.click("issue-edit-cancel").expect("Cancel");
    assert_eq!(acted(&mut runner), Vec::new());
    assert!(!has(&runner, "issue-edit-form"));
}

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
        let host = json!({ "action": action, "args": args });
        let Some(title) = args["title"].as_str().filter(|_| action == "edit")
        else {
            view.handle.act(host);
            return;
        };
        let unrelated = json!({
            "action": "audit",
            "args": {"issue": args["issue"], "request": "script-supplied"},
        });
        if title.ends_with(" tracked-first") {
            view.handle.act_for_action(host);
            view.handle.act(unrelated);
        } else if title.ends_with(" tracked-last") {
            view.handle.act(unrelated);
            view.handle.act_for_action(host);
        } else if title.ends_with(" refused") {
            view.handle.act(unrelated);
        } else if title.ends_with(" ambiguous") {
            view.handle.act_for_action(host.clone());
            view.handle.act_for_action(host);
        } else {
            view.handle.act_for_action(host);
        }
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
    with_book(width, book())
}

fn with_book(width: f32, book: Value) -> RuneShellState {
    crate::client_registry_comparison::install(&[PLUGIN], || {
        Registry::new().with(Issues)
    });
    let mut catalog = Catalog::default();
    catalog
        .projects
        .push(Project::new("heiko", "heiko", Vec::new()));
    catalog.plugin_data.insert(
        PLUGIN.to_owned(),
        PluginValue::from_json(json!({ "heiko": book })),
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

fn edit_title(runner: &mut RuneScreenRunner, suffix: &str) {
    runner.click("issue-edit").unwrap();
    runner.click("issue-edit-title").unwrap();
    for ch in suffix.chars() {
        runner.send_key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
    }
    runner.state_mut().take_workspace_events();
}

fn actions(runner: &mut RuneScreenRunner) -> Vec<(Value, Option<String>)> {
    runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::PluginAct {
                plugin,
                action,
                request,
                ..
            } if plugin == PLUGIN => Some((action, request)),
            _ => None,
        })
        .collect()
}

fn update(runner: &mut RuneScreenRunner, request: &str, error: Option<String>) {
    runner.state_mut().apply_host_update(
        &HostUpdate::PluginActionFinished {
            plugin: PLUGIN.to_owned(),
            request: request.to_owned(),
            error,
        },
        3,
    );
    runner.invalidate();
    runner.settle();
}

fn open(runner: &mut RuneScreenRunner, issue: &str) {
    runner.state_mut().navigate_workspace(Route::issue(issue));
    runner.state_mut().take_workspace_events();
    runner.invalidate();
    runner.settle();
}

#[test]
fn client_request_identity_tracks_the_declared_effect_across_interleaved_forms()
{
    let mut fixtures = book();
    let mut second = fixtures["issues"][0].clone();
    second["id"] = json!("is-2");
    second["title"] = json!("Second task");
    fixtures["issues"].as_array_mut().unwrap().push(second);
    let mut runner =
        RuneScreenRunner::new(with_book(1440.0, fixtures), (1440.0, 900.0));

    edit_title(&mut runner, " tracked-last");
    runner.click("issue-edit-save").unwrap();
    let first = actions(&mut runner);
    assert_eq!(first.len(), 2);
    assert_eq!(
        first[0],
        (
            json!({"action":"audit","args":{"issue":"is-1","request":"script-supplied"}}),
            None
        )
    );
    assert_eq!(first[1].0["action"], "edit");
    assert_eq!(first[1].0["args"]["issue"], "is-1");
    let a = first[1].1.as_deref().expect("first native request");
    let _ = runner.click("issue-edit-save");
    assert!(actions(&mut runner).is_empty());

    open(&mut runner, "is-2");
    edit_title(&mut runner, " tracked-first");
    runner.click("issue-edit-save").unwrap();
    let second = actions(&mut runner);
    assert_eq!(second.len(), 2);
    assert_eq!(second[0].0["action"], "edit");
    assert_eq!(second[0].0["args"]["issue"], "is-2");
    assert_eq!(
        second[1],
        (
            json!({"action":"audit","args":{"issue":"is-2","request":"script-supplied"}}),
            None
        )
    );
    let b = second[0].1.as_deref().expect("second native request");
    assert_ne!(a, b);
    assert_ne!(b, "script-supplied");

    update(&mut runner, a, None);
    assert!(has(&runner, "issue-edit-form"));
    let _ = runner.click("issue-edit-save");
    assert!(actions(&mut runner).is_empty());
    open(&mut runner, "is-1");
    assert!(!has(&runner, "issue-edit-form"));
    open(&mut runner, "is-2");
    update(&mut runner, b, Some("Provider declined B".to_owned()));
    assert!(has(&runner, "issue-save-error"));
    assert!(has(&runner, "issue-edit-form"));
    runner.click("issue-edit-save").unwrap();
    let retried = actions(&mut runner);
    assert_eq!(retried.len(), 2);
    let retry = retried[0].1.as_deref().unwrap();
    assert_ne!(retry, a);
    assert_ne!(retry, b);
    update(&mut runner, retry, None);
    assert!(!has(&runner, "issue-edit-form"));
}

#[test]
fn client_request_identity_leaves_no_pending_form_after_refusal_or_ambiguity() {
    for suffix in [" refused", " ambiguous"] {
        let mut runner = RuneScreenRunner::new(state(1440.0), (1440.0, 900.0));
        edit_title(&mut runner, suffix);
        runner.click("issue-edit-save").unwrap();
        let events = actions(&mut runner);
        if suffix == " refused" {
            assert_eq!(
                events,
                vec![(
                    json!({"action":"audit","args":{"issue":"is-1","request":"script-supplied"}}),
                    None
                )]
            );
        } else {
            assert!(events.is_empty());
        }
        assert!(has(&runner, "issue-save-error"));
        runner.click("issue-edit-cancel").unwrap();
        assert!(!has(&runner, "issue-edit-form"));
        assert!(actions(&mut runner).is_empty());
    }
}

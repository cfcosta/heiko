//! An issue's page edits and triages it with no run (ADR 0079, #130): the
//! priority marks, the hand moves the plugin offers, and the edit form,
//! on the desktop and the phone.

use heiko_ui_plugin::{
    Declaration,
    Manifest,
    OwnerId,
    PluginValue,
    Registry,
    UiPlugin,
    ViewCx,
    points::{self, AtProject, IssueBook},
};
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use crate::common::{
    DESKTOP,
    PHONE,
    apply_update,
    button_by_label,
    click_label,
    has_live_text,
    install_default_root,
    make_catalog,
};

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
                view.data.get(&at.project.to_string()).cloned()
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
        let issue = args["issue"].as_str().unwrap_or_default();
        let unrelated = json!({
            "action": "audit",
            "args": {"issue": args["issue"], "request": "script-supplied"},
        });
        if issue == "is-tracked-first" {
            view.handle.act_for_action(host);
            view.handle.act(unrelated);
        } else if issue == "is-tracked-last" {
            view.handle.act(unrelated);
            view.handle.act_for_action(host);
        } else if issue == "is-refused" {
            view.handle.act(unrelated);
        } else if issue == "is-ambiguous" {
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
        "priorities": ["P0", "P1", "P2", "P3", "P4"],
    })
}

fn state(width: f32) -> RuneShellState {
    with_book(width, book())
}

#[track_caller]
fn install_registry(expected: &[&str], build: impl FnOnce() -> Registry) {
    heiko_ui_state::plugins::install_if_unset(build);
    let mut installed: Vec<_> = heiko_ui_state::plugins::registry()
        .plugins()
        .map(|plugin| plugin.name())
        .collect();
    installed.sort_unstable();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(
        installed, expected,
        "Rune fixture registry mismatch. Run independent fixtures through nextest."
    );
}

fn with_book(width: f32, book: Value) -> RuneShellState {
    install_registry(&[PLUGIN], || Registry::new().with(Issues));
    let mut catalog = make_catalog(&[("personal", "heiko")]);
    catalog.plugin_data.insert(
        PLUGIN.to_owned(),
        PluginValue::from_json(json!({ "personal": book })),
    );
    let mut state = RuneShellState::new_workspace(width);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    state.select_owner(OwnerId::Personal);
    state.navigate_workspace(Route::issue("is-1"));
    state.take_workspace_events();
    install_default_root(&mut state);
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

#[test]
fn an_issue_can_only_link_to_the_owners_own_work() {
    use heiko_agent::tool::RunId;
    use heiko_ui_state::view::RunView;
    let peer = heiko_ui_plugin::agents::AgentId::allocate().scope();
    let mut input = book();
    input["issues"][0]["runs"] = json!(["local", "foreign"]);
    input["issues"][0]["made_in"] = json!("foreign");
    let mut state = with_book(DESKTOP.0, input.clone());
    let mut catalog =
        make_catalog(&[("personal", "heiko"), (&peer.to_string(), "peer")]);
    catalog.plugin_data.insert(
        PLUGIN.into(),
        PluginValue::from_json(json!({"personal":input})),
    );
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 2);
    for (id, title, owner) in [
        ("local", "My work", OwnerId::Personal),
        ("foreign", "Private peer work", peer),
    ] {
        let mut run = RunView::new(RunId(id.into()), title, "coder", "model");
        run.project = owner;
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 3);
    }
    let mut runner = RuneScreenRunner::new(state, DESKTOP);
    runner.settle();
    let link = |runner: &RuneScreenRunner| {
        runner
            .elements()
            .into_iter()
            .find(|el| {
                !el.exiting
                    && el.role == "button"
                    && el.rect[0] >= 244.
                    && el.label.as_deref() == Some("My work")
            })
            .expect("issue run link in detail")
    };
    assert!(button_by_label(&runner, "Private peer work").is_none());
    assert!(button_by_label(&runner, "foreign").is_none());
    runner.state_mut().navigate_workspace(Route::board());
    runner.invalidate();
    runner.settle();
    assert!(!has_live_text(&runner, "Private peer work"));
    assert!(runner.elements().into_iter().any(|el| !el.exiting
        && el.rect[0] >= 244.
        && el.text.as_deref() == Some("My work")));
    open(&mut runner, "is-1");
    runner.click(&link(&runner).key.unwrap()).unwrap();
    assert_eq!(runner.state().route(), Route::run_id("local"));
    open(&mut runner, "is-1");
    let [x, y, w, h] = link(&runner).rect;
    let mut updated =
        make_catalog(&[("personal", "heiko"), (&peer.to_string(), "peer")]);
    updated.plugin_data.insert(
        PLUGIN.into(),
        PluginValue::from_json(json!({"personal":book()})),
    );
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Catalog(Box::new(updated)), 4);
    runner.click_xy(x + w / 2., y + h / 2.);
    assert_eq!(runner.state().route(), Route::issue("is-1"));
}

#[test]
fn a_board_action_cannot_jump_to_another_owners_matching_issue() {
    let peer = heiko_ui_plugin::agents::AgentId::allocate().scope();
    for label in ["Start a run", "Honor Retry-After"] {
        let mut state = state(DESKTOP.0);
        let mut catalog =
            make_catalog(&[("personal", "heiko"), (&peer.to_string(), "peer")]);
        let both = json!({"personal":book(), (peer.to_string()):book()});
        catalog
            .plugin_data
            .insert(PLUGIN.into(), PluginValue::from_json(both));
        state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 2);
        state.navigate_workspace(Route::board());
        let mut runner = RuneScreenRunner::new(state, DESKTOP);
        runner.settle();
        let [x, y, w, h] =
            button_by_label(&runner, label).expect("board action").rect;
        runner.state_mut().select_owner(peer);
        runner.state_mut().navigate_workspace(Route::board());
        assert_eq!(runner.state().active_owner(), peer);
        runner.state_mut().take_workspace_events();
        runner.click_xy(x + w / 2., y + h / 2.);
        assert!(
            runner.state_mut().take_workspace_events().is_empty(),
            "stale {label} started work in another tracker"
        );
        assert_eq!(runner.state().route(), Route::board());
        runner.invalidate();
        runner.settle();
        click_label(&mut runner, label);
        if label == "Start a run" {
            assert!(!runner.state_mut().take_workspace_events().is_empty());
        } else {
            assert_eq!(runner.state().route(), Route::issue("is-1"));
        }
    }
}

#[test]
fn triage_keeps_unsent_text_when_another_request_finishes() {
    let mut runner = RuneScreenRunner::new(state(DESKTOP.0), DESKTOP);
    let type_reason = |runner: &mut RuneScreenRunner, text: &str| {
        runner.click("issue-triage-reason-input").unwrap();
        crate::common::type_str(runner, text);
    };
    type_reason(&mut runner, "First");
    click_label(&mut runner, "Priority P0");
    let first = actions(&mut runner);
    update(&mut runner, first[0].1.as_deref().unwrap(), None);
    click_label(&mut runner, "Block");
    let second = actions(&mut runner);
    assert_eq!(second[0].0["args"]["reason"], "First");
    type_reason(&mut runner, " draft");
    update(&mut runner, second[0].1.as_deref().unwrap(), None);
    click_label(&mut runner, "Block");
    let third = actions(&mut runner);
    assert_eq!(third[0].0["args"]["reason"], "First draft");
    update(&mut runner, third[0].1.as_deref().unwrap(), None);
    click_label(&mut runner, "Block");
    assert!(actions(&mut runner)[0].0["args"].get("reason").is_none());
}

#[test]
fn triage_uses_the_offer_drawn_even_if_the_destination_is_reused() {
    let mut runner = RuneScreenRunner::new(state(DESKTOP.0), DESKTOP);
    runner.settle();
    let [x, y, w, h] = button_by_label(&runner, "Close").unwrap().rect;
    let mut changed = book();
    changed["issues"][0]["triage"][1]["action"] = json!("archive");
    let mut catalog = make_catalog(&[("personal", "heiko")]);
    catalog.plugin_data.insert(
        PLUGIN.into(),
        PluginValue::from_json(json!({"personal":changed})),
    );
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 2);
    runner.click_xy(x + w / 2., y + h / 2.);
    assert!(
        actions(&mut runner).is_empty(),
        "a retained Close button fired a different action"
    );
    runner.invalidate();
    runner.settle();
    click_label(&mut runner, "Close");
    assert_eq!(actions(&mut runner)[0].0["action"], "archive");
}

#[test]
fn a_proposal_click_belongs_to_the_offer_drawn() {
    for route in [Route::board(), Route::issue("is-1")] {
        let mut before = book();
        before["moves"] = json!([{
            "id":"mv-1","issue":"is-1","to":"done","title":"Ready to close?",
            "confirm":{"action":"confirm","label":"Accept this offer","args":{"move":"old"}},
            "refuse":{"action":"refuse","label":"Keep open","args":{"move":"old"}}
        }]);
        let mut state = with_book(DESKTOP.0, before.clone());
        state.navigate_workspace(route);
        let mut runner = RuneScreenRunner::new(state, DESKTOP);
        runner.settle();
        let [x, y, w, h] = button_by_label(&runner, "Accept this offer")
            .expect("visible choice")
            .rect;
        // Keep the same move id, column and button label. Only the action changes.
        before["moves"][0]["confirm"]["args"]["move"] = json!("new");
        let mut catalog = make_catalog(&[("personal", "heiko")]);
        catalog.plugin_data.insert(
            PLUGIN.into(),
            PluginValue::from_json(json!({"personal":before})),
        );
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 2);
        runner.state_mut().take_workspace_events();
        runner.click_xy(x + w / 2., y + h / 2.);
        assert!(
            acted(&mut runner).is_empty(),
            "a stale click dispatched a move"
        );
        runner.invalidate();
        runner.settle();
        click_label(&mut runner, "Accept this offer");
        assert_eq!(
            acted(&mut runner),
            [("confirm".to_owned(), json!({"move":"new"}))]
        );
    }
}

#[test]
fn priority_and_hand_moves_carry_out_the_plugins_actions() {
    for size in [DESKTOP, PHONE] {
        let mut runner = RuneScreenRunner::new(state(size.0), size);
        let overflows = runner.overflow_boxes();
        assert!(overflows.is_empty(), "{size:?}: {overflows:?}");
        for label in ["Priority P0", "Block", "Close", "Edit"] {
            assert!(
                button_by_label(&runner, label).is_some(),
                "{label} at {size:?}"
            );
        }
        // The plugin offers no Ready for a Ready issue: none is drawn.
        assert!(button_by_label(&runner, "Ready").is_none());
        // The priority it has already is a badge, not a button.
        assert!(button_by_label(&runner, "Priority P2").is_none());

        for priority in ["P0", "P4"] {
            click_label(&mut runner, &format!("Priority {priority}"));
            assert_eq!(
                acted(&mut runner),
                [(
                    "edit".to_owned(),
                    json!({"issue":"is-1","priority":priority})
                )]
            );
        }
        click_label(&mut runner, "Close");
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
fn edit_opens_synced_ui_state_without_emitting_plugin_action() {
    for size in [DESKTOP, PHONE] {
        let mut runner = RuneScreenRunner::new(state(size.0), size);
        click_label(&mut runner, "Edit");
        // Opening the form is synced UI state, not an action of the plugin.
        assert_eq!(acted(&mut runner), Vec::new());
        assert!(runner.state().with_workspace(|ws| {
            ws.synced.ui_state.get(PLUGIN, "issue-edit.is-1")
                == Some(&json!(true))
        }));
    }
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
    apply_update(
        runner,
        &HostUpdate::PluginActionFinished {
            plugin: PLUGIN.to_owned(),
            request: request.to_owned(),
            error,
        },
        3,
    );
}

fn open(runner: &mut RuneScreenRunner, issue: &str) {
    runner.state_mut().navigate_workspace(Route::issue(issue));
    runner.state_mut().take_workspace_events();
    runner.invalidate();
    runner.settle();
}

fn issue_fixture(id: &str, title: &str) -> Value {
    json!({
        "id": id,
        "title": title,
        "description": "The hint wins over our backoff.",
        "column": "ready",
        "priority": "P2",
        "triage": [
            { "label": "Block", "action": "triage", "args": { "issue": id, "to": "blocked" } },
            { "label": "Close", "action": "triage", "args": { "issue": id, "to": "done" } },
        ],
    })
}

#[test]
fn client_request_identity_tracks_the_declared_effect_across_interleaved_issues()
 {
    let mut fixtures = book();
    let list = fixtures["issues"].as_array_mut().unwrap();
    list.push(issue_fixture("is-tracked-last", "First tracked"));
    list.push(issue_fixture("is-tracked-first", "Second tracked"));
    let mut runner =
        RuneScreenRunner::new(with_book(DESKTOP.0, fixtures), DESKTOP);

    open(&mut runner, "is-tracked-last");
    click_label(&mut runner, "Priority P0");
    let first = actions(&mut runner);
    assert_eq!(first.len(), 2);
    assert_eq!(
        first[0],
        (
            json!({"action":"audit","args":{"issue":"is-tracked-last","request":"script-supplied"}}),
            None
        )
    );
    assert_eq!(first[1].0["action"], "edit");
    assert_eq!(first[1].0["args"]["issue"], "is-tracked-last");
    let a = first[1].1.as_deref().expect("first native request");

    open(&mut runner, "is-tracked-first");
    click_label(&mut runner, "Priority P0");
    let second = actions(&mut runner);
    assert_eq!(second.len(), 2);
    assert_eq!(second[0].0["action"], "edit");
    assert_eq!(second[0].0["args"]["issue"], "is-tracked-first");
    assert_eq!(
        second[1],
        (
            json!({"action":"audit","args":{"issue":"is-tracked-first","request":"script-supplied"}}),
            None
        )
    );
    let b = second[0].1.as_deref().expect("second native request");
    assert_ne!(a, b);
    assert_ne!(b, "script-supplied");

    update(&mut runner, a, None);
    update(&mut runner, b, Some("Provider declined B".to_owned()));
    assert!(has_live_text(&runner, "Provider declined B"));
    click_label(&mut runner, "Priority P0");
    let retried = actions(&mut runner);
    assert_eq!(retried.len(), 2);
    let retry = retried[0].1.as_deref().unwrap();
    assert_ne!(retry, a);
    assert_ne!(retry, b);
    update(&mut runner, retry, None);
    assert!(!has_live_text(&runner, "Provider declined B"));
}

#[test]
fn client_request_identity_handles_refusal_or_ambiguity() {
    let mut fixtures = book();
    let list = fixtures["issues"].as_array_mut().unwrap();
    list.push(issue_fixture("is-refused", "Refused"));
    list.push(issue_fixture("is-ambiguous", "Ambiguous"));
    let mut runner =
        RuneScreenRunner::new(with_book(DESKTOP.0, fixtures), DESKTOP);

    open(&mut runner, "is-refused");
    click_label(&mut runner, "Priority P0");
    let events = actions(&mut runner);
    assert_eq!(
        events,
        vec![(
            json!({"action":"audit","args":{"issue":"is-refused","request":"script-supplied"}}),
            None
        )]
    );

    open(&mut runner, "is-ambiguous");
    click_label(&mut runner, "Priority P0");
    assert!(actions(&mut runner).is_empty());
    assert!(has_live_text(
        &runner,
        "The triage request could not be sent."
    ));
}

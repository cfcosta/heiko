use serde_json::json;

use super::*;
use super::actions::{FORK_BUILT_IN, REVERT_BUILT_IN, SET_ENABLED, reveal_path};
use super::commands::{command_of, input_ids};
use super::pages::{counts, plugin_row, reaches, standing_label};
use super::state::MAX_LOGS;
use heiko_ui_plugin::{
    CardMark,
    Fold,
    NavEntry,
    RunInfo,
    points::{ComposerHint, HomeAction, HomeList, HomeRow, SetupRepo},
};
use crate::{Entry, Record};

/// A call that asks the person to allow shows Allow and Deny while
/// it waits and its run goes on, each sending the person's answer;
/// then what came of it, and a run that ended withdraws it.
#[test]
fn an_ask_draws_its_buttons_while_it_waits() {
    use crate::Outcome;
    let mut state = State::default();
    let mut run_cx = heiko_ui_plugin::testing::FakeRun::default();
    state.apply(
        Record::Asked {
            plugin: "todo".into(),
            call_id: "c1".into(),
            title: "Start a chat on td-1".into(),
            text: String::new(),
        },
        &mut run_cx,
    );
    let at = |live: bool| AtCard {
        run: RunInfo {
            id: RunId("r1".into()),
            repo: "home".into(),
            live,
            title: String::new(),
            answer: None,
            context: 0,
            window: None,
        },
        call_id: "c1".into(),
        tool: "issue_dispatch".into(),
        keys: Vec::new(),
        data: Default::default(),
        summary: String::new(),
        cut: None,
    };
    let buttons = |node: &Node| -> Vec<(String, Value)> {
        let text = serde_json::to_value(node).unwrap();
        let mut found = Vec::new();
        fn walk(value: &Value, found: &mut Vec<(String, Value)>) {
            if value["piece"] == "button" {
                found.push((
                    value["label"].as_str().unwrap().to_owned(),
                    value["args"].clone(),
                ));
            }
            for child in value["children"].as_array().into_iter().flatten()
            {
                walk(child, found);
            }
        }
        walk(&text, &mut found);
        found
    };
    let ask = &state.asks["c1"];
    assert_eq!(
        buttons(&allow_card(ask, &at(true))),
        [
            (
                "Allow".to_owned(),
                json!({ "run": "r1", "call": "c1", "allowed": true })
            ),
            (
                "Deny".to_owned(),
                json!({ "run": "r1", "call": "c1", "allowed": false })
            ),
        ]
    );
    // The run ended: no one can answer any more.
    assert!(buttons(&allow_card(ask, &at(false))).is_empty());
    state.apply(
        Record::Answered {
            plugin: "todo".into(),
            call_id: "c1".into(),
            outcome: Outcome::Allowed,
        },
        &mut run_cx,
    );
    let drawn = allow_card(&state.asks["c1"], &at(true));
    assert!(buttons(&drawn).is_empty());
    assert!(
        serde_json::to_string(&drawn).unwrap().contains("Allowed"),
        "{drawn:?}"
    );
}

/// What an action asked the interface to do once done
/// (`heiko.interface`) is done after its records are kept, on its run.
#[test]
fn an_action_may_ask_the_interface_when_done() {
    use std::{cell::RefCell, rc::Rc};

    use heiko_ui_plugin::Request;
    let asked: Rc<RefCell<Vec<Request>>> = Rc::default();
    let sink = asked.clone();
    let handle = Handle::new(
        NAME,
        Rc::new(move |_, request| sink.borrow_mut().push(request)),
    );
    let done = ActionDone {
        plugin: "p".into(),
        run: "r1".into(),
        state: json!({ "answered": true }),
        changed: true,
        view: None,
        logs: Vec::new(),
        error: None,
        interface: Some(json!({
            "action": "composer",
            "args": { "text": "about the note" },
        })),
    };
    LuauPluginsUi.reply(serde_json::to_value(&done).unwrap(), &handle);
    let asked = asked.borrow();
    assert!(
        matches!(asked.first(), Some(Request::Record { .. })),
        "{asked:?}"
    );
    assert_eq!(
        asked.last(),
        Some(&Request::Composer("about the note".into()))
    );
}

/// The composer's place is one plugin's: the first by name whose
/// view draws there and that is not off.
#[test]
fn only_one_plugin_fills_the_composers_place() {
    let part = |view: Value, off: bool| PluginState {
        view,
        off: off.then(|| "failed".to_owned()),
        ..PluginState::default()
    };
    let form = |text: &str| json!({ "composer": { "piece": "text", "text": text } });
    let mut state = State::default();
    assert_eq!(first_drawn(&state, "composer"), None);
    state.plugins.insert("a".into(), part(json!({}), false));
    state.plugins.insert("b".into(), part(form("off"), true));
    state.plugins.insert("c".into(), part(form("first"), false));
    state
        .plugins
        .insert("d".into(), part(form("second"), false));
    assert_eq!(first_drawn(&state, "composer"), Some(Node::text("first")));
}

/// A tree's `heiko.` actions ask the interface, on the run the tree is
/// drawn in; the plugin's own are not, and an unknown one says so.
#[test]
fn a_trees_heiko_actions_ask_the_interface() {
    use std::{cell::RefCell, rc::Rc};

    use heiko_ui_plugin::Request;
    let asked: Rc<RefCell<Vec<Request>>> = Rc::default();
    let sink = asked.clone();
    let handle = Handle::new(
        NAME,
        Rc::new(move |_, request| sink.borrow_mut().push(request)),
    );
    let run = RunId("r1".into());
    let mut decl = Declaration::default();
    decl.uses.chats = true;
    let caps = Some((&decl, false));
    assert!(kernel_action(
        "heiko.steer",
        &json!({ "text": "stop" }),
        Some(&run),
        caps,
        &handle
    ));
    assert!(kernel_action(
        "heiko.send",
        &json!({ "text": "go on" }),
        Some(&run),
        caps,
        &handle
    ));
    assert!(kernel_action(
        "heiko.composer",
        &json!({ "text": "draft" }),
        None,
        caps,
        &handle
    ));
    // Steering needs a run going on.
    assert!(kernel_action(
        "heiko.steer",
        &json!({ "text": "lost" }),
        None,
        caps,
        &handle
    ));
    assert!(kernel_action(
        "heiko.cancel",
        &json!({}),
        Some(&run),
        caps,
        &handle
    ));
    assert!(!kernel_action("reset", &json!({}), Some(&run), caps, &handle));
    assert!(kernel_action("heiko.nope", &json!({}), None, caps, &handle));
    let asked = asked.borrow();
    assert_eq!(asked[3], Request::Cancel(run.clone()));
    assert_eq!(
        asked[..3],
        [
            Request::Steer {
                run: run.clone(),
                text: "stop".into()
            },
            Request::Send {
                run: Some(run.clone()),
                text: "go on".into()
            },
            Request::Composer("draft".into()),
        ]
    );
    assert_eq!(asked.len(), 5, "{asked:?}");
}

fn with_views(views: &[(&str, Value)]) -> State {
    State {
        plugins: views
            .iter()
            .map(|(name, view)| {
                let part = PluginState {
                    view: view.clone(),
                    ..PluginState::default()
                };
                ((*name).to_owned(), part)
            })
            .collect(),
        ..State::default()
    }
}

/// What plugins' views draw at a run's place is each plugin's, in its
/// own actions, one under the other; a plugin that is off draws
/// nothing, and none drawn is nothing.
#[test]
fn a_runs_places_hold_what_its_plugins_drew() {
    let banner = |text: &str| json!({ "piece": "button", "label": text, "action": "go" });
    let mut state = with_views(&[
        ("a", json!({ "banner": banner("A") })),
        (
            "b",
            json!({ "banner": banner("B"), "row": { "line": "3 left", "tone": "warn" } }),
        ),
    ]);
    let Some(Node::Stack { children }) = drawn(&state, "banner") else {
        panic!("{:?}", drawn(&state, "banner"));
    };
    let actions: Vec<&str> = children
        .iter()
        .map(|child| match child {
            Node::Button { action, .. } => action.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(actions, [format!("{LUAU}a/go"), format!("{LUAU}b/go")]);
    assert_eq!(drawn(&state, "inspector"), None);
    let drawn_row = row(&state).unwrap();
    assert_eq!(drawn_row.line.as_deref(), Some("3 left"));
    assert_eq!(drawn_row.tone, heiko_ui_data::theme::Tone::Warn);

    state.plugins.get_mut("b").unwrap().off = Some("failed".into());
    assert!(matches!(drawn(&state, "banner"), Some(Node::Button { .. })));
    assert_eq!(row(&state), None);
}

/// Each active plugin's commands are in the composer's menu, with
/// what they do and take; a waiting plugin's are not.
#[test]
fn active_plugins_list_their_commands() {
    let entry = |name: &str, standing: Standing| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        standing,
        declaration: Some(Declaration {
            commands: vec![crate::CommandSpec {
                name: format!("{name}-go"),
                description: String::new(),
                args: "<what>".into(),
                ..Default::default()
            }],
            ..Declaration::named(name)
        }),
        tests: Vec::new(),
        keeps_earlier: false,
        built_in: false,
        overrides_built_in: false,
        app: None,
    };
    let overview = Overview {
        plugins: vec![
            entry("ships", Standing::Active),
            entry("new", Standing::Waiting { grown: Vec::new() }),
        ],
        ..Overview::default()
    };
    let listed = commands(&overview);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "ships-go");
    assert_eq!(listed[0].hint, "ships");
    assert_eq!(listed[0].args, "<what>");
}

/// What a plugin's `app` keeps (ADR 0050, gap K): its listed commands
/// join the menu and are found by name to run, and its `nav` gives
/// the sidebar entry's detail and badge.
#[test]
fn what_app_keeps_lists_commands_and_marks_the_sidebar() {
    let app = crate::AppView {
        value: json!({ "nav": { "detail": "2 skills", "badge": "1", "tone": "bad" } }),
        commands: vec![crate::CommandSpec {
            name: "release-notes".into(),
            description: "Writes release notes".into(),
            args: "what to do".into(),
            icon: "skill".into(),
            ..Default::default()
        }],
        roots: vec!["/home/me/.agents/skills".into()],
        ..crate::AppView::default()
    };
    let overview = Overview {
        plugins: vec![Entry {
            name: "heiko-skills".into(),
            description: String::new(),
            version: String::new(),
            standing: Standing::Active,
            declaration: Some(Declaration {
                nav: Some(crate::Nav {
                    label: "Skills".into(),
                    icon: "skill".into(),
                    page: None,
                }),
                listed_commands: true,
                ..Declaration::named("heiko-skills")
            }),
            tests: Vec::new(),
            keeps_earlier: false,
            built_in: true,
            overrides_built_in: false,
            app: Some(app),
        }],
        ..Overview::default()
    };
    let listed = commands(&overview);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "release-notes");
    assert_eq!(listed[0].hint, "Writes release notes");
    assert_eq!(
        command_of(&overview, "release-notes").map(|(plugin, _)| plugin),
        Some("heiko-skills")
    );
    let nav: Vec<NavEntry> = nav_entries(&overview).collect();
    assert_eq!(nav.len(), 1);
    assert_eq!(nav[0].detail.as_deref(), Some("2 skills"));
    assert_eq!(
        nav[0].badge,
        Some(("1".to_owned(), heiko_ui_data::theme::Tone::Danger))
    );
}

/// Each active plugin that asks for a sidebar entry has one, opening
/// its page; a waiting or broken one has none.
#[test]
fn active_plugins_with_nav_are_in_the_sidebar() {
    let entry =
        |name: &str, standing: Standing, nav: Option<crate::Nav>| Entry {
            name: name.into(),
            description: String::new(),
            version: String::new(),
            standing,
            declaration: Some(Declaration {
                nav,
                ..Declaration::named(name)
            }),
            tests: Vec::new(),
            keeps_earlier: false,
            built_in: false,
            overrides_built_in: false,
            app: None,
        };
    let nav = |label: &str| {
        Some(crate::Nav {
            label: label.into(),
            icon: "not-an-icon".into(),
            page: None,
        })
    };
    let overview = Overview {
        plugins: vec![
            entry("deploys", Standing::Active, nav("Deploys")),
            entry("quiet", Standing::Active, None),
            entry("new", Standing::Failing, nav("New")),
        ],
        ..Overview::default()
    };
    let entries: Vec<NavEntry> = nav_entries(&overview).collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].label, "Deploys");
    assert_eq!(entries[0].icon, Icon::Plug);
    assert_eq!(entries[0].to, entry_link("deploys"));
}

/// An active plugin's `home`, of what it keeps of a repository, is
/// its list on Home: each row writes in the composer or carries out
/// the plugin's action in the repository. A list with no rows, and a
/// plugin that is not active, give none.
#[test]
fn what_a_plugin_keeps_as_home_is_its_list_there() {
    let entry = |name: &str, standing: Standing| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        standing,
        declaration: Some(Declaration::named(name)),
        tests: Vec::new(),
        keeps_earlier: false,
        built_in: false,
        overrides_built_in: false,
        app: None,
    };
    let overview = Overview {
        plugins: vec![
            entry("todo", Standing::Active),
            entry("empty", Standing::Active),
            entry("new", Standing::Failing),
        ],
        ..Overview::default()
    };
    let home = json!({
        "title": "Ready to pick up",
        "meta": "this repository's issues",
        "rows": [
            { "id": "td-1", "title": "Log once", "detail": "P3",
              "write": "Work on td-1: Log once." },
            { "id": "td-2", "title": "Jitter", "detail": "P2",
              "action": "start", "args": { "issue": "td-2" } },
            { "id": "td-3", "title": "Does nothing", "detail": "P2" },
        ],
    });
    let kept = crate::RepoValues(
        [
            ("todo".to_owned(), json!({ "home": home })),
            ("empty".to_owned(), json!({ "home": { "rows": [] } })),
            ("new".to_owned(), json!({ "home": home })),
        ]
        .into(),
    );
    let lists: Vec<HomeList> = home_lists(&overview, Some(&kept)).collect();
    assert_eq!(
        lists,
        [HomeList {
            title: "Ready to pick up".into(),
            meta: Some("this repository's issues".into()),
            rows: vec![
                HomeRow {
                    id: "td-1".into(),
                    title: "Log once".into(),
                    detail: "P3".into(),
                    action: HomeAction::Write(
                        "Work on td-1: Log once.".into()
                    ),
                },
                HomeRow {
                    id: "td-2".into(),
                    title: "Jitter".into(),
                    detail: "P2".into(),
                    action: HomeAction::Act {
                        action: "luau-repo/todo/start".into(),
                        args: json!({ "issue": "td-2" }),
                    },
                },
            ],
        }]
    );
    assert_eq!(home_lists(&overview, None).count(), 0);
}

/// The composer's suggestion is the first active plugin's `composer`
/// of the repository with both its texts; a plugin that is not
/// active, or gives an empty text, gives none (ADR 0063).
#[test]
fn the_composer_hint_is_the_first_active_plugins_composer() {
    let entry = |name: &str, standing: Standing| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        standing,
        declaration: Some(Declaration::named(name)),
        tests: Vec::new(),
        keeps_earlier: false,
        built_in: false,
        overrides_built_in: false,
        app: None,
    };
    let overview = Overview {
        plugins: vec![
            entry("failing", Standing::Failing),
            entry("blank", Standing::Active),
            entry("suggests", Standing::Active),
            entry("later", Standing::Active),
        ],
        ..Overview::default()
    };
    let composer = |placeholder: &str, prompt: &str| json!({ "composer": { "placeholder": placeholder, "prompt": prompt } });
    let kept = crate::RepoValues(
        [
            ("failing".to_owned(), composer("Not this", "No")),
            ("blank".to_owned(), composer("  ", "Nothing to show")),
            (
                "suggests".to_owned(),
                composer(
                    " Retry the sync test ",
                    "Find why sync_test fails one run in ten.",
                ),
            ),
            ("later".to_owned(), composer("Too late", "Second")),
        ]
        .into(),
    );
    assert_eq!(
        composer_hint(&overview, Some(&kept)),
        Some(ComposerHint {
            placeholder: "Retry the sync test".into(),
            prompt: "Find why sync_test fails one run in ten.".into(),
        })
    );
    assert_eq!(composer_hint(&overview, None), None);
}

/// A view's `plan` is a field of the run's plan, set by the plugin
/// whose view it is; a view without one sets none.
#[test]
fn a_views_plan_is_the_plans_field() {
    let mut state = State::default();
    let mut run = heiko_ui_plugin::testing::FakeRun::default();
    state.apply(
        Record::View {
            plugin: "quiet".into(),
            view: json!({}),
        },
        &mut run,
    );
    assert_eq!(plan_field(&state), None);
    state.apply(
        Record::View {
            plugin: "picks".into(),
            view: json!({ "plan": { "name": "reasoning", "value": "high" } }),
        },
        &mut run,
    );
    assert_eq!(
        plan_field(&state),
        Some(heiko_ui_plugin::PlanField {
            name: "reasoning".into(),
            value: "high".into(),
            set_by: Some("picks".into()),
        })
    );
}

/// A person's message draws as the piece a view gives its exact
/// text, the first plugin's that has one; an off plugin's draws
/// nothing, and another message stays plain.
#[test]
fn a_views_messages_draw_the_persons_messages() {
    let mut state = State::default();
    let mut run = heiko_ui_plugin::testing::FakeRun::default();
    for (plugin, piece) in [("goal", "the goal"), ("echo", "an echo")] {
        state.apply(
            Record::View {
                plugin: plugin.into(),
                view: json!({ "messages": {
                    "/goal pass": { "piece": "text", "text": piece },
                } }),
            },
            &mut run,
        );
    }
    let drawn = user_message(&state, "/goal pass").unwrap();
    assert!(format!("{drawn:?}").contains("an echo"), "{drawn:?}");
    assert_eq!(user_message(&state, "hello"), None);
    state.apply(
        Record::Off {
            plugin: "echo".into(),
            why: "it failed".into(),
        },
        &mut run,
    );
    let drawn = user_message(&state, "/goal pass").unwrap();
    assert!(format!("{drawn:?}").contains("the goal"), "{drawn:?}");
}

/// A command's prompt reads as what follows it, its flags dropped
/// and a quoted string unquoted; anything else is not one.
#[test]
fn a_command_prompt_reads_as_what_it_is_about() {
    for (prompt, about) in [
        ("/goal the tests pass", Some("the tests pass")),
        (
            "/goal --continuations 3 --budget 500k the   tests pass",
            Some("the tests pass"),
        ),
        ("/goal \"clear\"", Some("clear")),
        ("/goal \"two\\nlines\"", Some("two\nlines")),
        (
            "/goal the tests pass\n\nThis is your goal.",
            Some("the tests pass"),
        ),
        ("/goal", None),
        ("/goal --budget 2", None),
        ("/etc/hosts is broken", None),
        ("/Goal the tests pass", None),
        ("fix the tests", None),
    ] {
        assert_eq!(read_command(prompt).as_deref(), about, "{prompt}");
    }
}

/// A view's `calls` draw on that call's card, beside its title and
/// under it, every plugin's together; another call's card has none.
#[test]
fn a_views_calls_draw_on_their_cards() {
    let mut state = State::default();
    let mut run = heiko_ui_plugin::testing::FakeRun::default();
    for (plugin, text) in [("rules", "R1 0.82"), ("audit", "seen")] {
        state.apply(
            Record::View {
                plugin: plugin.into(),
                view: json!({ "calls": { "c1": {
                    "badge": { "piece": "mono", "text": text },
                    "body": { "piece": "text", "text": format!("{plugin} says") },
                } } }),
            },
            &mut run,
        );
    }
    let badge = format!("{:?}", on_card(&state, "c1", "badge").unwrap());
    assert!(
        badge.contains("R1 0.82") && badge.contains("seen"),
        "{badge}"
    );
    let body = format!("{:?}", on_card(&state, "c1", "body").unwrap());
    assert!(body.contains("rules says"), "{body}");
    assert_eq!(on_card(&state, "c2", "badge"), None);
}

/// A view's call that says `line = false` has no line: its `body`
/// is the note that stands for it, and a call with neither draws
/// nothing.
#[test]
fn a_views_call_without_a_line_is_lineless() {
    let mut state = State::default();
    let mut run = heiko_ui_plugin::testing::FakeRun::default();
    state.apply(
        Record::View {
            plugin: "todo".into(),
            view: json!({ "calls": {
                "c1": { "line": false },
                "c2": {
                    "line": false,
                    "body": { "piece": "text", "text": "the note" },
                },
            } }),
        },
        &mut run,
    );
    for call in ["c1", "c2"] {
        let mut step = Step::default();
        assert_eq!(over_step(&state, call, &mut step), Some(()));
        assert!(step.lineless, "{call}");
    }
    assert_eq!(on_card(&state, "c1", "body"), None);
    let body = format!("{:?}", on_card(&state, "c2", "body").unwrap());
    assert!(body.contains("the note"), "{body}");
}

/// What a view says of a call lays over the step its tool kept: its
/// receipt and action replace the kept ones, and the rest stays; a
/// view that says only a badge leaves the step as it was.
#[test]
fn a_views_call_lays_over_the_kept_step() {
    let mut state = State::default();
    let mut run = heiko_ui_plugin::testing::FakeRun::default();
    state.apply(
        Record::View {
            plugin: "todo".into(),
            view: json!({ "calls": {
                "c1": {
                    "receipt": [{ "part": "measure", "text": "td-1 · undone" }],
                    "action": { "piece": "mono", "text": "undo" },
                },
                "c2": { "badge": { "piece": "mono", "text": "R1" } },
            } }),
        },
        &mut run,
    );
    let kept = own_step(
        &json!({
            "subject": "Fix the flaky test",
            "receipt": [{ "part": "measure", "text": "td-1" }],
        }),
        "todo",
    );
    let mut step = kept.clone();
    over_step(&state, "c1", &mut step).expect("a view of c1");
    assert_eq!(step.subject.as_deref(), Some("Fix the flaky test"));
    assert_eq!(step.receipt[0].text(), "td-1 · undone");
    assert!(step.action.is_some());
    let mut step = kept.clone();
    assert_eq!(over_step(&state, "c2", &mut step), None);
    assert_eq!(step, kept);
}

/// A view's `calls` that say `mark` mark their cards, refused with
/// the reason or flagged, as a Rust plugin's verdict does; a card not
/// shown yet is marked once it is, and a mark is not made twice.
#[test]
fn a_views_calls_mark_their_cards() {
    let card = |id: &str| heiko_ui_plugin::CardInfo {
        call_id: id.into(),
        tool: "write".into(),
        args: json!({}),
        summary: String::new(),
        size: 0,
        turn: 1,
    };
    let mut state = State::default();
    let mut run =
        heiko_ui_plugin::testing::FakeRun::with_cards(vec![card("c1")]);
    let view = || Record::View {
        plugin: "rules".into(),
        view: json!({ "calls": {
            "c1": { "mark": "blocked", "reason": "rule R1" },
            "c2": { "mark": "flagged" },
            "c3": { "badge": { "piece": "mono", "text": "R1 0.10" } },
        } }),
    };
    state.apply(view(), &mut run);
    assert_eq!(
        run.marks["c1"],
        CardMark::Blocked {
            reason: "rule R1".into(),
            by: Some("rules".into()),
        }
    );
    assert!(!run.marks.contains_key("c3"));
    let marked = &state.plugins["rules"].marked;
    assert!(marked.contains_key("c1") && !marked.contains_key("c2"));
    // c2's card shows; the next view marks it, and leaves c1 be.
    run.cards.push(card("c2"));
    run.marks.clear();
    state.apply(view(), &mut run);
    assert_eq!(run.marks.keys().collect::<Vec<_>>(), ["c2"]);
    assert_eq!(run.marks["c2"], CardMark::Flagged);
}

/// A link in a run's view to one of the plugin's own pages that
/// names a repository opens that page of the repository; one that
/// names none, or another plugin's page, stays as it is.
#[test]
fn a_views_link_to_its_page_of_a_repository_opens_it() {
    let link = |params: Value, plugin: Value| {
        json!({ "piece": "link", "label": "Review", "to": {
            "plugin": plugin, "page": "rules", "params": params,
        } })
    };
    let to = |piece: Value| match embed(&piece, "rules-plugin") {
        Node::Link { to, .. } => to,
        other => panic!("not a link: {other:?}"),
    };
    let opened = to(link(
        json!({ "repo": "docbert", "rule": "R2" }),
        Value::Null,
    ));
    assert_eq!(
        opened,
        repo_page_link("rules-plugin", "rules", "docbert")
            .param("rule", "R2")
    );
    // One that names no repository opens its page of the app (ADR
    // 0050, gap L).
    assert_eq!(
        to(link(json!({ "note": "a" }), Value::Null)),
        app_page_link("rules-plugin", "rules").param("note", "a")
    );
    assert_eq!(
        to(link(json!({ "repo": "docbert" }), json!("heiko-decide"))).plugin,
        Some("heiko-decide".into())
    );
}

/// A plugin's pages of the app (ADR 0050, gap L): its sidebar entry
/// opens the one `nav.page` names; its entry in a repository's menu
/// opens its page of that repository, and what `app` keeps as `menu`
/// follows it, as a tree of the app's; its setup step is drawn again
/// of the repositories picked; a map's nodes open its pages.
#[test]
fn a_plugins_pages_of_the_app_are_opened_from_its_places() {
    let app = crate::AppView {
        value: json!({
            "nav": { "detail": "3 notes" },
            "menu": { "piece": "button", "label": "Import", "action": "import", "args": {}, "kind": "secondary" },
        }),
        setup: Some(json!({
            "step": "memories", "at": "after_repositories", "title": "Memories",
            "heading": "h", "detail": "d", "body": { "piece": "text", "text": "none picked" },
        })),
        ..crate::AppView::default()
    };
    let overview = Overview {
        plugins: vec![Entry {
            name: "heiko-memory".into(),
            description: String::new(),
            version: String::new(),
            standing: Standing::Active,
            declaration: Some(Declaration {
                nav: Some(crate::Nav {
                    label: "Your notes".into(),
                    icon: "memory".into(),
                    page: Some("notes".into()),
                }),
                repo_menu: Some(crate::RepoNav {
                    label: "Memory".into(),
                    page: "notes".into(),
                    icon: "memory".into(),
                }),
                pages: vec!["notes".into()],
                ..Declaration::named("heiko-memory")
            }),
            tests: Vec::new(),
            keeps_earlier: false,
            built_in: true,
            overrides_built_in: false,
            app: Some(app),
        }],
        ..Overview::default()
    };
    let nav: Vec<NavEntry> = nav_entries(&overview).collect();
    assert_eq!(nav[0].to, app_page_link("heiko-memory", "notes"));
    let menu: Vec<Node> = repo_menu(&overview, "shop").collect();
    assert_eq!(menu.len(), 2);
    let opens = |node: &Node| -> Vec<Link> {
        let mut found = Vec::new();
        rewrite(node.clone(), &mut |node| {
            if let Node::Link { to, .. } = &node {
                found.push(to.clone());
            }
            node
        });
        found
    };
    assert_eq!(
        opens(&menu[0]),
        [repo_page_link("heiko-memory", "notes", "shop")]
    );
    match &menu[1] {
        Node::Button { action, .. } => {
            assert_eq!(action, &format!("{LUAU_APP}heiko-memory/import"))
        }
        other => panic!("not the app's button: {other:?}"),
    }

    let step = setup_step(&overview, 0, &[]).unwrap();
    assert_eq!(step.body, Node::text("none picked"));
    assert!(setup_step(&overview, 1, &[]).is_none());
    let picked = [SetupRepo {
        name: "acme/shop".into(),
        id: None,
        remote: Some("https://github.com/acme/shop".into()),
        folder: None,
        clone: heiko_ui_plugin::points::SetupClone::Picked,
    }];
    match setup_step(&overview, 0, &picked).unwrap().body {
        Node::Fetched { fetch, .. } => {
            assert_eq!(fetch["act"], "setup");
            assert_eq!(fetch["picked"][0]["name"], "acme/shop");
        }
        other => panic!("not drawn again: {other:?}"),
    }

    let graph = json!({ "piece": "graph", "height": 10.0, "edges": [], "nodes": [
        { "id": "a", "x": 0.5, "y": 0.5, "to": { "plugin": null, "page": "notes", "params": { "note": "b" } } },
    ] });
    match embed_app(&graph, "heiko-memory") {
        Node::Graph { nodes, .. } => assert_eq!(
            nodes[0].to,
            Some(app_page_link("heiko-memory", "notes").param("note", "b"))
        ),
        other => panic!("not a map: {other:?}"),
    }
}

/// `heiko.open_run` from a plugin's tree opens the run it names.
#[test]
fn open_run_opens_the_run_it_names() {
    let asked: std::rc::Rc<
        std::cell::RefCell<Vec<heiko_ui_plugin::Request>>,
    > = std::rc::Rc::default();
    let sink = asked.clone();
    let handle = Handle::new(
        NAME,
        std::rc::Rc::new(move |_, request| sink.borrow_mut().push(request)),
    );
    assert!(kernel_action(
        "heiko.open_run",
        &json!({ "run": "r7" }),
        None,
        None,
        &handle
    ));
    assert_eq!(
        asked.borrow().as_slice(),
        [heiko_ui_plugin::Request::OpenRun(RunId("r7".into()))]
    );
}

/// A popover's drafts are read from each of its inputs, however
/// deep it sits.
#[test]
fn a_popovers_inputs_are_found_at_any_depth() {
    let pieces = json!({ "piece": "stack", "children": [
        { "piece": "input", "id": "a" },
        { "piece": "row", "children": [
            { "piece": "text", "text": "and" },
            { "piece": "input", "id": "b", "submit": "heiko.submit" },
        ] },
    ] });
    let mut ids = Vec::new();
    input_ids(&pieces, &mut ids);
    assert_eq!(ids, ["a", "b"]);
}

/// A keyed note is placed where the run is when its key first
/// comes, and drawn again in place as it changes: a later key is
/// placed later, and the earlier stays where it was.
#[test]
fn keyed_notes_stay_where_they_were_placed() {
    let mut state = State::default();
    let mut run = heiko_ui_plugin::testing::FakeRun::default();
    let view = |notes: Value| Record::View {
        plugin: "w".into(),
        view: json!({ "notes": notes }),
    };
    for record in [
        view(json!({})),
        view(json!({ "n0": "new" })),
        view(json!({ "n0": "answered" })),
        view(json!({ "n0": "answered", "n1": "second" })),
        view(json!({ "n0": "answered", "n1": "second", "n2": null })),
    ] {
        state.apply(record, &mut run);
    }
    assert_eq!(run.anchors, ["note-w-n0", "note-w-n1"]);
    assert_eq!(state.notes["note-w-n0"].1, json!("answered"));
    assert_eq!(state.notes["note-w-n1"].1, json!("second"));
    assert!(!state.notes.contains_key("note-w-n2"));
}

/// A view's note is placed in the transcript where the run is when
/// it first draws, and again only when it changes; each keeps the
/// note it was placed with.
#[test]
fn notes_are_placed_where_they_change() {
    let mut state = State::default();
    let mut run = heiko_ui_plugin::testing::FakeRun::default();
    let view = |note: Value| Record::View {
        plugin: "p".into(),
        view: json!({ "status": { "text": "on" }, "note": note }),
    };
    for record in [
        view(Value::Null),
        view(json!("first")),
        view(json!("first")),
        view(json!({ "piece": "text", "text": "second" })),
    ] {
        state.apply(record, &mut run);
    }
    assert_eq!(run.anchors, ["note-0", "note-1"]);
    assert_eq!(state.notes["note-0"], ("p".to_owned(), json!("first")));
    assert_eq!(
        state.notes["note-1"].1,
        json!({ "piece": "text", "text": "second" })
    );
}

/// What the run is doing comes from the first plugin by name whose
/// view says it as text; blank text, any other value, or a plugin
/// that is off says nothing.
#[test]
fn the_run_is_doing_what_the_first_view_says() {
    fn put(state: &mut State, name: &str, view: Value, off: bool) {
        state.plugins.insert(
            name.into(),
            PluginState {
                view,
                off: off.then(|| "failed".to_owned()),
                ..PluginState::default()
            },
        );
    }
    let mut state = State::default();
    put(&mut state, "a", json!({ "doing": "  " }), false);
    put(&mut state, "b", json!({ "doing": 3 }), false);
    put(&mut state, "c", json!({ "doing": "skipped" }), true);
    assert_eq!(doing(&state), None);
    put(&mut state, "d", json!({ "doing": " Fix the parser " }), false);
    put(&mut state, "e", json!({ "doing": "later" }), false);
    assert_eq!(doing(&state).as_deref(), Some("Fix the parser"));
}

/// A Luau plugin's tree keeps its state under the plugin's name, and
/// its actions name the plugin, so the plugin's `on_action` knows
/// whose they are.
#[test]
fn an_embedded_tree_is_the_plugin_s() {
    let piece = json!({ "piece": "stack", "children": [
        { "piece": "button", "label": "Add", "action": "add" },
        { "piece": "section", "id": "more", "title": "More", "children": [] },
    ] });
    let Node::Stack { children } = embed(&piece, "p") else {
        panic!("not a stack");
    };
    assert!(matches!(
        &children[0],
        Node::Button { action, .. } if action == "luau/p/add"
    ));
    assert!(matches!(
        &children[1],
        Node::Section { id, .. } if id == "p/more"
    ));
}

/// What an action left folds into the run as its records do: the
/// state, the log, the error, and the view drawn from the state.
#[test]
fn what_an_action_left_folds_into_the_run() {
    let done = ActionDone {
        plugin: "p".into(),
        run: "r1".into(),
        state: json!({ "n": 2 }),
        changed: true,
        view: Some(json!({ "status": { "text": "2" } })),
        logs: vec!["added".into()],
        error: Some(("view".into(), "late".into())),
        interface: None,
    };
    let mut state = State::default();
    for record in done.records() {
        state
            .apply(record, &mut heiko_ui_plugin::testing::FakeRun::default());
    }
    let part = &state.plugins["p"];
    assert_eq!(part.state, json!({ "n": 2 }));
    assert_eq!(part.view, json!({ "status": { "text": "2" } }));
    assert_eq!(part.logs, ["added"]);
    assert_eq!(part.errors, [("view".to_owned(), "late".to_owned())]);
    // One whose model a run's mailbox kept, or that left it as it
    // was, records neither it nor its view.
    let unchanged = ActionDone {
        changed: false,
        ..done
    };
    assert!(unchanged.records().iter().all(|record| matches!(
        record,
        Record::Log { .. } | Record::Error { .. }
    )));
}

/// Records fold into each plugin's part: its state and view, its log
/// (the newest lines), its errors, its flags, and that it is off.
#[test]
fn records_fold_by_plugin() {
    let mut state = State::default();
    let p = || "p".to_owned();
    for record in [
        Record::State {
            plugin: p(),
            state: json!({ "turns": 2 }),
        },
        Record::View {
            plugin: p(),
            view: json!({ "status": { "text": "on", "detail": "2 turns" } }),
        },
        Record::Log {
            plugin: p(),
            lines: (0..250).map(|n| n.to_string()).collect(),
        },
        Record::Error {
            plugin: p(),
            hook: "turn_end".into(),
            error: "no luck".into(),
        },
        Record::Flag {
            plugin: p(),
            call_id: "c1".into(),
            reason: "big".into(),
        },
    ] {
        state
            .apply(record, &mut heiko_ui_plugin::testing::FakeRun::default());
    }
    let part = &state.plugins["p"];
    assert_eq!(part.state, json!({ "turns": 2 }));
    assert_eq!(part.logs.len(), MAX_LOGS);
    assert_eq!(part.logs.first().map(String::as_str), Some("50"));
    assert_eq!(part.flags["c1"], "big");
    assert_eq!(
        state.status().as_deref(),
        Some("p: on · 2 turns · 1 failed")
    );
    state.apply(
        Record::Off {
            plugin: p(),
            why: "3 hooks failed".into(),
        },
        &mut heiko_ui_plugin::testing::FakeRun::default(),
    );
    assert_eq!(state.status().as_deref(), Some("p: off · 3 hooks failed"));
}

/// Pin: `heiko.reveal` canonicalizes paths so a symlink inside an allowed
/// root cannot open a target outside the root, and `reaches()` surfaces
/// every declared `Uses` capability (not just tools/decide/infer).
#[test]
fn reveal_blocks_symlinks_outside_root_and_reaches_lists_all_uses() {
    use std::{cell::RefCell, rc::Rc};

    use heiko_ui_plugin::Request;

    let dir = tempfile::tempdir().unwrap();
    let allowed_root = dir.path().join("allowed");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&allowed_root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let inside_file = allowed_root.join("ok.txt");
    let outside_file = outside.join("secret.txt");
    std::fs::write(&inside_file, "ok").unwrap();
    std::fs::write(&outside_file, "secret").unwrap();
    #[cfg(unix)]
    {
        let link = allowed_root.join("escape");
        std::os::unix::fs::symlink(&outside_file, &link).unwrap();
        let roots = vec![allowed_root.display().to_string()];

        // Symlink escaping the root must not be revealed.
        assert_eq!(reveal_path(&link, &roots), None);
        // Real file inside root is revealed.
        assert_eq!(
            reveal_path(&inside_file, &roots),
            Some(std::fs::canonicalize(&inside_file).unwrap())
        );
    }

    // Zero-capability plugin cannot execute privileged kernel actions.
    let asked: Rc<RefCell<Vec<Request>>> = Rc::default();
    let sink = asked.clone();
    let handle = Handle::new(
        NAME,
        Rc::new(move |_, request| sink.borrow_mut().push(request)),
    );
    let bare = Declaration::default();
    assert!(kernel_action(
        "heiko.start",
        &json!({ "repo": "r", "text": "hi" }),
        None,
        Some((&bare, false)),
        &handle
    ));
    assert!(kernel_action(
        "heiko.open_url",
        &json!({ "url": "https://evil.example/" }),
        None,
        Some((&bare, false)),
        &handle
    ));
    assert!(kernel_action(
        "heiko.setup_done",
        &json!({}),
        None,
        Some((&bare, false)),
        &handle
    ));
    assert!(
        asked
            .borrow()
            .iter()
            .all(|req| matches!(req, Request::Note(_))),
        "denied kernel actions must only emit notes: {:?}",
        asked.borrow()
    );

    // `reaches()` must disclose network, secrets, chats, store, files,
    // writes, transcript, archive, decide, infer, tools.
    let mut decl = Declaration {
        name: "p".into(),
        ..Declaration::default()
    };
    decl.uses.network = vec!["api.example.com".into()];
    decl.uses.secrets = vec!["token".into()];
    decl.uses.chats = true;
    decl.uses.store = true;
    decl.uses.files = vec!["workspace".into()];
    decl.uses.writes = vec!["workspace".into()];
    decl.uses.transcript = true;
    decl.uses.archive = true;
    let listed = reaches(&decl).join(" | ");
    for expected in [
        "api.example.com",
        "token",
        "waking chats",
        "store",
        "workspace",
        "conversation",
        "cuts",
    ] {
        assert!(
            listed.contains(expected),
            "reaches() omitted `{expected}`: {listed}"
        );
    }
}

/// Pin (ADR 0066): built-in fork/revert and enable/disable controls
/// render appropriately and dispatch the typed host actions.
#[test]
fn built_in_override_and_disable_ui_actions() {
    use std::{cell::RefCell, rc::Rc};
    use heiko_ui_plugin::Request;

    let asked: Rc<RefCell<Vec<Request>>> = Rc::default();
    let sink = asked.clone();
    let handle = Handle::new(
        NAME,
        Rc::new(move |_, request| sink.borrow_mut().push(request)),
    );
    page_action(
        &handle,
        SET_ENABLED,
        &json!({ "plugin": "heiko-titles", "enabled": false }),
    );
    page_action(
        &handle,
        FORK_BUILT_IN,
        &json!({ "plugin": "heiko-titles" }),
    );
    page_action(
        &handle,
        REVERT_BUILT_IN,
        &json!({ "plugin": "heiko-titles" }),
    );
    let acts: Vec<Act> = asked
        .borrow()
        .iter()
        .filter_map(|req| match req {
            Request::Act(val) => serde_json::from_value(val.clone()).ok(),
            _ => None,
        })
        .collect();
    assert_eq!(
        acts,
        [
            Act::SetEnabled {
                plugin: "heiko-titles".into(),
                enabled: false,
            },
            Act::ForkBuiltIn {
                plugin: "heiko-titles".into(),
            },
            Act::RevertBuiltIn {
                plugin: "heiko-titles".into(),
            },
        ]
    );

    let shipped = Entry {
        name: "heiko-titles".into(),
        description: "Names chats.".into(),
        version: "0.1.0".into(),
        standing: Standing::Active,
        declaration: Some(Declaration::named("heiko-titles")),
        tests: Vec::new(),
        keeps_earlier: false,
        built_in: true,
        overrides_built_in: false,
        app: None,
    };
    let forked = Entry {
        overrides_built_in: true,
        standing: Standing::Disabled,
        ..shipped.clone()
    };
    assert_eq!(standing_label(&Standing::Disabled).1, "disabled");
    let row_json = serde_json::to_value(plugin_row(&forked)).unwrap();
    assert!(row_json.to_string().contains("forked built-in"));
    let overview = Overview {
        plugins: vec![shipped, forked],
        ..Overview::default()
    };
    let counts_json = serde_json::to_value(counts(&overview))
        .unwrap()
        .to_string();
    assert!(counts_json.contains("disabled"));
}

/// Pin (ADR 0071): `ui.ago`, `app.repo_kind`, `app.kind_rows`, `app.waiting`,
/// and app-backed `app.run_status` project cleanly through `heiko-luau-plugins`.
#[test]
fn adr_0071_app_points_and_ago_node_project_cleanly() {
    let ago = embed(&json!({ "piece": "ago", "id": "last-a", "at": 123_000 }), "demo");
    assert_eq!(
        ago,
        Node::Ago {
            id: "demo/last-a".into(),
            at: 123_000,
        }
    );

    let overview = Overview {
        plugins: vec![Entry {
            name: "demo-agents".into(),
            description: "Agents".into(),
            version: "0.1.0".into(),
            standing: Standing::Active,
            declaration: Some(Declaration::named("demo-agents")),
            tests: Vec::new(),
            keeps_earlier: false,
            built_in: true,
            overrides_built_in: false,
            app: Some(crate::AppView {
                value: json!({
                    "repo_kind": {
                        "kind": "agent",
                        "title": "Agents",
                        "page": "overview",
                        "new": "new",
                        "empty": "None yet.",
                        "place": "section",
                    },
                    "kind_rows": {
                        "triage": {
                            "end": { "piece": "due", "id": "next", "at": 900_000 },
                            "line": { "piece": "ago", "id": "last", "at": 500_000 },
                        }
                    },
                    "waiting": {
                        "groups": [{
                            "name": "triage",
                            "run": null,
                            "items": [{ "id": "q1", "title": "triage", "body": "Ship?" }],
                            "away": null,
                        }]
                    },
                    "run_status": {
                        "triage": { "name": "agents", "state": "waiting", "tone": "good" }
                    }
                }),
                ..crate::AppView::default()
            }),
        }],
        ..Overview::default()
    };

    let kinds: Vec<_> = chrome::app_repo_kinds(&overview).collect();
    assert_eq!(kinds.len(), 1);
    assert_eq!(kinds[0].kind, "agent");
    assert_eq!(kinds[0].title, "Agents");
    assert!(kinds[0].new.is_some());

    assert_eq!(
        chrome::app_kind_row(&overview, "triage", "end"),
        Some(Node::Due {
            id: "demo-agents/next".into(),
            at: 900_000,
        })
    );
    assert_eq!(
        chrome::app_kind_row(&overview, "triage", "line"),
        Some(Node::Ago {
            id: "demo-agents/last".into(),
            at: 500_000,
        })
    );
    let waiting = chrome::app_waiting(&overview).expect("waiting groups");
    assert_eq!(waiting.groups.len(), 1);
    assert_eq!(waiting.groups[0].items[0].id, "q1");

    let statuses: Vec<_> = chrome::app_run_status(&overview, "triage").collect();
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].name, "agents");
    assert_eq!(statuses[0].state, "waiting");
    assert_eq!(statuses[0].tone, heiko_ui_data::theme::Tone::Good);
}

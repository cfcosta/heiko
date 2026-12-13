use heiko_ui_plugin::{
    CardMark,
    Fold,
    NavEntry,
    RunInfo,
    points::{
        ComposerHint,
        InboxAction,
        InboxItem,
        InboxMark,
        InboxOpen,
        IssueBook,
        IssueColumn,
        IssueFilter,
        IssueHead,
        IssueMaker,
        IssueRef,
        IssueView,
        MoveAnswer,
        ProposedMove,
        SetupRepo,
    },
};
use serde_json::json;

use super::{
    actions::{FORK_BUILT_IN, REVERT_BUILT_IN, SET_ENABLED, reveal_path},
    commands::{command_of, input_ids},
    manager::{counts, plugin_row, reaches, standing_label},
    state::MAX_LOGS,
    *,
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
            project: "home".into(),
            repos: vec![heiko_ui_plugin::RepoId("home".into())],
            issue: None,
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
            for child in value["children"].as_array().into_iter().flatten() {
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
    let form =
        |text: &str| json!({ "composer": { "piece": "text", "text": text } });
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
    assert!(!kernel_action(
        "reset",
        &json!({}),
        Some(&run),
        caps,
        &handle
    ));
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

/// `heiko.draft` puts text in one of the plugin's own inputs, under its
/// name as its trees key them, and an empty text clears it (heiko-plan's
/// Edit, ADR 0085).
#[test]
fn a_draft_action_fills_the_plugins_own_input() {
    use std::{cell::RefCell, rc::Rc};

    use heiko_ui_plugin::Request;
    let asked: Rc<RefCell<Vec<Request>>> = Rc::default();
    let sink = asked.clone();
    let handle = Handle::new(
        NAME,
        Rc::new(move |_, request| sink.borrow_mut().push(request)),
    );
    let decl = Declaration {
        name: "heiko-plan".into(),
        ..Declaration::default()
    };
    let caps = Some((&decl, true));
    for text in ["1. Parse the header", ""] {
        assert!(kernel_action(
            "heiko.draft",
            &json!({ "id": "heiko-plan-editor", "text": text }),
            None,
            caps,
            &handle
        ));
    }
    assert_eq!(
        *asked.borrow(),
        [
            Request::Ui {
                key: "heiko-plan/heiko-plan-editor.draft".into(),
                value: Some(json!("1. Parse the header")),
            },
            Request::Ui {
                key: "heiko-plan/heiko-plan-editor.draft".into(),
                value: None,
            },
        ]
    );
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
        approval_digest: matches!(&standing, Standing::Waiting { .. })
            .then(|| "reviewed-build".to_owned()),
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
            approval_digest: None,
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
            approval_digest: matches!(&standing, Standing::Waiting { .. })
                .then(|| "reviewed-build".to_owned()),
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

/// An active plugin's `inbox`, of what it keeps of a project, is its
/// items of the project's inbox (ADR 0075): an item's actions are the
/// plugin's own, carried out in the project, and its way to the rest
/// one of the plugin's pages of the project. An item with no id, no
/// title or a state the interface has no icon for, an action with no
/// label or nothing to carry out, and a plugin that is not active, give
/// none.
#[test]
fn what_a_plugin_keeps_as_inbox_is_its_items_there() {
    let entry = |name: &str, standing: Standing| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        approval_digest: matches!(&standing, Standing::Waiting { .. })
            .then(|| "reviewed-build".to_owned()),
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
    let inbox = json!([
        { "id": "held-1", "icon": "shield", "title": "Constitution",
          "line": "Rule R6 holds a final answer", "at": 1700000000,
          "run": "run-1", "issue": "is-1",
          "detail": { "piece": "text", "text": "The answer" },
          "prompt": "This final answer is held",
          "actions": [
            { "label": "Send it back", "action": "send_back",
              "args": { "id": 1 }, "primary": true,
              "said": "You sent it back" },
            { "label": "Let it through", "action": "let_through" },
            { "label": "Does nothing" },
          ],
          "open": { "label": "All rules", "page": "rules",
                    "params": { "rule": "R6" } } },
        { "id": "asks-2", "status": "ask", "title": "Server" },
        { "id": "", "title": "No id" },
        { "id": "no-title" },
        { "id": "odd", "title": "Odd", "status": "no-such-state" },
    ]);
    let kept = crate::ProjectValues(
        [
            ("todo".to_owned(), json!({ "inbox": inbox })),
            ("empty".to_owned(), json!({ "inbox": {} })),
            ("new".to_owned(), json!({ "inbox": inbox })),
        ]
        .into(),
    );
    let items: Vec<InboxItem> =
        inbox_items(&overview, Some(&kept), "work").collect();
    assert_eq!(
        items,
        [
            InboxItem {
                id: "held-1".into(),
                mark: InboxMark::Icon(heiko_ui_data::assets::Icon::Shield),
                title: "Constitution".into(),
                line: "Rule R6 holds a final answer".into(),
                at: Some(1_700_000_000),
                run: Some(heiko_agent::tool::RunId("run-1".into())),
                issue: Some("is-1".into()),
                detail: Node::text("The answer"),
                prompt: "This final answer is held".into(),
                actions: vec![
                    InboxAction {
                        label: "Send it back".into(),
                        action: "luau-project/todo/send_back".into(),
                        args: json!({ "id": 1 }),
                        primary: true,
                        said: "You sent it back".into(),
                    },
                    InboxAction {
                        label: "Let it through".into(),
                        action: "luau-project/todo/let_through".into(),
                        args: Value::Null,
                        primary: false,
                        said: String::new(),
                    },
                ],
                open: Some(InboxOpen {
                    label: "All rules".into(),
                    link: project_page_link("todo", "rules", "work")
                        .param("rule", "R6"),
                }),
            },
            InboxItem {
                id: "asks-2".into(),
                mark: InboxMark::Status(heiko_ui_plugin::tree::State::Ask),
                title: "Server".into(),
                line: String::new(),
                at: None,
                run: None,
                issue: None,
                detail: Node::Spacer,
                prompt: String::new(),
                actions: Vec::new(),
                open: None,
            },
        ]
    );
    assert_eq!(inbox_items(&overview, None, "work").count(), 0);
}

/// What an active plugin keeps of the app as `inbox` is not one
/// project's: it is in every project's inbox, after the plugin's own
/// items there. Its id is told from a project's item of the same name
/// (`app:`), its actions are carried out in the app, and its way to the
/// rest is a page of the app. A plugin that is not active gives none.
#[test]
fn what_a_plugin_keeps_of_the_app_as_inbox_is_in_every_projects() {
    let entry = |name: &str, standing: Standing, app: Option<Value>| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        approval_digest: matches!(&standing, Standing::Waiting { .. })
            .then(|| "reviewed-build".to_owned()),
        standing,
        declaration: Some(Declaration::named(name)),
        tests: Vec::new(),
        keeps_earlier: false,
        built_in: false,
        overrides_built_in: false,
        app: app.map(|value| crate::AppView {
            value,
            ..crate::AppView::default()
        }),
    };
    let inbox = json!([
        { "id": "not-skills", "icon": "skill", "title": "Skills",
          "line": "1 folder is not a skill",
          "detail": { "piece": "text", "text": "notes" },
          "actions": [
            { "label": "Ignore it", "action": "ignore",
              "args": { "dir": "notes" }, "said": "You ignored it" },
          ],
          "open": { "label": "All skills", "page": "list",
                    "params": { "dir": "notes" } } },
    ]);
    let overview = Overview {
        plugins: vec![
            entry("skills", Standing::Active, Some(json!({ "inbox": inbox }))),
            entry("quiet", Standing::Active, Some(json!({ "nav": {} }))),
            entry("none", Standing::Active, None),
            entry("new", Standing::Failing, Some(json!({ "inbox": inbox }))),
        ],
        ..Overview::default()
    };
    let of_the_app = InboxItem {
        id: "app:not-skills".into(),
        mark: InboxMark::Icon(heiko_ui_data::assets::Icon::Skill),
        title: "Skills".into(),
        line: "1 folder is not a skill".into(),
        at: None,
        run: None,
        issue: None,
        detail: Node::text("notes"),
        prompt: String::new(),
        actions: vec![InboxAction {
            label: "Ignore it".into(),
            action: "luau-app/skills/ignore".into(),
            args: json!({ "dir": "notes" }),
            primary: false,
            said: "You ignored it".into(),
        }],
        open: Some(InboxOpen {
            label: "All skills".into(),
            link: app_page_link("skills", "list").param("dir", "notes"),
        }),
    };
    // With nothing kept of the project, and in each project alike.
    for project in ["work", "home"] {
        let items: Vec<InboxItem> =
            inbox_items(&overview, None, project).collect();
        assert_eq!(items, std::slice::from_ref(&of_the_app), "in {project}");
    }
    // After the plugin's own item of the project, which keeps its id
    // though the two are named alike.
    let kept = crate::ProjectValues(
        [(
            "skills".to_owned(),
            json!({ "inbox": [{ "id": "not-skills", "title": "Here" }] }),
        )]
        .into(),
    );
    let items: Vec<InboxItem> =
        inbox_items(&overview, Some(&kept), "work").collect();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].id, "not-skills");
    assert_eq!(items[0].title, "Here");
    assert_eq!(items[1], of_the_app);
}

/// The project's issues are the first active plugin's `issues` table of
/// the project: its actions are the plugin's own, carried out in the
/// project, its views its pages there, and an empty Luau table is an
/// empty list. A plugin that is not active, keeps no `issues` table, or
/// keeps one that is no book, gives none (ADR 0075).
#[test]
fn the_issue_book_is_the_first_active_plugins_issues() {
    let entry = |name: &str, standing: Standing| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        approval_digest: matches!(&standing, Standing::Waiting { .. })
            .then(|| "reviewed-build".to_owned()),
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
            entry("new", Standing::Failing),
            entry("notes", Standing::Active),
            entry("broken", Standing::Active),
            entry("tracker", Standing::Active),
            entry("later", Standing::Active),
        ],
        ..Overview::default()
    };
    let issues = json!({
        "columns": [
            { "id": "ready", "title": "Ready" },
            { "id": "done", "title": "Done" },
        ],
        "issues": [
            { "id": "is-1", "title": "Log once", "description": "Twice now.",
              "column": "ready", "priority": "P2", "maker": "agent",
              "made_in": "r1", "created": 1_700_000_000, "runs": ["r2"],
              "waits_on": [{ "id": "is-2", "title": "Jitter" }],
              "blocks": {}, "tags": ["mine"], "shown_by": "closed",
              "triage": [{ "label": "Close", "action": "triage",
                           "args": { "issue": "is-1", "to": "done" } }] },
            { "id": "is-2", "triage": {} },
        ],
        "moves": [
            { "id": "m1", "issue": "is-1", "run": "r2", "to": "done",
              "title": "Landed in agent", "line": "Landed. Move is-1 to Done?",
              "confirm": { "label": "Move to Done", "action": "confirm_move",
                           "args": { "move": "m1" } },
              "refuse": { "label": "Keep", "action": "refuse_move",
                          "args": { "move": "m1" } } },
        ],
        "filters": {},
        "views": [
            { "label": "Graph", "page": "graph", "params": { "depth": "2" } },
            { "label": "Beads", "page": "beads" },
            { "label": "No page" },
        ],
        "save": "save_issue",
        "edit": "edit_issue",
    });
    let kept = crate::ProjectValues(
        [
            ("new".to_owned(), json!({ "issues": issues })),
            ("notes".to_owned(), json!({ "home": { "rows": [] } })),
            ("broken".to_owned(), json!({ "issues": { "issues": 3 } })),
            ("tracker".to_owned(), json!({ "issues": issues })),
            ("later".to_owned(), json!({ "issues": { "save": "other" } })),
        ]
        .into(),
    );
    let book = issue_book(&overview, Some(&kept), "work").unwrap();
    let answer = |label: &str, action: &str| MoveAnswer {
        label: label.into(),
        action: format!("luau-project/tracker/{action}"),
        args: json!({ "move": "m1" }),
    };
    assert_eq!(
        book,
        IssueBook {
            columns: vec![
                IssueColumn {
                    id: "ready".into(),
                    title: "Ready".into(),
                },
                IssueColumn {
                    id: "done".into(),
                    title: "Done".into(),
                },
            ],
            issues: vec![
                IssueHead {
                    id: "is-1".into(),
                    title: "Log once".into(),
                    description: "Twice now.".into(),
                    column: "ready".into(),
                    priority: "P2".into(),
                    maker: IssueMaker::Agent,
                    made_in: Some(heiko_agent::tool::RunId("r1".into())),
                    created: Some(1_700_000_000),
                    runs: vec![heiko_agent::tool::RunId("r2".into())],
                    waits_on: vec![IssueRef {
                        id: "is-2".into(),
                        title: "Jitter".into(),
                    }],
                    blocks: Vec::new(),
                    tags: vec!["mine".into()],
                    shown_by: Some("closed".into()),
                    prs: Vec::new(),
                    github_issues: Vec::new(),
                    triage: vec![MoveAnswer {
                        label: "Close".into(),
                        action: "luau-project/tracker/triage".into(),
                        args: json!({ "issue": "is-1", "to": "done" }),
                    }],
                },
                IssueHead {
                    id: "is-2".into(),
                    ..IssueHead::default()
                },
            ],
            moves: vec![ProposedMove {
                id: "m1".into(),
                issue: "is-1".into(),
                run: Some(heiko_agent::tool::RunId("r2".into())),
                to: "done".into(),
                title: "Landed in agent".into(),
                line: "Landed. Move is-1 to Done?".into(),
                confirm: answer("Move to Done", "confirm_move"),
                refuse: answer("Keep", "refuse_move"),
            }],
            filters: Vec::<IssueFilter>::new(),
            views: vec![
                IssueView {
                    label: "Graph".into(),
                    link: project_page_link("tracker", "graph", "work")
                        .param("depth", "2"),
                },
                IssueView {
                    label: "Beads".into(),
                    link: project_page_link("tracker", "beads", "work"),
                },
            ],
            save: Some("luau-project/tracker/save_issue".into()),
            link_github: None,
            edit: Some("luau-project/tracker/edit_issue".into()),
        }
    );
    assert_eq!(book.in_column("ready").count(), 1);
    assert_eq!(book.moves_of("is-1").count(), 1);
    assert!(book.issue("is-2").is_some());
    // Nothing kept, or a plugin with no `issues` table alone.
    assert_eq!(issue_book(&overview, None, "work"), None);
    let none = crate::ProjectValues(
        [("notes".to_owned(), json!({ "home": { "rows": [] } }))].into(),
    );
    assert_eq!(issue_book(&overview, Some(&none), "work"), None);
}

/// The composer's suggestion is the first active plugin's `composer`
/// of the project with both its texts; a plugin that is not
/// active, or gives an empty text, gives none (ADR 0063).
#[test]
fn the_composer_hint_is_the_first_active_plugins_composer() {
    let entry = |name: &str, standing: Standing| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        approval_digest: matches!(&standing, Standing::Waiting { .. })
            .then(|| "reviewed-build".to_owned()),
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
    let kept = crate::ProjectValues(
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

/// A view's `composer_answer` is what the run's composer answers: the
/// first plugin's whose words are not blank, its action marked as the
/// plugin's; an off plugin's and a view without one give none.
#[test]
fn a_views_composer_answer_is_what_the_composer_answers() {
    let mut state = State::default();
    let mut run = heiko_ui_plugin::testing::FakeRun::default();
    let view = |plugin: &str, view: serde_json::Value| Record::View {
        plugin: plugin.into(),
        view,
    };
    state.apply(view("quiet", json!({})), &mut run);
    assert_eq!(run::composer_answer(&state), None);
    state.apply(
        view(
            "blank",
            json!({ "composer_answer": { "placeholder": "  ", "action": "own" } }),
        ),
        &mut run,
    );
    assert_eq!(
        run::composer_answer(&state),
        None,
        "blank words say nothing"
    );
    state.apply(
        view(
            "heiko-ask",
            json!({ "composer_answer": {
                "placeholder": " Or answer in your own words ",
                "action": "own",
                "args": { "call": "c1" },
            } }),
        ),
        &mut run,
    );
    assert_eq!(
        run::composer_answer(&state),
        Some(heiko_ui_plugin::points::ComposerAnswer {
            placeholder: "Or answer in your own words".into(),
            action: "luau/heiko-ask/own".into(),
            args: json!({ "call": "c1" }),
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
/// names a project, by its id as the param `project`, opens that page
/// of the project; one that names none, or another plugin's page, stays
/// as it is.
#[test]
fn a_views_link_to_its_page_of_a_project_opens_it() {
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
        json!({ "project": "p-docbert", "rule": "R2" }),
        Value::Null,
    ));
    assert_eq!(
        opened,
        project_page_link("rules-plugin", "rules", "p-docbert")
            .param("rule", "R2")
    );
    // One that names no project opens its page of the app (ADR 0050,
    // gap L).
    assert_eq!(
        to(link(json!({ "note": "a" }), Value::Null)),
        app_page_link("rules-plugin", "rules").param("note", "a")
    );
    assert_eq!(
        to(link(
            json!({ "project": "p-docbert" }),
            json!("heiko-decide")
        ))
        .plugin,
        Some("heiko-decide".into())
    );
}

/// A plugin's pages of the app (ADR 0050, gap L): its sidebar entry
/// opens the one `nav.page` names; its entry in a project's menu
/// opens its page of that project, and what `app` keeps as `menu`
/// follows it, as a tree of the app's; its setup step is drawn again
/// of the repositories picked; a map's nodes open its pages.
#[test]
fn a_plugins_pages_of_the_app_are_opened_from_its_places() {
    let app = crate::AppView {
        value: json!({
            "nav": { "detail": "3 notes" },
            "menu": { "piece": "button", "label": "Import", "action": "import", "args": {}, "kind": "plain" },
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
            approval_digest: None,
            standing: Standing::Active,
            declaration: Some(Declaration {
                nav: Some(crate::Nav {
                    label: "Your notes".into(),
                    icon: "memory".into(),
                    page: Some("notes".into()),
                }),
                project_menu: Some(crate::ProjectNav {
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
    let menu: Vec<Node> = project_menu(&overview, "shop").collect();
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
        [project_page_link("heiko-memory", "notes", "shop")]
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
    let asked: std::rc::Rc<std::cell::RefCell<Vec<heiko_ui_plugin::Request>>> =
        std::rc::Rc::default();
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
    put(
        &mut state,
        "d",
        json!({ "doing": " Fix the parser " }),
        false,
    );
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
        state.apply(record, &mut heiko_ui_plugin::testing::FakeRun::default());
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
        state.apply(record, &mut heiko_ui_plugin::testing::FakeRun::default());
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
        &json!({ "project": "p", "text": "hi" }),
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
    page_action(&handle, FORK_BUILT_IN, &json!({ "plugin": "heiko-titles" }));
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
        approval_digest: None,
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
    let counts_json =
        serde_json::to_value(counts(&overview)).unwrap().to_string();
    assert!(counts_json.contains("disabled"));
}

/// Pin (ADR 0071): `ui.ago`, `app.repo_kind`, `app.kind_rows`, `app.waiting`,
/// and app-backed `app.run_status` project cleanly through `heiko-luau-plugins`.
/// `app.kind_rows` and `app.run_status` are keyed by a project's id (ADR
/// 0075): each of heiko's own repositories of a kind is a project of one,
/// and its name keys nothing.
#[test]
fn adr_0071_app_points_and_ago_node_project_cleanly() {
    let ago = embed(
        &json!({ "piece": "ago", "id": "last-a", "at": 123_000 }),
        "demo",
    );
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
            approval_digest: None,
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
                        "p-triage": {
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
                        "p-triage": { "name": "agents", "state": "waiting", "tone": "good" }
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
        chrome::app_kind_row(&overview, "p-triage", "end"),
        Some(Node::Due {
            id: "demo-agents/next".into(),
            at: 900_000,
        })
    );
    assert_eq!(
        chrome::app_kind_row(&overview, "p-triage", "line"),
        Some(Node::Ago {
            id: "demo-agents/last".into(),
            at: 500_000,
        })
    );
    let waiting = chrome::app_waiting(&overview).expect("waiting groups");
    assert_eq!(waiting.groups.len(), 1);
    assert_eq!(waiting.groups[0].items[0].id, "q1");

    // The repository's name is no key.
    assert_eq!(chrome::app_kind_row(&overview, "triage", "end"), None);
    assert_eq!(chrome::app_run_status(&overview, "triage").count(), 0);
    let statuses: Vec<_> =
        chrome::app_run_status(&overview, "p-triage").collect();
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].name, "agents");
    assert_eq!(statuses[0].state, "waiting");
    assert_eq!(statuses[0].tone, heiko_ui_data::theme::Tone::Good);
}

/// ADR 0075, the page param: the project a plugin's page shows is named
/// by `PROJECT_PARAM`, `project`, whose value is the project's id. The
/// old `repo` param names no project: a link carrying it opens the page
/// of the app, with `repo` as any other param of the page.
#[test]
fn the_page_param_naming_a_project_is_project() {
    assert_eq!(PROJECT_PARAM, "project");
    let link = project_page_link("todo", "board", "p-1");
    assert_eq!(link.params.get("project").map(String::as_str), Some("p-1"));
    assert!(!link.params.contains_key("repo"));
    let piece = json!({ "piece": "link", "label": "Board", "to": {
        "plugin": null, "page": "board", "params": { "repo": "docbert" },
    } });
    match embed(&piece, "todo") {
        Node::Link { to, .. } => assert_eq!(
            to,
            app_page_link("todo", "board").param("repo", "docbert")
        ),
        other => panic!("not a link: {other:?}"),
    }
    // A page of a project qualifies its plugin's own links with it.
    let own = json!({ "piece": "link", "label": "Board", "to": {
        "plugin": null, "page": "board", "params": {},
    } });
    match embed_project(&own, "todo", "p-1") {
        Node::Link { to, .. } => {
            assert_eq!(to, project_page_link("todo", "board", "p-1"));
        }
        other => panic!("not a link: {other:?}"),
    }
}

/// ADR 0075, `heiko.start`: `{ project, repo?, text }` starts a run in
/// the project with that id, in its repository named `repo`, or in its
/// first when it names none. `heiko.open` opens a page of the project
/// `project` names.
#[test]
fn heiko_start_and_open_take_a_project() {
    use std::{cell::RefCell, rc::Rc};

    use heiko_ui_plugin::Request;
    let asked: Rc<RefCell<Vec<Request>>> = Rc::default();
    let sink = asked.clone();
    let handle = Handle::new(
        NAME,
        Rc::new(move |_, request| sink.borrow_mut().push(request)),
    );
    let mut decl = Declaration::default();
    decl.uses.chats = true;
    let caps = Some((&decl, false));
    assert!(kernel_action(
        "heiko.start",
        &json!({ "project": "p-1", "text": "go" }),
        None,
        caps,
        &handle
    ));
    assert!(kernel_action(
        "heiko.start",
        &json!({ "project": "p-1", "repo": "docs", "text": "write" }),
        None,
        caps,
        &handle
    ));
    assert!(open_own(
        "todo",
        "heiko.open",
        &json!({ "page": "board", "project": "p-1", "params": { "id": 7 } }),
        &handle
    ));
    // The old `repo` names no project: the page of the app.
    assert!(open_own(
        "todo",
        "heiko.open",
        &json!({ "page": "board", "repo": "docbert" }),
        &handle
    ));
    assert_eq!(
        asked.borrow().as_slice(),
        [
            Request::Start {
                project: "p-1".into(),
                repo: None,
                text: "go".into(),
            },
            Request::Start {
                project: "p-1".into(),
                repo: Some("docs".into()),
                text: "write".into(),
            },
            Request::Navigate(
                project_page_link("todo", "board", "p-1")
                    .param("id", "7")
                    .from(NAME)
            ),
            Request::Navigate(app_page_link("todo", "board").from(NAME)),
        ]
    );
}

/// ADR 0075, `ui.image`: an image's bytes are fetched by the project it
/// was kept in, `fetch.project`, as `Act::Blob { project }`; and what a
/// page of a project and a run's action ask the host name the project by
/// id, as `project`, never a repository's name.
#[test]
fn an_image_and_the_acts_name_the_project() {
    let piece = json!({
        "piece": "image", "key": "b1", "mime": "image/png",
        "fetch": { "blob": { "id": "b1" }, "project": "p-1" },
        "height": 4.0,
    });
    match embed(&piece, "shots") {
        Node::Image { fetch, .. } => assert_eq!(
            fetch,
            json!({
                "act": "blob", "plugin": "shots", "project": "p-1",
                "blob": { "id": "b1" },
            })
        ),
        other => panic!("not an image: {other:?}"),
    }
    assert_eq!(
        json!(Act::ProjectAction {
            plugin: "todo".into(),
            project: "p-1".into(),
            action: "add".into(),
            args: json!({}),
        }),
        json!({
            "act": "project_action", "plugin": "todo", "project": "p-1",
            "action": "add", "args": {},
        })
    );
    let run = RunInfo {
        id: RunId("r1".into()),
        project: "p-1".into(),
        repos: vec![
            heiko_ui_plugin::RepoId("home".into()),
            heiko_ui_plugin::RepoId("docs".into()),
        ],
        issue: None,
        live: false,
        title: String::new(),
        answer: None,
        context: 0,
        window: None,
    };
    let at = super::actions::RunAt::of(&run);
    assert_eq!(at.project.as_deref(), Some("p-1"));
    assert_eq!(at.repos, ["home", "docs"]);
    // An action of a run carries where it works: the old `repo` is no
    // field of it.
    let old: Result<Act, _> = serde_json::from_value(json!({
        "act": "project_action", "plugin": "todo", "repo": "docbert",
        "action": "add", "args": {},
    }));
    assert!(old.is_err(), "`repo` names no project: {old:?}");
}

/// ADR 0075, a declaration's field names: a package's declaration says
/// `project_nav`, `project_menu` and `hooks.project_data`; the old
/// `repo_nav`, `repo_menu` and `repo_data` are no fields of it, so one
/// that says them has none of the three, as with any unknown name.
#[test]
fn a_declaration_names_its_project_entries() {
    let declared: Declaration = serde_json::from_value(json!({
        "name": "todo",
        "pages": ["board"],
        "project_nav": { "label": "Todo", "page": "board", "icon": "list" },
        "project_menu": { "label": "Todo", "page": "board" },
        "hooks": { "project_data": true },
    }))
    .unwrap();
    assert_eq!(
        declared.project_nav,
        Some(crate::ProjectNav {
            label: "Todo".into(),
            page: "board".into(),
            icon: "list".into(),
        })
    );
    assert!(declared.project_menu.is_some());
    assert!(declared.hooks.project_data);
    let again = json!(declared);
    assert!(again.get("project_nav").is_some());
    assert!(again.get("repo_nav").is_none());

    let old: Declaration = serde_json::from_value(json!({
        "name": "todo",
        "pages": ["board"],
        "repo_nav": { "label": "Todo", "page": "board" },
        "repo_menu": { "label": "Todo", "page": "board" },
        "hooks": { "repo_data": true },
    }))
    .unwrap();
    assert_eq!(old.project_nav, None);
    assert_eq!(old.project_menu, None);
    assert!(!old.hooks.project_data);

    // Its entry under a project opens its page of that project, by id.
    let overview = Overview {
        plugins: vec![Entry {
            name: "todo".into(),
            description: String::new(),
            version: String::new(),
            approval_digest: None,
            standing: Standing::Active,
            declaration: Some(declared),
            tests: Vec::new(),
            keeps_earlier: false,
            built_in: false,
            overrides_built_in: false,
            app: None,
        }],
        ..Overview::default()
    };
    let entries: Vec<NavEntry> =
        project_nav_entries(&overview, None, "p-1").collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].to, project_page_link("todo", "board", "p-1"));
}

#[hegel::test(test_cases = 64)]
fn legacy_point_reach_draws_only_the_active_and_allowed_placements(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;
    use heiko_ui_plugin::points::SetupAt;

    let entry = Entry {
        name: "fixture".into(),
        description: String::new(),
        version: String::new(),
        approval_digest: None,
        standing: Standing::Active,
        declaration: Some(
            serde_json::from_value(json!({
                "name": "fixture",
                "pages": ["board"],
                "project_nav": { "label": "Project fixture", "page": "board" },
                "project_menu": { "label": "Menu fixture", "page": "board" }
            }))
            .unwrap(),
        ),
        tests: Vec::new(),
        keeps_earlier: false,
        built_in: true,
        overrides_built_in: false,
        app: Some(crate::AppView {
            value: json!({
                "menu": {
                    "piece": "button", "kind": "plain", "label": "App item",
                    "action": "chosen", "args": { "selection": "app" }
                }
            }),
            models: Some(json!({ "piece": "text", "text": "Model fixture" })),
            setup: Some(json!({
                "step": "step",
                "at": "before_repositories",
                "title": "Setup fixture",
                "heading": "Setup heading",
                "detail": "Setup detail",
                "body": { "piece": "text", "text": "Setup content" }
            })),
            ..crate::AppView::default()
        }),
    };
    let mut overview = Overview {
        plugins: vec![entry],
        ..Overview::default()
    };
    let first_project = tc.draw(gs::sampled_from(vec![
        "p-1",
        "project/with:separators",
        "工房",
    ]));
    let other_project =
        tc.draw(gs::sampled_from(vec!["p-2", "repo:secondary", "42"]));
    let fixed = [
        (Standing::Active, true, first_project),
        (Standing::Active, false, other_project),
        (Standing::Failing, false, first_project),
    ];
    let generated =
        (0..tc.draw(gs::integers::<u8>().max_value(10))).map(|_| {
            let standing = match tc.draw(gs::integers::<u8>().max_value(4)) {
                0 => Standing::Active,
                1 => Standing::Waiting {
                    grown: vec!["tools".into()],
                },
                2 => Standing::Failing,
                3 => Standing::Broken {
                    error: "invalid".into(),
                },
                _ => Standing::Disabled,
            };
            let built_in = tc.draw(gs::booleans());
            let project =
                tc.draw(gs::sampled_from(vec![first_project, other_project]));
            (standing, built_in, project)
        });
    for (standing, built_in, project) in fixed.into_iter().chain(generated) {
        let active = matches!(standing, Standing::Active);
        overview.plugins[0].standing = standing;
        overview.plugins[0].built_in = built_in;

        let nav =
            project_nav_entries(&overview, None, project).collect::<Vec<_>>();
        let menu = project_menu(&overview, project).collect::<Vec<_>>();
        let models = models_section(&overview);
        let setup = setup_steps(&overview, &[]);
        assert_eq!(nav.len(), usize::from(active));
        assert_eq!(menu.len(), 2 * usize::from(active));
        assert_eq!(setup.len(), usize::from(active && built_in));
        if active {
            let expected_link = Link::page("luau-plugins")
                .param("entry", "fixture")
                .param("page", "board")
                .param("project", project);
            assert_eq!(nav[0].label, "Project fixture");
            assert_eq!(nav[0].to, expected_link);
            assert!(matches!(
                &menu[0],
                Node::Row { children } if matches!(
                    children.last(),
                    Some(Node::Link { label, to }) if label == "Menu fixture" && to == &expected_link
                )
            ));
            assert!(matches!(
                &menu[1],
                Node::Button { label, action, args, .. }
                    if label == "App item" && action == &format!("{LUAU_APP}fixture/chosen")
                        && args == &json!({ "selection": "app" })
            ));
            assert_eq!(
                models,
                Some(Node::stack([Node::text("Model fixture")]))
            );
        } else {
            assert_eq!(models, None);
        }
        if active && built_in {
            assert_eq!(setup[0].step, "fixture/step");
            assert_eq!(setup[0].at, SetupAt::BeforeRepositories);
            assert_eq!(setup[0].title, "Setup fixture");
            assert_eq!(setup[0].heading, "Setup heading");
            assert_eq!(setup[0].body, Node::text("Setup content"));
        }
    }
}

/// ADR 0075, the plugins repository's own project and a setting's
/// scope: a project's id says neither its name nor which project the
/// plugins repository is, so the host says both (`Overview::projects`,
/// `Overview::own_project`). "Applies to" names each project by its
/// name and scopes by its id, without the plugins repository's own;
/// the chats writing plugins are the runs of that project; and
/// `/plugin` starts a chat in it, by id.
#[test]
fn the_host_names_the_projects_and_the_plugins_repositorys_own() {
    use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

    use heiko_ui_plugin::{PluginValue, Request, ViewCx};
    let overview = |own: Option<&str>| Overview {
        projects: vec![
            crate::ProjectName {
                id: "p-1".into(),
                name: "Acme".into(),
            },
            crate::ProjectName {
                id: "p-own".into(),
                name: crate::REPO.into(),
            },
        ],
        own_project: own.map(str::to_owned),
        ..Overview::default()
    };
    let kept = heiko_ui_plugin::testing::ProjectValues::new(&BTreeMap::from([
        ("p-1".to_owned(), crate::ProjectValues::default()),
        ("p-own".to_owned(), crate::ProjectValues::default()),
    ]));
    let projects = kept.refs();
    let run = |id: &str, project: &str| RunInfo {
        id: RunId(id.into()),
        project: project.into(),
        repos: Vec::new(),
        issue: None,
        live: false,
        title: format!("chat {id}"),
        answer: None,
        context: 0,
        window: None,
    };
    let runs = || {
        vec![
            (run("r1", "p-1"), PluginValue::typed(State::default())),
            (run("r2", "p-own"), PluginValue::typed(State::default())),
        ]
    };
    let cards = |_: &RunId| Vec::new();
    let asked: Rc<RefCell<Vec<Request>>> = Rc::default();
    let settings = crate::LuauSettings::default();
    let params = BTreeMap::new();
    let plugin = LuauPluginsUi;
    let data = overview(Some("p-own"));
    let view_of = |data| {
        let sink = asked.clone();
        ViewCx::new(
            &plugin,
            None,
            data,
            &settings,
            &projects,
            None,
            &params,
            false,
            1200.0,
            Handle::new(
                NAME,
                Rc::new(move |_, request| sink.borrow_mut().push(request)),
            ),
            &runs,
            &cards,
        )
    };
    let mut view = view_of(&data);
    let row = serde_json::to_value(manager::scopes("todo", &view)).unwrap();
    let text = row.to_string();
    assert!(text.contains(r#""label":"Acme""#), "{text}");
    // A segment each, which shows that scope's settings when clicked.
    assert!(text.contains(r#""value":"p-1""#), "{text}");
    assert!(text.contains(r#""action":"scope-to""#), "{text}");
    assert!(
        !text.contains("p-own"),
        "its own project is no scope: {text}"
    );
    assert!(!text.contains(crate::REPO), "{text}");
    let listed = serde_json::to_value(manager::chats(&view))
        .unwrap()
        .to_string();
    assert!(listed.contains("chat r2"), "{listed}");
    assert!(!listed.contains("chat r1"), "{listed}");
    manager::start_plugin_chat("a todo list", &mut view);
    assert_eq!(
        asked.borrow().as_slice(),
        [Request::Start {
            project: "p-own".into(),
            repo: None,
            text: format!("/{} a todo list", crate::SKILL),
        }]
    );
    // Before the host lists the plugins repository, there is no project
    // to start in: its name is no id.
    asked.borrow_mut().clear();
    let unlisted = overview(None);
    let mut view = view_of(&unlisted);
    manager::start_plugin_chat("a todo list", &mut view);
    assert!(
        matches!(asked.borrow().as_slice(), [Request::Note(_)]),
        "{:?}",
        asked.borrow()
    );
    assert!(
        !serde_json::to_value(manager::chats(&view))
            .unwrap()
            .to_string()
            .contains("chat r"),
        "no run is the plugins repository's by name"
    );
}

/// A package's rewrite is named for the run, live as its record comes
/// and stored from its details, each with its own name, and draws as a
/// row under the package's name: what it says it did, and the context
/// before and after.
#[test]
fn a_packages_rewrite_names_itself() {
    use heiko_ui_plugin::{Fold as _, testing::FakeRun};
    let mut state = State::default();
    let mut run = FakeRun::default();
    state.apply(
        Record::Rewrote {
            plugin: "heiko-fast-compaction".into(),
            says: Some("Rewrote the context at the end of the turn".into()),
            body: None,
        },
        &mut run,
    );
    state.rewritten(
        json!({
            "plugin": "heiko-compaction",
            "details": null,
            "says": "Summarized the conversation so far",
            "body": { "piece": "markdown", "text": "## Goal\nship it" },
        }),
        &mut run,
    );
    assert_eq!(run.rewrites, ["rewrite-0", "rewrite-1"]);
    assert_eq!(
        state.rewrites["rewrite-0"],
        super::RewriteEntry {
            plugin: "heiko-fast-compaction".to_owned(),
            says: Some("Rewrote the context at the end of the turn".to_owned()),
            body: None,
        }
    );
    assert_eq!(
        state.rewrites["rewrite-1"],
        super::RewriteEntry {
            plugin: "heiko-compaction".to_owned(),
            says: Some("Summarized the conversation so far".to_owned()),
            body: Some(
                json!({ "piece": "markdown", "text": "## Goal\nship it" })
            ),
        }
    );
    // Details of a rewrite no package made name nothing.
    state.rewritten(json!({ "summary": "x" }), &mut run);
    assert_eq!(run.rewrites.len(), 2);
}

/// A note that names its icon or its state, with no body and no
/// actions, is a step of its plugin's (the goal's checks on the
/// `inbox-stopped` board): its words the subject, its receipt at the
/// end, the icon it names when done; one with a body keeps its line.
#[test]
fn a_note_that_names_its_icon_or_state_is_a_step() {
    use heiko_ui_plugin::tree::{Node, StepState};
    let step = |note: Value| {
        Node::read(&super::run::note_line("heiko-goal", "g0", &note).unwrap())
    };
    assert_eq!(
        step(json!({
            "text": "Not met yet at check 1",
            "receipt": "p 0.12",
            "icon": "goal",
        })),
        Node::Step {
            tool: "heiko-goal".into(),
            kind: None,
            subject: "Not met yet at check 1".into(),
            receipt: "p 0.12".into(),
            state: StepState::Done,
            icon: Some("goal".into()),
        }
    );
    assert_eq!(
        step(json!({ "text": "Stopped", "state": "failed" })),
        Node::Step {
            tool: "heiko-goal".into(),
            kind: None,
            subject: "Stopped".into(),
            receipt: String::new(),
            state: StepState::Failed,
            icon: None,
        }
    );
    let opens = step(json!({
        "text": "Kept",
        "icon": "goal",
        "body": { "piece": "text", "text": "why" },
    }));
    assert!(!matches!(opens, Node::Step { .. }), "{opens:?}");
    // A plain note is the words it was.
    let plain = step(json!({ "text": "Kept" }));
    assert!(!matches!(plain, Node::Step { .. }), "{plain:?}");
}

#[test]
fn run_row_preserves_danger_and_info_tones() {
    use heiko_ui_data::theme::Tone;

    for (name, expected) in [
        ("good", Tone::Good),
        ("warn", Tone::Warn),
        ("bad", Tone::Danger),
        ("danger", Tone::Danger),
        ("info", Tone::Info),
        ("quiet", Tone::Quiet),
        ("unknown", Tone::Quiet),
    ] {
        let state = with_views(&[(
            "p",
            json!({ "row": { "line": "status", "tone": name } }),
        )]);
        assert_eq!(row(&state).unwrap().tone, expected, "tone={name}");
    }
}

#[hegel::test(test_cases = 100)]
fn luau_tone_names_agree_across_row_card_stat_and_app_run_status(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;
    use heiko_ui_data::theme::Tone;

    let name: Option<String> = tc.draw(gs::optional(hegel::one_of!(
        gs::sampled_from(vec![
            "good".to_owned(),
            "warn".to_owned(),
            "bad".to_owned(),
            "danger".to_owned(),
            "info".to_owned(),
            "quiet".to_owned(),
            "neutral".to_owned(),
        ]),
        gs::text().max_size(12),
    )));
    let expected = name.as_deref().map_or(Tone::Quiet, Tone::from_luau_name);
    let tone_json = match &name {
        Some(name) => json!(name),
        None => Value::Null,
    };

    let state = with_views(&[(
        "p",
        json!({
            "row": { "line": "status", "tone": tone_json },
            "calls": {
                "c1": {
                    "stat": {
                        "name": "p",
                        "state": "ok",
                        "tone": tone_json,
                    }
                }
            },
        }),
    )]);
    assert_eq!(row(&state).unwrap().tone, expected);
    assert_eq!(run::card_stat(&state, "c1").unwrap().tone, expected);

    let overview = Overview {
        plugins: vec![Entry {
            name: "p".into(),
            description: String::new(),
            version: "0.1.0".into(),
            approval_digest: None,
            standing: Standing::Active,
            declaration: Some(Declaration::named("p")),
            tests: Vec::new(),
            keeps_earlier: false,
            built_in: false,
            overrides_built_in: false,
            app: Some(crate::AppView {
                value: json!({
                    "run_status": {
                        "proj-1": { "state": "ok", "tone": tone_json }
                    }
                }),
                ..Default::default()
            }),
        }],
        ..Default::default()
    };
    let statuses: Vec<_> =
        chrome::app_run_status(&overview, "proj-1").collect();
    assert_eq!(statuses[0].tone, expected);
}

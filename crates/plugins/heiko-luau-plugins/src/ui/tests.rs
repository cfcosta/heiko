use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    CardMark,
    Fold,
    NavEntry,
    OwnerId,
    RunInfo,
    Scope,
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
        MoveAnswer,
        ProposedMove,
    },
};
use serde_json::json;

use super::{
    actions::reveal_path,
    commands::{command_of, input_ids},
    state::MAX_LOGS,
    *,
};
use crate::{Entry, EntryState, PluginOrigin, Record};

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
            owner: heiko_ui_plugin::OwnerId::Personal,
            checkout: Some(heiko_ui_plugin::RepoId("home".into())),
            issue: None,
            live,
            title: String::new(),
            answer: None,
            context: 0,
            window: None,
        },
        call_id: "c1".into(),
        tool: "issue_update".into(),
        keys: Vec::new(),
        data: Default::default(),
        summary: String::new(),
        cut: None,
    };
    let buttons = |node: &Node| -> Vec<(String, Value)> {
        use heiko_ui_client::plan::Node as PlanNode;
        use heiko_ui_plugin::tree::Act as TreeAct;
        let Some((root, bindings)) = node.plan_parts() else {
            return Vec::new();
        };
        let mut found = Vec::new();
        fn walk(
            node: &PlanNode,
            bindings: &std::collections::BTreeMap<u64, TreeAct>,
            found: &mut Vec<(String, Value)>,
        ) {
            match node {
                PlanNode::Styled { content, .. } => {
                    walk(content, bindings, found)
                }
                PlanNode::Button { label, binding, .. } => {
                    if let Some(TreeAct::Plugin { args, .. }) =
                        bindings.get(&binding.0)
                    {
                        found.push((label.clone(), args.clone()));
                    }
                }
                PlanNode::Stack { children, .. }
                | PlanNode::Row { children, .. } => {
                    for child in children {
                        walk(child, bindings, found);
                    }
                }
                _ => {}
            }
        }
        walk(root, bindings, &mut found);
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
    let done = ActionReply {
        plugin: "p".into(),
        run: Some(RunId("r1".into())),
        error: None,
        interface: Some(crate::InterfaceAction::Composer(
            "about the note".into(),
        )),
    };
    LuauPluginsUi.reply(serde_json::to_value(&done).unwrap(), &handle);
    let asked = asked.borrow();
    assert_eq!(&**asked, &[Request::Composer("about the note".into())]);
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
    let caps = (&decl, false);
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
            Request::Send {
                run: Some(run.clone()),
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
/// name as its trees key them, and an empty text clears it.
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
        name: "my-plugin".into(),
        ..Declaration::default()
    };
    let caps = (&decl, true);
    for text in ["1. Parse the header", ""] {
        assert!(kernel_action(
            "heiko.draft",
            &json!({ "id": "editor", "text": text }),
            None,
            caps,
            &handle
        ));
    }
    assert_eq!(
        *asked.borrow(),
        [
            Request::Ui {
                key: "my-plugin/editor.draft".into(),
                value: Some(json!("1. Parse the header")),
            },
            Request::Ui {
                key: "my-plugin/editor.draft".into(),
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
    let Some(banner_node) = drawn(&state, "banner") else {
        panic!("missing banner");
    };
    let Some((_, bindings)) = banner_node.plan_parts() else {
        panic!("not a plan: {banner_node:?}");
    };
    let actions: Vec<&str> = bindings
        .values()
        .map(|act| match act {
            heiko_ui_plugin::tree::Act::Plugin { action, .. } => {
                action.as_str()
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(actions, [format!("{LUAU}a/go"), format!("{LUAU}b/go")]);
    assert_eq!(drawn(&state, "inspector"), None);

    state.plugins.get_mut("b").unwrap().off = Some("failed".into());
    let single = drawn(&state, "banner").expect("single banner");
    let (_, single_bindings) = single.plan_parts().expect("plan");
    assert_eq!(single_bindings.len(), 1);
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
            state: EntryState::Active {
                declaration: std::sync::Arc::new(Declaration {
                    owner_nav: Some(crate::Nav {
                        label: "Skills".into(),
                        icon: "skill".into(),
                        page: "library".into(),
                    }),
                    listed_commands: true,
                    ..Declaration::named("heiko-skills")
                }),
                app: Some(std::sync::Arc::new(app)),
                origin: PluginOrigin::BuiltIn {
                    setup: None,
                    overridden: false,
                },
            },
            tests: Vec::new(),
        }],
        ..Overview::default()
    };
    let listed = commands(&overview, OwnerId::Personal, None);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "release-notes");
    assert_eq!(listed[0].hint, "Writes release notes");
    assert_eq!(
        command_of(&overview, OwnerId::Personal, "release-notes")
            .map(|(plugin, _)| plugin.name),
        Some("heiko-skills")
    );
    let nav: Vec<NavEntry> =
        owner_nav_entries(&overview, None, OwnerId::Personal).collect();
    assert_eq!(nav.len(), 1);
    assert_eq!(nav[0].detail.as_deref(), Some("2 skills"));

    let agent = heiko_ui_plugin::agents::AgentId::allocate().scope();
    assert!(commands(&overview, agent, None).is_empty());
    assert!(command_of(&overview, agent, "release-notes").is_none());
    let mut info = heiko_ui_plugin::OwnerInfo::new("Milo");
    std::sync::Arc::make_mut(&mut info.data).0.insert(
        "heiko-skills".into(),
        json!({"commands":{"receipts":"Read receipts"}, "nav":{"detail":"1 skill"}}),
    );
    let listed = commands(&overview, agent, Some(&info));
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "receipts");
    assert_eq!(listed[0].target, heiko_ui_plugin::CommandTarget::Prompt);
    let nav = owner_nav_entries(&overview, Some(&info.data), agent)
        .next()
        .unwrap();
    assert_eq!(nav.detail.as_deref(), Some("1 skill"));
    assert_eq!(nav.to, page_link("heiko-skills", "library", agent.into()));
}

/// An active plugin's `inbox`, of what it keeps of a workspace, is its
/// items of the workspace's inbox (ADR 0075): an item's actions are the
/// plugin's own, carried out in the workspace, and its way to the rest
/// one of the plugin's pages of the workspace. An item with no id, no
/// title or a state the interface has no icon for, an action with no
/// label or nothing to carry out, and a plugin that is not active, give
/// none.
#[test]
fn what_a_plugin_keeps_as_inbox_is_its_items_there() {
    let entry = |name: &str, active: bool| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        state: if active {
            EntryState::Active {
                declaration: std::sync::Arc::new(Declaration::named(name)),
                app: None,
                origin: PluginOrigin::User {},
            }
        } else {
            EntryState::Failing {
                source: crate::PackageSource::User,
            }
        },
        tests: Vec::new(),
    };
    let overview = Overview {
        plugins: vec![
            entry("todo", true),
            entry("empty", true),
            entry("new", false),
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
                    "params": { "entry":"another", "page":"other", "scope":"personal", "owner":"personal", "rule": "R6" } } },
        { "id": "asks-2", "status": "ask", "title": "Server" },
        { "id": "", "title": "No id" },
        { "id": "no-title" },
        { "id": "odd", "title": "Odd", "status": "no-such-state" },
    ]);
    let kept = crate::OwnerValues(
        [
            ("todo".to_owned(), json!({ "inbox": inbox })),
            ("empty".to_owned(), json!({ "inbox": {} })),
            ("new".to_owned(), json!({ "inbox": inbox })),
        ]
        .into(),
    );
    let items: Vec<InboxItem> =
        inbox_items(&overview, Some(&kept), OwnerId::Personal);
    assert_eq!(
        items,
        [
            InboxItem {
                id: "owner/todo/held-1".into(),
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
                        action: "luau-owner/todo/send_back".into(),
                        args: json!({ "id": 1 }),
                        primary: true,
                        said: "You sent it back".into(),
                    },
                    InboxAction {
                        label: "Let it through".into(),
                        action: "luau-owner/todo/let_through".into(),
                        args: Value::Null,
                        primary: false,
                        said: String::new(),
                    },
                ],
                open: Some(InboxOpen {
                    label: "All rules".into(),
                    link: page_link("todo", "rules", OwnerId::Personal.into())
                        .param("rule", "R6"),
                }),
            },
            InboxItem {
                id: "owner/todo/asks-2".into(),
                mark: InboxMark::Status(heiko_ui_plugin::tree::State::Ask),
                title: "Server".into(),
                line: String::new(),
                at: None,
                run: None,
                issue: None,
                detail: Node::empty(),
                prompt: String::new(),
                actions: Vec::new(),
                open: None,
            },
        ]
    );
    assert_eq!(inbox_items(&overview, None, OwnerId::Personal).len(), 0);
}

/// What an active plugin keeps of the app as `inbox` is not one
/// owner's: it is in every workspace's inbox, after the plugin's own
/// items there. Its id is told from a workspace's item of the same name
/// (`app:`), its actions are carried out in the app, and its way to the
/// rest is a page of the app. A plugin that is not active gives none.
#[test]
fn what_a_plugin_keeps_of_the_app_as_inbox_is_in_every_owners() {
    let entry = |name: &str, app: Option<Value>| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        state: EntryState::Active {
            declaration: std::sync::Arc::new(Declaration::named(name)),
            app: app.map(|value| {
                std::sync::Arc::new(crate::AppView {
                    value,
                    ..crate::AppView::default()
                })
            }),
            origin: PluginOrigin::User {},
        },
        tests: Vec::new(),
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
            entry("skills", Some(json!({ "inbox": inbox }))),
            entry("quiet", Some(json!({ "nav": {} }))),
            entry("none", None),
        ],
        ..Overview::default()
    };
    let of_the_app = InboxItem {
        id: "app/skills/not-skills".into(),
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
            link: page_link("skills", "list", Scope::App).param("dir", "notes"),
        }),
    };
    // With nothing kept of the workspace, and in each workspace alike.
    for owner in [
        OwnerId::Personal,
        heiko_ui_plugin::agents::AgentId::allocate().scope(),
    ] {
        let items: Vec<InboxItem> = inbox_items(&overview, None, owner);
        assert_eq!(items, std::slice::from_ref(&of_the_app), "in {owner}");
    }
    // Keep both notices even when the package reuses an id.
    let kept = crate::OwnerValues(
        [(
            "skills".to_owned(),
            json!({ "inbox": [{ "id": "not-skills", "title": "Here" }] }),
        )]
        .into(),
    );
    let items: Vec<InboxItem> =
        inbox_items(&overview, Some(&kept), OwnerId::Personal);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].id, "owner/skills/not-skills");
    assert_eq!(items[0].title, "Here");
    assert_eq!(items[1], of_the_app);

    // Two packages can share a local id, even one resembling an app id.
    let kept = crate::OwnerValues(
        [
            (
                "skills".into(),
                json!({"inbox":[{"id":"app:not-skills","title":"One"}]}),
            ),
            (
                "quiet".into(),
                json!({"inbox":[{"id":"app:not-skills","title":"Two"}]}),
            ),
        ]
        .into(),
    );
    let ids: std::collections::HashSet<_> =
        inbox_items(&overview, Some(&kept), OwnerId::Personal)
            .into_iter()
            .map(|item| item.id)
            .collect();
    assert_eq!(ids.len(), 3);
}

/// The owner's issues are the first active plugin's `issues` table of
/// the owner: its actions are the plugin's own, carried out in the
/// owner, its views its pages there, and an empty Luau table is an
/// empty list. A plugin that is not active, keeps no `issues` table, or
/// keeps one that is no book, gives none (ADR 0075).
#[test]
fn the_issue_book_is_the_first_active_plugins_issues() {
    let entry = |name: &str, active: bool| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        state: if active {
            EntryState::Active {
                declaration: std::sync::Arc::new(Declaration::named(name)),
                app: None,
                origin: PluginOrigin::User {},
            }
        } else {
            EntryState::Failing {
                source: crate::PackageSource::User,
            }
        },
        tests: Vec::new(),
    };
    let overview = Overview {
        plugins: vec![
            entry("new", false),
            entry("notes", true),
            entry("broken", true),
            entry("tracker", true),
            entry("later", true),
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
        "priorities": ["Now", "Later"],
        "save": "save_issue",
        "edit": "edit_issue",
    });
    let kept = crate::OwnerValues(
        [
            ("new".to_owned(), json!({ "issues": issues })),
            ("notes".to_owned(), json!({ "home": { "rows": [] } })),
            ("broken".to_owned(), json!({ "issues": { "issues": 3 } })),
            ("tracker".to_owned(), json!({ "issues": issues })),
            ("later".to_owned(), json!({ "issues": { "save": "other" } })),
        ]
        .into(),
    );
    let book = issue_book(&overview, Some(&kept)).unwrap();
    let answer = |label: &str, action: &str| MoveAnswer {
        label: label.into(),
        action: format!("luau-owner/tracker/{action}"),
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
                        action: "luau-owner/tracker/triage".into(),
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
            priorities: vec!["Now".into(), "Later".into()],
            save: Some("luau-owner/tracker/save_issue".into()),
            link_github: None,
            edit: Some("luau-owner/tracker/edit_issue".into()),
        }
    );
    assert_eq!(book.in_column("ready").count(), 1);
    assert_eq!(book.moves_of("is-1").count(), 1);
    assert!(book.issue("is-2").is_some());
    // Nothing kept, or a plugin with no `issues` table alone.
    assert_eq!(issue_book(&overview, None), None);
    let none = crate::OwnerValues(
        [("notes".to_owned(), json!({ "home": { "rows": [] } }))].into(),
    );
    assert_eq!(issue_book(&overview, Some(&none)), None);
}

/// The composer's suggestion is the first active plugin's `composer`
/// of the workspace with both its texts; a plugin that is not
/// active, or gives an empty text, gives none (ADR 0063).
#[test]
fn the_composer_hint_is_the_first_active_plugins_composer() {
    let entry = |name: &str, active: bool| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        state: if active {
            EntryState::Active {
                declaration: std::sync::Arc::new(Declaration::named(name)),
                app: None,
                origin: PluginOrigin::User {},
            }
        } else {
            EntryState::Failing {
                source: crate::PackageSource::User,
            }
        },
        tests: Vec::new(),
    };
    let overview = Overview {
        plugins: vec![
            entry("failing", false),
            entry("blank", true),
            entry("suggests", true),
            entry("later", true),
        ],
        ..Overview::default()
    };
    let composer = |placeholder: &str, prompt: &str| json!({ "composer": { "placeholder": placeholder, "prompt": prompt } });
    let kept = crate::OwnerValues(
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
    let mut state = State::default();
    let mut run = heiko_ui_plugin::testing::FakeRun::default();
    run.calls.insert("c1".into());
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
    run.calls.insert("c2".into());
    run.marks.clear();
    state.apply(view(), &mut run);
    assert_eq!(run.marks.keys().collect::<Vec<_>>(), ["c2"]);
    assert_eq!(run.marks["c2"], CardMark::Flagged);
}

/// A link in a run's view to one of the plugin's own pages that
/// names a workspace, by its id as the param `owner`, opens that page
/// of the owner; one that names none, or another plugin's page, stays
/// as it is.
#[test]
fn a_views_link_to_its_page_of_a_owner_opens_it() {
    let link = |params: Value, plugin: Value| {
        json!({ "piece": "link", "label": "Review", "to": {
            "plugin": plugin, "page": "rules", "params": params,
        } })
    };
    let to = |piece: Value| {
        let embedded = embed(&piece, "rules-plugin");
        let (_, bindings) = embedded.plan_parts().expect("plan");
        bindings
            .values()
            .find_map(|act| match act {
                heiko_ui_plugin::tree::Act::Navigate(link) => {
                    Some(link.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("not a link: {embedded:?}"))
    };
    let broken =
        embed(&link(json!({"owner":"ghost"}), Value::Null), "rules-plugin");
    assert!(broken.plan_parts().unwrap().1.is_empty());
    let other = heiko_ui_plugin::agents::AgentId::allocate().scope();
    let bound = embed_page(
        &link(json!({"owner":other}), Value::Null),
        "rules-plugin",
        OwnerId::Personal.into(),
    );
    let (_, bindings) = bound.plan_parts().unwrap();
    assert!(
        matches!(bindings.values().next(),Some(heiko_ui_plugin::tree::Act::Navigate(link))
        if *link == page_link("rules-plugin","rules",OwnerId::Personal.into()))
    );
    let opened = to(link(
        json!({ "owner": "personal", "entry":"another", "page":"other", "scope":"personal", "rule": "R2" }),
        Value::Null,
    ));
    assert_eq!(
        opened,
        page_link("rules-plugin", "rules", OwnerId::Personal.into())
            .param("rule", "R2")
    );
    // One that names no workspace opens its page of the app (ADR 0050,
    // gap L).
    assert_eq!(
        to(link(json!({ "note": "a" }), Value::Null)),
        page_link("rules-plugin", "rules", Scope::App).param("note", "a")
    );
    assert_eq!(
        to(link(json!({ "owner": "personal" }), json!("heiko-decide"))).plugin,
        Some("heiko-decide".into())
    );
}

/// App navigation, setup and graph links use the same app scope.
#[test]
fn a_plugins_pages_of_the_app_are_opened_from_its_places() {
    let app = crate::AppView {
        value: json!({
            "nav": { "detail": "3 notes" },
        }),
        ..crate::AppView::default()
    };
    let setup = Some(json!({
        "step": "memories", "at": "extension", "title": "Memories",
        "heading": "h", "detail": "d", "body": { "piece": "text", "text": "none picked" },
    }));
    let overview = Overview {
        plugins: vec![Entry {
            name: "heiko-memory".into(),
            description: String::new(),
            version: String::new(),
            state: EntryState::Active {
                declaration: std::sync::Arc::new(Declaration {
                    nav: Some(crate::Nav {
                        label: "Your notes".into(),
                        icon: "memory".into(),
                        page: Some("notes".into()),
                    }),
                    pages: vec!["notes".into()],
                    ..Declaration::named("heiko-memory")
                }),
                app: Some(std::sync::Arc::new(app)),
                origin: PluginOrigin::BuiltIn {
                    setup,
                    overridden: false,
                },
            },
            tests: Vec::new(),
        }],
        ..Overview::default()
    };
    let nav: Vec<NavEntry> = nav_entries(&overview).collect();
    assert_eq!(nav[0].to, page_link("heiko-memory", "notes", Scope::App));

    let step = setup_step(&overview, 0).unwrap();
    assert_eq!(step.body, Node::text("none picked"));
    assert!(setup_step(&overview, 1).is_none());
    let graph = json!({ "piece": "graph", "height": 10.0, "edges": [], "nodes": [
        { "id": "a", "x": 0.5, "y": 0.5, "to": { "plugin": null, "page": "notes", "params": { "note": "b" } } },
    ] });
    let opens = |node: &Node| -> Vec<heiko_ui_plugin::Link> {
        node.plan_parts()
            .map(|(_, bindings)| {
                bindings
                    .values()
                    .filter_map(|act| match act {
                        heiko_ui_plugin::tree::Act::Navigate(to) => {
                            Some(to.clone())
                        }
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let embedded_graph = embed_page(&graph, "heiko-memory", Scope::App);
    assert_eq!(
        opens(&embedded_graph),
        [page_link("heiko-memory", "notes", Scope::App).param("note", "b")]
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

/// A Luau plugin's tree keeps its state under the plugin's name, and
/// its actions name the plugin, so the plugin's `on_action` knows
/// whose they are.
#[test]
fn an_embedded_tree_is_the_plugin_s() {
    let piece = json!({ "piece": "stack", "children": [
        { "piece": "button", "label": "Add", "action": "add" },
        { "piece": "input", "id": "more", "placeholder": "More" },
    ] });
    let embedded = embed(&piece, "p");
    let (root, bindings) = embedded.plan_parts().expect("plan");
    assert!(bindings.values().any(|act| matches!(
        act,
        heiko_ui_plugin::tree::Act::Plugin { action, .. }
            if action == "luau/p/add"
    )));
    use heiko_ui_client::plan::{Editor, Node as PlanNode};
    let PlanNode::Stack { children, .. } = root else {
        panic!("a stack")
    };
    assert!(
        matches!(&children[1],PlanNode::Input{field,editor:Editor::Line,..} if field=="p/more")
    );
}

/// What an action left folds into the run as its records do: the
/// state, the log, the error, and the view drawn from the state.
#[test]
fn what_an_action_left_folds_into_the_run() {
    use crate::ActionDone;
    let done = ActionDone {
        plugin: "p".into(),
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
        "heiko.send",
        &json!({ "text": "hi" }),
        None,
        (&bare, false),
        &handle
    ));
    assert!(kernel_action(
        "heiko.open_url",
        &json!({ "url": "https://evil.example/" }),
        None,
        (&bare, false),
        &handle
    ));
    assert!(kernel_action(
        "heiko.setup_done",
        &json!({}),
        None,
        (&bare, false),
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

    // `Uses::describe()` must disclose network, secrets, chats, store, files,
    // writes, transcript, archive, decide, infer, tools.
    let mut decl = Declaration {
        name: "p".into(),
        ..Declaration::default()
    };
    decl.uses.network = vec!["api.example.com".into()];
    decl.uses.secrets = vec!["token".parse().unwrap()];
    decl.uses.chats = true;
    decl.uses.store = true;
    decl.uses.files = vec!["workspace".into()];
    decl.uses.writes = vec!["workspace".into()];
    decl.uses.transcript = true;
    let listed = decl.uses.describe(&decl.name).join(" | ");
    for expected in [
        "api.example.com",
        "token",
        "steering conversations",
        "store",
        "workspace",
        "conversation",
    ] {
        assert!(
            listed.contains(expected),
            "describe() omitted `{expected}`: {listed}"
        );
    }
}

/// Project time labels, outstanding questions and session status.
#[test]
fn adr_0071_app_points_and_ago_node_project_cleanly() {
    let ago = embed(
        &json!({ "piece": "ago", "id": "last-a", "at": 123_000 }),
        "demo",
    );
    assert!(ago.plan_parts().is_some());

    let overview = Overview {
        plugins: vec![Entry {
            name: "demo-agents".into(),
            description: "Agents".into(),
            version: "0.1.0".into(),
            state: EntryState::Active {
                declaration: std::sync::Arc::new(Declaration::named(
                    "demo-agents",
                )),
                app: Some(std::sync::Arc::new(crate::AppView {
                    value: json!({
                        "waiting": {
                            "groups": [{
                                "to": { "page": "inbox", "params": { "agent": "one" } },
                                "items": [{ "id": "q1", "title": "triage", "body": "Ship?" }],
                                "away": null,
                            }]
                        },
                        "run_status": {
                            "personal": { "name": "agents", "state": "waiting", "tone": "good" }
                        }
                    }),
                    ..crate::AppView::default()
                })),
                origin: PluginOrigin::BuiltIn {
                    setup: None,
                    overridden: false,
                },
            },
            tests: Vec::new(),
        }],
        ..Overview::default()
    };

    let waiting = chrome::app_waiting(&overview).expect("waiting groups");
    assert_eq!(waiting.groups.len(), 1);
    assert_eq!(waiting.groups[0].items[0].id, "q1");
    assert_eq!(
        waiting.groups[0].to,
        heiko_ui_plugin::Link::to("demo-agents", "inbox").param("agent", "one")
    );

    // The repository's name is no key.
    assert_eq!(
        chrome::app_run_status(
            &overview,
            heiko_ui_plugin::agents::AgentId::allocate().scope()
        )
        .count(),
        0
    );
    let statuses: Vec<_> =
        chrome::app_run_status(&overview, OwnerId::Personal).collect();
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].name, "agents");
    assert_eq!(statuses[0].state, "waiting");
    assert_eq!(statuses[0].tone, heiko_ui_data::theme::Tone::Good);
}

#[test]
fn navigation_cannot_launch_a_chat_for_an_arbitrary_owner() {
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
    decl.name = "todo".to_owned();
    let caps = (&decl, false);
    assert!(kernel_action(
        "heiko.start",
        &json!({"owner":"someone-else", "repo":"private", "text":"write"}),
        None,
        caps,
        &handle,
    ));
    assert!(matches!(asked.borrow_mut().pop(), Some(Request::Note(_))));
    for invalid in [
        json!({"page":"board","owner":"ghost"}),
        json!({"page":"board","repo":"docbert"}),
        json!({"page":"board","owner":42}),
        json!({"page":"board","owner":""}),
        json!({"page":"  "}),
    ] {
        assert!(kernel_action("heiko.open", &invalid, None, caps, &handle));
        assert!(matches!(asked.borrow_mut().pop(), Some(Request::Note(_))));
    }
    assert!(kernel_action(
        "heiko.open",
        &json!({ "page": "board", "owner": "personal", "params": { "entry":"another", "page":"other", "scope":"personal", "owner":"personal", "id": 7 } }),
        None,
        caps,
        &handle
    ));
    // The old `repo` names no workspace: the page of the app.
    assert!(kernel_action(
        "heiko.open",
        &json!({ "page": "board" }),
        None,
        caps,
        &handle
    ));
    assert_eq!(
        asked.borrow().as_slice(),
        [
            Request::Navigate(
                page_link("todo", "board", OwnerId::Personal.into())
                    .param("id", "7")
                    .from(NAME)
            ),
            Request::Navigate(
                page_link("todo", "board", Scope::App).from(NAME)
            ),
        ]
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
    let line =
        |note: Value| super::run::note_line("heiko-goal", "g0", &note).unwrap();
    let check = line(json!({
        "text": "Not met yet at check 1",
        "receipt": "p 0.12",
        "icon": "goal",
    }));
    assert_eq!(check["piece"], "step");
    assert_eq!(check["tool"], "heiko-goal");
    assert_eq!(check["subject"], "Not met yet at check 1");
    assert_eq!(check["receipt"], "p 0.12");
    assert_eq!(check["state"], "done");
    assert_eq!(check["icon"], "goal");

    let stopped = line(json!({ "text": "Stopped", "state": "failed" }));
    assert_eq!(stopped["piece"], "step");
    assert_eq!(stopped["tool"], "heiko-goal");
    assert_eq!(stopped["subject"], "Stopped");
    assert_eq!(stopped["state"], "failed");

    let opens = line(json!({
        "text": "Kept",
        "icon": "goal",
        "body": { "piece": "text", "text": "why" },
    }));
    assert_ne!(opens["piece"], "step", "{opens}");
    let plain = line(json!({ "text": "Kept" }));
    assert_ne!(plain["piece"], "step", "{plain}");
}

#[test]
fn a_run_action_cannot_supply_a_session_identity_or_model() {
    let request = json!({"act":"action","plugin":"greet","run":"a","action":"add","args":{}});
    assert!(matches!(
        serde_json::from_value::<Act>(request.clone()),
        Ok(Act::Action { run: Some(_), .. })
    ));
    for (key, value) in [
        ("owner", json!("foreign")),
        ("repos", json!(["elsewhere"])),
        ("checkout", json!("elsewhere")),
        ("state", json!({"count": 999})),
        ("settings", json!({"force":true})),
        ("live", json!(true)),
        ("decide", json!(true)),
    ] {
        let mut forged = request.clone();
        forged[key] = value;
        assert!(serde_json::from_value::<Act>(forged).is_err(), "{key}");
    }
}

#[test]
fn approval_requires_a_complete_decision_before_contacting_the_host() {
    use std::{cell::RefCell, rc::Rc};

    use heiko_ui_plugin::Request;
    let sent = Rc::new(RefCell::new(Vec::new()));
    let sink = sent.clone();
    heiko_ui_plugin::testing::with_view(
        &LuauPluginsUi,
        Overview::default(),
        Handle::new(NAME, Rc::new(move |_, req| sink.borrow_mut().push(req))),
        |view| {
            for args in [
                json!({"run":"r","call":"c"}),
                json!({"run":"r","call":"c","allowed":"yes"}),
                json!({"run":"r","call":"c","allowed":true,"plugin":"other"}),
                json!({"run":"r","call":"c","allowed":false}),
            ] {
                LuauPluginsUi.on_action(ANSWER, &args, view);
            }
        },
    );
    assert_eq!(
        *sent.borrow(),
        [Request::Act(
            json!({"act":"answer","run":"r","call":"c","allowed":false})
        )]
    );
}

#[test]
fn only_the_active_package_can_dispatch_an_action_or_submit_a_form() {
    use std::{cell::RefCell, rc::Rc};

    use heiko_ui_plugin::Request;

    let entry = |name: &str, state| Entry {
        name: name.into(),
        version: String::new(),
        description: String::new(),
        state,
        tests: vec![],
    };
    let source = crate::PackageSource::User;
    let overview = Overview {
        plugins: vec![
            entry("off", EntryState::Disabled { source }),
            entry("bad", EntryState::Failing { source }),
            entry(
                "broken",
                EntryState::Broken {
                    source,
                    error: "syntax".into(),
                },
            ),
            entry(
                "live",
                EntryState::Active {
                    declaration: std::sync::Arc::new(Declaration::named(
                        "live",
                    )),
                    app: None,
                    origin: PluginOrigin::User {},
                },
            ),
        ],
        ..Overview::default()
    };
    let sent = Rc::new(RefCell::new(Vec::new()));
    let sink = sent.clone();
    heiko_ui_plugin::testing::with_view(
        &LuauPluginsUi,
        overview,
        Handle::new(NAME, Rc::new(move |_, req| sink.borrow_mut().push(req))),
        |view| {
            let send = |action: &str, view: &mut ViewCx<'_, LuauPluginsUi>| {
                LuauPluginsUi.on_action(action, &json!({"text":"x"}), view)
            };
            for name in ["off", "bad", "broken", "missing"] {
                send(&format!("luau-app/{name}/tick"), view);
                send(&format!("luau/{name}/heiko.submit/input"), view);
            }
            // This surface has neither a selected owner nor a run.
            send("luau-owner/live/heiko.submit/input", view);
            send("luau/live/tick", view);
            send("luau/live/heiko.submit/other/id", view);
            LuauPluginsUi.on_action(
                "luau/live/heiko.submit/live/id",
                &json!({}),
                view,
            );
            send("luau-app/live/", view);
            assert!(sent.borrow().is_empty());
            send("luau/live/heiko.submit/live/id", view);
            assert!(matches!(sent.borrow().last(), Some(Request::Submit)));
            sent.borrow_mut().clear();
            send("luau-app/live/tick", view);
        },
    );
    let sent = sent.borrow();
    assert!(
        matches!(sent.as_slice(),[Request::Act(value)] if value["plugin"]=="live" && value["action"]=="tick"),
        "{sent:?}"
    );
}

/// Each plugin's panel is a tab of its own in the run's inspector, called
/// as the plugin is in the sidebar, or by its package's name in words.
#[test]
fn a_plugins_panel_is_a_tab_with_the_plugins_name() {
    let entry = |name: &str, label: Option<&str>| Entry {
        name: name.into(),
        description: String::new(),
        version: String::new(),
        state: EntryState::Active {
            declaration: std::sync::Arc::new(Declaration {
                owner_nav: label.map(|label| crate::Nav {
                    label: label.into(),
                    icon: "file".into(),
                    page: "outputs".into(),
                }),
                ..Declaration::named(name)
            }),
            app: None,
            origin: PluginOrigin::User {},
        },
        tests: Vec::new(),
    };
    let overview = Overview {
        plugins: vec![
            entry("heiko-outputs", Some("Outputs")),
            entry("ship-gate", None),
        ],
        ..Overview::default()
    };
    let drew = |view: Value| PluginState {
        view,
        ..PluginState::default()
    };
    let panel = json!({"inspector": {"piece": "text", "text": "One"}});
    let mut state = State::default();
    state
        .plugins
        .insert("heiko-outputs".into(), drew(panel.clone()));
    state.plugins.insert("quiet".into(), drew(json!({})));
    state.plugins.insert("ship-gate".into(), drew(panel));
    let shown = |state: &State| -> Vec<(String, String)> {
        let tabs = panels(state, &overview).into_iter();
        tabs.map(|tab| (tab.by, tab.title)).collect()
    };
    let gate = ("ship-gate".to_owned(), "Ship gate".to_owned());
    assert_eq!(
        shown(&state),
        [("heiko-outputs".into(), "Outputs".into()), gate.clone()]
    );
    // The other's tab stays the same tab.
    state.plugins.remove("heiko-outputs");
    assert_eq!(shown(&state), [gate]);
}

/// However many plugins draw, every one that is on has one tab with a name,
/// and no other has any.
#[hegel::test]
fn every_plugin_that_draws_has_one_named_tab(tc: hegel::TestCase) {
    use hegel::generators as gs;
    let mut state = State::default();
    let mut expected = Vec::new();
    for name in ["heiko-a", "heiko-long-name", "b", "c-d"] {
        let (draws, on) = (tc.draw(gs::booleans()), tc.draw(gs::booleans()));
        let view = if draws {
            json!({"inspector": {"piece": "text", "text": "One"}})
        } else {
            json!({"inspector": null})
        };
        let off = (!on).then(|| "Stopped".to_owned());
        let plugin = PluginState {
            view,
            off,
            ..PluginState::default()
        };
        state.plugins.insert(name.into(), plugin);
        if draws && on {
            expected.push(name);
        }
    }
    expected.sort_unstable();
    let tabs = panels(&state, &Overview::default());
    let by: Vec<&str> = tabs.iter().map(|tab| tab.by.as_str()).collect();
    assert_eq!(by, expected);
    for tab in &tabs {
        assert!(tab.title.chars().next().is_some_and(char::is_uppercase));
        assert!(!tab.title.starts_with("Heiko"), "{}", tab.title);
    }
}

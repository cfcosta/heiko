//! The Servers page's tree, as the board `docs/design/0075/mcp.html`
//! has it, and the inbox item's detail, as `inbox-server.html` has it.

use heiko_mcp::{
    config::Off,
    ui::{
        Defined,
        PendingRow,
        ServerRow,
        Servers,
        ToolRow,
        inbox_item,
        page::{self, CHIPS, Held},
    },
};
use heiko_ui_plugin::tree::{ButtonSize, Kind, Node, Segment, State, Tone};
use serde_json::{Value, json};

fn tool(name: &str) -> ToolRow {
    ToolRow {
        name: Some(format!("mcp__s__{name}")),
        tool: name.into(),
        exposure: "direct".into(),
        ..ToolRow::default()
    }
}

/// The board's servers: one that asks to start, one connected from the
/// user's file, one of the settings that failed.
fn servers() -> Servers {
    Servers {
        started: true,
        servers: vec![
            ServerRow {
                name: "linear".into(),
                defined: Defined::User,
                transport: "https://mcp.linear.app/mcp".into(),
                exposure: "direct".into(),
                enabled: true,
                state: Some("connected".into()),
                tools: vec![tool("list_issues"), tool("create_issue")],
                ..ServerRow::default()
            },
            ServerRow {
                name: "browser".into(),
                defined: Defined::Settings,
                transport: "npx @playwright/mcp".into(),
                exposure: "codemode".into(),
                enabled: true,
                state: Some("failed".into()),
                error: Some("PLAYWRIGHT_BROWSERS is not set".into()),
                entry: Some(json!({ "command": "npx" })),
                ..ServerRow::default()
            },
        ],
        pending: vec![PendingRow {
            name: "db".into(),
            repo: "heiko-agent".into(),
            transport: "./scripts/db-mcp --readonly".into(),
            entry: json!({ "command": "./scripts/db-mcp" }),
            hash: "4f1c".into(),
            later: true,
        }],
        user_file: Some("~/.config/heiko/mcp.json".into()),
        repo_files: vec!["~/Code/heiko-agent/.heiko/mcp.json".into()],
        ..Servers::default()
    }
}

fn children(node: &Node) -> &[Node] {
    match node {
        Node::Stack { children }
        | Node::Row { children }
        | Node::Server { children, .. } => children,
        other => panic!("no children in {other:?}"),
    }
}

fn labels(actions: &[Node]) -> Vec<(&str, Kind, ButtonSize)> {
    actions
        .iter()
        .map(|action| match action {
            Node::Button {
                label, kind, size, ..
            } => (label.as_str(), *kind, *size),
            other => panic!("not a button: {other:?}"),
        })
        .collect()
}

fn switch(project: Option<&str>, name: &str, enabled: bool) -> Node {
    Node::Segments {
        choices: vec![
            Segment {
                label: "Off".into(),
                value: Value::Bool(false),
            },
            Segment {
                label: "On".into(),
                value: Value::Bool(true),
            },
        ],
        picked: Value::Bool(enabled),
        action: page::ENABLE.into(),
        args: json!({ "project": project, "name": name }),
    }
}

/// The page is the board's: the head for the bar, the files, then a
/// server's row each, the one that asks to start first.
#[test]
fn the_page_is_the_board() {
    let tree = page::tree(Some("p"), &servers(), &Held::default());
    let page = children(&tree);
    assert_eq!(page.len(), 5, "{page:?}");
    let Node::Header {
        title,
        meta,
        actions,
    } = &page[0]
    else {
        panic!("the head is first: {:?}", page[0]);
    };
    assert_eq!(title, "MCP servers");
    assert!(meta.is_empty(), "no counts of states: {meta:?}");
    assert_eq!(
        labels(actions),
        [("Add a server", Kind::Plain, ButtonSize::Medium)]
    );
    assert!(matches!(
        &actions[0],
        Node::Button { icon: Some(icon), .. } if icon == "plus"
    ));
    assert_eq!(
        page[1],
        Node::Num {
            text: "~/.config/heiko/mcp.json, \
                   ~/Code/heiko-agent/.heiko/mcp.json"
                .into(),
        }
    );

    // The server that asks to start: its entry, then the sentence and
    // Approve.
    let Node::Server {
        state,
        name,
        command,
        actions,
        children: asked,
    } = &page[2]
    else {
        panic!("a server's row: {:?}", page[2]);
    };
    assert_eq!(
        (*state, name.as_str(), command.as_str()),
        (State::Ask, "db", "./scripts/db-mcp --readonly")
    );
    assert!(actions.is_empty());
    assert!(matches!(
        &asked[0],
        Node::Code { lang: None, text, .. }
            if text == "{\n  \"command\": \"./scripts/db-mcp\"\n}"
    ));
    let answer = children(&asked[1]);
    assert_eq!(
        answer[0],
        Node::Toned {
            text: "The project's .heiko/mcp.json starts it. It asks again \
                   if the entry changes."
                .into(),
            tone: Tone::Neutral,
            mono: false,
        }
    );
    assert_eq!(answer[1], Node::Spacer);
    assert_eq!(
        labels(&answer[2..]),
        [("Approve", Kind::Primary, ButtonSize::Large)]
    );

    // A connected server: its tools as chips, where the switch
    // reaches, and the switch.
    let Node::Server {
        state,
        name,
        command,
        actions,
        children: connected,
    } = &page[3]
    else {
        panic!("a server's row: {:?}", page[3]);
    };
    assert_eq!(
        (*state, name.as_str(), command.as_str()),
        (State::Met, "linear", "https://mcp.linear.app/mcp")
    );
    assert_eq!(
        labels(actions),
        [
            ("Details", Kind::Ghost, ButtonSize::Small),
            ("Reconnect", Kind::Ghost, ButtonSize::Small),
        ]
    );
    assert_eq!(
        connected,
        &[Node::row([
            Node::Tool {
                name: "list_issues".into(),
            },
            Node::Tool {
                name: "create_issue".into(),
            },
            Node::Spacer,
            Node::Toned {
                text: "This project only".into(),
                tone: Tone::Neutral,
                mono: false,
            },
            switch(Some("p"), "linear", true),
        ])]
    );

    // One that failed: what went wrong as the tool wrote it, over the
    // switch.
    let Node::Server {
        state,
        actions,
        children: failed,
        ..
    } = &page[4]
    else {
        panic!("a server's row: {:?}", page[4]);
    };
    assert_eq!(*state, State::Stopped);
    assert_eq!(
        labels(actions),
        [
            ("Reconnect", Kind::Ghost, ButtonSize::Small),
            ("Edit", Kind::Ghost, ButtonSize::Small),
            ("Remove", Kind::Ghost, ButtonSize::Small),
        ]
    );
    // Its error shares the row with whether it is on, as the board's.
    assert_eq!(failed.len(), 1);
    assert_eq!(
        children(&failed[0]).first(),
        Some(&Node::Toned {
            text: "PLAYWRIGHT_BROWSERS is not set".into(),
            tone: Tone::Bad,
            mono: true,
        })
    );
    assert_eq!(
        children(&failed[0]).last(),
        Some(&switch(Some("p"), "browser", true))
    );

    // A state is an icon, never a word.
    let written = tree.value().to_string();
    for word in [
        "connected",
        "failed",
        "needs approval",
        "left for later",
        "needs sign-in",
    ] {
        assert!(!written.contains(word), "{word} in {written}");
    }
    assert_eq!(Node::read(&tree.value()), tree, "the tree reads back");
}

/// Servers not started yet can be connected from the head; outside a
/// project nothing approves a repository's server.
#[test]
fn the_head_connects_servers_not_started() {
    let mut servers = servers();
    servers.started = false;
    for server in &mut servers.servers {
        server.state = None;
    }
    let tree = page::tree(None, &servers, &Held::default());
    let page = children(&tree);
    let Node::Header { actions, .. } = &page[0] else {
        panic!("the head is first");
    };
    assert_eq!(
        labels(actions),
        [
            ("Add a server", Kind::Plain, ButtonSize::Medium),
            ("Connect now", Kind::Plain, ButtonSize::Medium),
        ]
    );
    let asked = children(&page[2]);
    assert_eq!(children(&asked[1]).len(), 2, "no Approve: {asked:?}");
    let Node::Server { state, .. } = &page[3] else {
        panic!("a server's row");
    };
    assert_eq!(*state, State::Idle);
    assert!(matches!(
        children(children(&page[3]).last().unwrap()),
        [.., Node::Toned { text, .. }, Node::Segments { .. }]
            if text == "Every project"
    ));
}

/// A server the page cannot turn on says why where its switch would
/// be; skipped entries are a cross and what was wrong; more tools than
/// fit are counted.
#[test]
fn locked_servers_errors_and_many_tools() {
    let mut servers = servers();
    servers.pending.clear();
    servers.errors = vec!["mcp.json: `x` has no command".into()];
    servers.servers[0].off = Some(Off::Entry);
    servers.servers[0].enabled = false;
    servers.servers[0].tools = (0..CHIPS + 3)
        .map(|at| tool(&format!("tool_{at}")))
        .collect();
    let tree = page::tree(Some("p"), &servers, &Held::default());
    let page = children(&tree);
    assert_eq!(
        page[2],
        Node::row([
            Node::Status {
                state: State::Stopped,
                count: None,
                label: Some("Failed".into()),
            },
            Node::text("mcp.json: `x` has no command"),
        ])
    );
    let row = children(children(&page[3]).last().unwrap());
    assert_eq!(row.len(), CHIPS + 3, "{row:?}");
    assert_eq!(row[CHIPS], Node::Num { text: "+3".into() });
    assert_eq!(row[CHIPS + 1], Node::Spacer);
    assert_eq!(
        row[CHIPS + 2],
        Node::Toned {
            text: "off in its entry".into(),
            tone: Tone::Neutral,
            mono: false,
        }
    );
}

/// A server's details open under its row: where it comes from and how
/// much it has as numbers, its tools as a table with pills.
#[test]
fn details_open_under_the_server() {
    let servers = servers();
    let held = Held {
        open: ["linear".to_owned()].into(),
        ..Held::default()
    };
    let tree = page::tree(Some("p"), &servers, &held);
    let Node::Server {
        actions, children, ..
    } = &children(&tree)[3]
    else {
        panic!("a server's row");
    };
    assert_eq!(labels(actions)[0].0, "Hide details");
    assert_eq!(
        children[1],
        Node::row([
            Node::Num {
                text: "user file · direct · per repository".into(),
            },
            Node::Num {
                text: "2 tools".into(),
            },
        ])
    );
    assert_eq!(
        children[2],
        Node::Heading {
            text: "Tools".into(),
        }
    );
    let Node::Table { rows, .. } = &children[3] else {
        panic!("the tools' table: {:?}", children[3]);
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0][1],
        Node::Pill {
            text: "direct".into(),
            mono: false,
        }
    );
}

/// The editor is a panel over the page, with what is wrong after a
/// cross, and Cancel beside Save.
#[test]
fn the_editor_is_a_modal() {
    let held = Held {
        editor: Some(page::Editor {
            editing: None,
            problem: Some("The entry is not JSON".into()),
        }),
        ..Held::default()
    };
    let tree = page::tree(None, &Servers::default(), &held);
    let Some(Node::Modal {
        title, children, ..
    }) = children(&tree).last()
    else {
        panic!("the editor is a modal: {tree:?}");
    };
    assert_eq!(title, "Add server");
    let [.., wrong, buttons] = children.as_slice() else {
        panic!("{children:?}");
    };
    assert!(matches!(
        self::children(wrong),
        [Node::Status { state: State::Stopped, .. }, Node::Text { text }]
            if text == "The entry is not JSON"
    ));
    assert_eq!(
        labels(self::children(buttons)),
        [
            ("Cancel", Kind::Ghost, ButtonSize::Medium),
            ("Save", Kind::Primary, ButtonSize::Medium),
        ]
    );
}

/// The inbox item's detail: the command as a list card's one row, then
/// the entry whole.
#[test]
fn the_inbox_detail_is_the_command_and_the_entry() {
    let servers = servers();
    let item = inbox_item("p", &servers.pending[0]);
    assert_eq!(
        item.detail,
        Node::stack([
            Node::Card {
                children: vec![Node::Change {
                    id: None,
                    title: "./scripts/db-mcp --readonly".into(),
                    mono: true,
                    named: false,
                    trailing: vec![],
                    to: None,
                    action: None,
                    args: Value::Null,
                }],
            },
            Node::Code {
                lang: None,
                text: "{\n  \"command\": \"./scripts/db-mcp\"\n}".into(),
                first_line: None,
            },
        ])
    );
}

/// An entry as the page shows it reads back as the entry, and a list of
/// plain values stays on its key's line, as the boards write `args`.
#[hegel::test(test_cases = 200)]
fn an_entry_reads_back_and_keeps_plain_lists_on_one_line(tc: hegel::TestCase) {
    use hegel::generators as gs;
    let args: Vec<String> =
        tc.draw(gs::vecs(gs::text().max_size(12)).max_size(4));
    let env: std::collections::BTreeMap<String, String> = tc.draw(
        gs::btree_maps(gs::text().max_size(8), gs::text().max_size(12))
            .max_size(3),
    );
    let nested = tc.draw(gs::booleans());
    let mut entry = json!({ "command": tc.draw(gs::text().max_size(16)) });
    entry["args"] = json!(args);
    if !env.is_empty() {
        entry["env"] = json!(env);
    }
    if nested {
        entry["list"] = json!([{ "a": 1 }, [2, 3]]);
    }
    let text = heiko_mcp::ui::entry_text(&entry);
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), entry);
    let listed: Vec<String> =
        args.iter().map(|arg| json!(arg).to_string()).collect();
    let args_line = format!("  \"args\": [{}]", listed.join(", "));
    assert!(
        text.lines()
            .any(|line| line.trim_end_matches(',') == args_line),
        "{text}"
    );
}

/// The board's entry for db, as the page and the inbox show it.
#[test]
fn the_db_entry_keeps_its_args_on_one_line() {
    let entry =
        json!({ "command": "./scripts/db-mcp", "args": ["--readonly"] });
    assert_eq!(
        heiko_mcp::ui::entry_text(&entry),
        "{\n  \"command\": \"./scripts/db-mcp\",\n  \"args\": \
         [\"--readonly\"]\n}"
    );
}

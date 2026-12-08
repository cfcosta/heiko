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
        | Node::Card { children }
        | Node::Section { children, .. }
        | Node::Server { children, .. } => children,
        other => panic!("no children in {other:?}"),
    }
}

fn buttons(nodes: &[Node]) -> Vec<(&str, Kind, ButtonSize)> {
    nodes
        .iter()
        .filter_map(|node| match node {
            Node::Button {
                label, kind, size, ..
            } => Some((label.as_str(), *kind, *size)),
            _ => None,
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

/// The page has no duplicate `"MCP servers"` heading; it renders a
/// summary/action bar, pending approval cards, structured server cards,
/// and a dedicated Config files section.
#[test]
fn the_page_renders_structured_cards_and_config_files() {
    let tree = page::tree(Some("p"), &servers(), &Held::default());
    let page = children(&tree);
    assert_eq!(page.len(), 7, "{page:?}");

    // No duplicate "MCP servers" header in the tree.
    assert!(
        !matches!(&page[0], Node::Header { title, .. } if title == "MCP servers"),
        "must not duplicate page shell title: {:?}",
        page[0]
    );

    // 0: Summary and action bar.
    let bar = children(&page[0]);
    assert!(bar.contains(&Node::Num {
        text: "1/2 connected".into(),
    }));
    assert!(bar.contains(&Node::Num {
        text: "2 tools".into(),
    }));
    assert!(bar.contains(&Node::Toned {
        text: "1 failed".into(),
        tone: Tone::Bad,
        mono: false,
    }));
    assert!(bar.contains(&Node::Toned {
        text: "1 pending approval".into(),
        tone: Tone::Warn,
        mono: false,
    }));
    assert_eq!(
        buttons(bar),
        [("Add a server", Kind::Plain, ButtonSize::Medium)]
    );

    // 1-2: Pending approval heading + card.
    assert_eq!(
        page[1],
        Node::Heading {
            text: "Pending approval".into(),
        }
    );
    let pending = children(&page[2]);
    let pending_head = children(&pending[0]);
    assert!(matches!(
        &pending_head[0],
        Node::Status {
            state: State::Ask,
            ..
        }
    ));
    assert_eq!(pending_head[1], Node::rich("**db**"));
    assert_eq!(pending_head[2], page::pill("heiko-agent"));
    assert_eq!(
        pending_head.last(),
        Some(&Node::Pill {
            text: "stdio".into(),
            mono: true,
        })
    );
    assert_eq!(pending[1], Node::mono("./scripts/db-mcp --readonly"));
    assert!(matches!(
        &pending[2],
        Node::Code { lang: None, text, .. }
            if text == "{\n  \"command\": \"./scripts/db-mcp\"\n}"
    ));
    let answer = children(&pending[3]);
    assert_eq!(
        buttons(answer),
        [("Approve", Kind::Primary, ButtonSize::Medium)]
    );

    // 3: Connected HTTP server card.
    let linear = children(&page[3]);
    let linear_head = children(&linear[0]);
    assert!(matches!(
        &linear_head[0],
        Node::Status {
            state: State::Met,
            ..
        }
    ));
    assert_eq!(linear_head[1], Node::rich("**linear**"));
    assert_eq!(
        linear_head[2],
        Node::Toned {
            text: "Connected".into(),
            tone: Tone::Good,
            mono: false,
        }
    );
    assert_eq!(linear_head[3], page::pill("global"));
    assert_eq!(linear_head[4], page::pill("direct"));
    assert_eq!(
        buttons(linear_head),
        [("Reconnect", Kind::Ghost, ButtonSize::Small)]
    );
    assert_eq!(
        linear[1],
        Node::row([
            Node::Pill {
                text: "http".into(),
                mono: true,
            },
            Node::mono("https://mcp.linear.app/mcp"),
        ])
    );
    let Node::Section {
        id,
        title,
        open,
        small,
        children: section_body,
        ..
    } = &linear[2]
    else {
        panic!("expected collapsible tools section: {:?}", linear[2]);
    };
    assert_eq!(id, "mcp-server-linear");
    assert_eq!(title, "2 tools");
    assert!(!open);
    assert!(*small);
    let Node::Table { rows, .. } = &section_body[0] else {
        panic!("expected tools table: {:?}", section_body[0]);
    };
    assert_eq!(rows.len(), 2);
    let linear_footer = children(&linear[3]);
    assert_eq!(
        linear_footer.last(),
        Some(&switch(Some("p"), "linear", true))
    );

    // 4: Failed stdio server card with error details and edit/remove actions.
    let browser = children(&page[4]);
    let browser_head = children(&browser[0]);
    assert!(matches!(
        &browser_head[0],
        Node::Status {
            state: State::Stopped,
            ..
        }
    ));
    assert_eq!(
        browser_head[2],
        Node::Toned {
            text: "Failed".into(),
            tone: Tone::Bad,
            mono: false,
        }
    );
    assert_eq!(
        buttons(browser_head),
        [
            ("Reconnect", Kind::Ghost, ButtonSize::Small),
            ("Edit", Kind::Ghost, ButtonSize::Small),
            ("Remove", Kind::Ghost, ButtonSize::Small),
        ]
    );
    assert_eq!(
        browser[1],
        Node::row([
            Node::Pill {
                text: "stdio".into(),
                mono: true,
            },
            Node::mono("npx @playwright/mcp"),
        ])
    );
    assert_eq!(
        browser[2],
        Node::Toned {
            text: "PLAYWRIGHT_BROWSERS is not set".into(),
            tone: Tone::Bad,
            mono: true,
        }
    );
    assert_eq!(
        children(&browser[3]).last(),
        Some(&switch(Some("p"), "browser", true))
    );

    // 5-6: Dedicated Config files section (one clean row per file).
    assert_eq!(
        page[5],
        Node::Heading {
            text: "Config files".into(),
        }
    );
    let config_rows = children(&page[6]);
    assert_eq!(config_rows.len(), 2);
    assert!(matches!(
        &config_rows[0],
        Node::Change {
            id: Some(id),
            title,
            mono: true,
            named: true,
            ..
        } if id == "global" && title == "~/.config/heiko/mcp.json"
    ));
    assert!(matches!(
        &config_rows[1],
        Node::Change {
            id: Some(id),
            title,
            mono: true,
            named: true,
            ..
        } if id == "heiko-agent" && title == "~/Code/heiko-agent/.heiko/mcp.json"
    ));

    assert_eq!(Node::read(&tree.value()), tree, "the tree reads back");
}

/// Empty state renders a clean card with a primary Add a server action
/// and shortened config file rows without raw `/home/...` walls.
#[test]
fn empty_state_and_shortened_config_paths() {
    let servers = Servers {
        user_file: Some("/home/cfcosta/.config/heiko/mcp.json".into()),
        repo_files: vec![
            "/home/cfcosta/Code/cfcosta/tau-agent/.heiko/mcp.json".into(),
        ],
        ..Servers::default()
    };
    let tree = page::tree(None, &servers, &Held::default());
    let page = children(&tree);
    assert_eq!(page.len(), 3, "{page:?}");

    // 0: Empty state card with primary Add a server button.
    let card = children(&page[0]);
    let actions = children(&card[2]);
    assert_eq!(
        buttons(actions),
        [("Add a server", Kind::Primary, ButtonSize::Medium)]
    );

    // 1-2: Config files section with shortened paths.
    assert_eq!(
        page[1],
        Node::Heading {
            text: "Config files".into(),
        }
    );
    let rows = children(&page[2]);
    assert_eq!(rows.len(), 2);
    assert!(matches!(
        &rows[0],
        Node::Change { id: Some(id), title, .. }
            if id == "global" && title == "~/.config/heiko/mcp.json"
    ));
    assert!(matches!(
        &rows[1],
        Node::Change { id: Some(id), title, .. }
            if id == "tau-agent" && title == "~/Code/cfcosta/tau-agent/.heiko/mcp.json"
    ));
    let written = tree.value().to_string();
    assert!(!written.contains("/home/cfcosta"), "{written}");
    assert_eq!(Node::read(&tree.value()), tree, "the tree reads back");
}

/// Servers not started yet can be connected from the top bar; outside a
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
    let bar = children(&page[0]);
    assert_eq!(
        buttons(bar),
        [
            ("Connect now", Kind::Plain, ButtonSize::Medium),
            ("Add a server", Kind::Plain, ButtonSize::Medium),
        ]
    );
    // Pending card outside a project has no Approve button.
    let pending = children(&page[2]);
    assert!(buttons(children(&pending[3])).is_empty());

    // Configured server shows Not started and "Every project".
    let linear = children(&page[3]);
    assert_eq!(
        children(&linear[0])[2],
        Node::Toned {
            text: "Not started".into(),
            tone: Tone::Neutral,
            mono: false,
        }
    );
    assert!(matches!(
        children(linear.last().unwrap()),
        [.., Node::Toned { text, .. }, Node::Segments { .. }]
            if text == "Every project"
    ));
}

/// A server the page cannot turn on says why where its switch would
/// be; skipped entries are grouped in a card; many tools stay inside
/// the collapsible section without overflowing the card.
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
    let error_card = children(&page[1]);
    assert_eq!(
        error_card[0],
        Node::row([
            Node::Status {
                state: State::Stopped,
                count: None,
                label: Some("Failed".into()),
            },
            Node::text("mcp.json: `x` has no command"),
        ])
    );
    let linear = children(&page[2]);
    let Node::Section {
        title,
        children: body,
        ..
    } = &linear[2]
    else {
        panic!("expected collapsible tools section: {:?}", linear[2]);
    };
    assert_eq!(title, &format!("{} tools", CHIPS + 3));
    let Node::Table { rows, .. } = &body[0] else {
        panic!("expected tools table");
    };
    assert_eq!(rows.len(), CHIPS + 3);
    let footer = children(linear.last().unwrap());
    assert_eq!(
        footer.last(),
        Some(&Node::Toned {
            text: "off in its entry".into(),
            tone: Tone::Neutral,
            mono: false,
        })
    );
}

/// A server's collapsible details section opens when marked open in UI
/// state, showing its tools table with pills.
#[test]
fn details_open_under_the_server() {
    let servers = servers();
    let held = Held {
        open: ["linear".to_owned()].into(),
        ..Held::default()
    };
    let tree = page::tree(Some("p"), &servers, &held);
    let linear = children(&children(&tree)[3]);
    let Node::Section {
        open,
        children: body,
        ..
    } = &linear[2]
    else {
        panic!("expected collapsible tools section");
    };
    assert!(*open);
    let Node::Table { rows, .. } = &body[0] else {
        panic!("the tools' table: {:?}", body[0]);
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
    let [.., wrong, footer_buttons] = children.as_slice() else {
        panic!("{children:?}");
    };
    assert!(matches!(
        self::children(wrong),
        [Node::Status { state: State::Stopped, .. }, Node::Text { text }]
            if text == "The entry is not JSON"
    ));
    assert_eq!(
        buttons(self::children(footer_buttons)),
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

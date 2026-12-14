//! The inbox item's detail, as `inbox-server.html` has it, and entry
//! formatting.

use heiko_mcp::ui::{PendingRow, inbox_item};
use heiko_ui_plugin::tree::Node;
use serde_json::{Value, json};

/// The inbox item's detail: the command as a list card's one row, then
/// the entry whole.
#[test]
fn the_inbox_detail_is_the_command_and_the_entry() {
    let pending = PendingRow {
        name: "db".into(),
        repo: "heiko-agent".into(),
        transport: "./scripts/db-mcp --readonly".into(),
        entry: json!({ "command": "./scripts/db-mcp" }),
        hash: "4f1c".into(),
        later: true,
    };
    let item = inbox_item("p", &pending);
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

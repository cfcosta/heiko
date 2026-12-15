//! Entry formatting for the MCP servers page.

use serde_json::{Value, json};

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

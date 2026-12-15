//! Servers' prompts as commands (`docs/reference/mcp.md`, "Prompts"). As
//! properties: `key=value` arguments, quoted or not, read back as they
//! were written; a prompt's arguments are accepted exactly when every
//! required one is given and none is unknown or given twice. Against the
//! in-process server: the commands of every page of prompts, getting one
//! with arguments, and the errors a person reads.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::collections::BTreeMap;

use common::State as Fixture;
use hegel::{TestCase, generators as gs};
use heiko_mcp::prompts::{format_arguments, parse_arguments, prompt_text};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::common;

fn key() -> impl hegel::generators::PrintableGenerator<String> {
    gs::from_regex("[A-Za-z_][A-Za-z0-9_.-]{0,8}")
}

/// Any arguments, with any values (spaces, quotes, `\`, empty, any
/// script), written by `format_arguments`, read back the same, in order.
#[hegel::test(test_cases = 300)]
fn arguments_round_trip(tc: TestCase) {
    let map: BTreeMap<String, String> =
        tc.draw(gs::btree_maps(key(), gs::text().max_size(16)).max_size(5));
    let pairs: Vec<(String, String)> = map.into_iter().collect();
    let written = format_arguments(&pairs);
    assert_eq!(parse_arguments(&written).unwrap(), pairs, "{written}");
    // Whitespace around and between them changes nothing.
    let spaced = format!(
        "  {}\t\n",
        pairs
            .iter()
            .map(|pair| format_arguments(std::slice::from_ref(pair)))
            .collect::<Vec<_>>()
            .join(" \t  ")
    );
    assert_eq!(parse_arguments(&spaced).unwrap(), pairs, "{spaced}");
}

/// Quotes may cover part of a value, and `'` keeps `\` as it is.
#[test]
fn quotes_in_part_of_a_value() {
    assert_eq!(
        parse_arguments(r#"a=x"y z"w b='c\d' c="say \"hi\"" d="#).unwrap(),
        [
            ("a".into(), "xy zw".into()),
            ("b".into(), r"c\d".into()),
            ("c".into(), r#"say "hi""#.into()),
            ("d".into(), String::new()),
        ]
    );
    assert_eq!(
        parse_arguments("name").unwrap_err(),
        "`name` is not an argument: write key=value, quoting values with spaces"
    );
    assert_eq!(
        parse_arguments("=x").unwrap_err(),
        "an argument has no name before its `=`"
    );
    assert_eq!(
        parse_arguments("a=\"open").unwrap_err(),
        "the quote in the value of `a` is not closed"
    );
}

/// A prompt's messages as the text a person sends.
#[test]
fn messages_as_text() {
    let result = json!({"messages": [
        {"role": "user", "content": {"type": "text", "text": "One."}},
        {"role": "assistant", "content": {"type": "text", "text": "Two."}},
        {"role": "user", "content": {"type": "image", "data": "aGk=", "mimeType": "image/png"}},
        {"role": "user", "content": {"type": "resource", "resource": {"uri": "file:///t", "text": "Embedded."}}},
        {"role": "user", "content": {"type": "resource", "resource": {"uri": "file:///b", "blob": "AA==", "mimeType": "application/zip"}}},
        {"role": "user", "content": {"type": "resource_link", "uri": "file:///l", "name": "l"}}
    ]});
    assert_eq!(
        prompt_text("srv", &result),
        "One.\n\nTwo.\n\n[Image (image/png)]\n\nEmbedded.\n\n[Resource file:///b (application/zip)]\n\n\
         [Resource file:///l \"l\". Read it with read_mcp_resource (server \"srv\")]"
    );
}

/// Every prompt of every page is a command; getting one checks its
/// arguments first and gives its messages as text.
#[tokio::test(flavor = "multi_thread")]
async fn prompts_are_commands() {
    let fixture = Fixture::with_features(false);
    let plugin = common::plugin(&fixture, |_| {});
    common::settle_all(plugin.connections()).await;
    let commands: Vec<String> =
        plugin.prompts().into_iter().map(|p| p.command).collect();
    assert_eq!(commands, ["mcp__srv__greet", "mcp__srv__summary"]);

    let cancel = CancellationToken::new();
    assert_eq!(
        plugin
            .get_prompt(
                "mcp__srv__greet",
                r#"name=Ada style="very warmly""#,
                &cancel
            )
            .await
            .unwrap(),
        "Say hello to Ada, very warmly."
    );
    let summary = plugin
        .get_prompt("mcp__srv__summary", "", &cancel)
        .await
        .unwrap();
    assert!(
        summary.starts_with("Summarize these.\n\nRemember the milk.\n\n[Resource file:///data.bin"),
        "{summary}"
    );
    assert!(summary.ends_with("[Image (image/png)]"), "{summary}");
    assert_eq!(
        plugin
            .get_prompt("mcp__srv__greet", "style=warmly", &cancel)
            .await
            .unwrap_err(),
        "/mcp__srv__greet needs the argument `name`. Usage: /mcp__srv__greet name=<name> \
         [style=<style>]"
    );
    assert_eq!(
        plugin
            .get_prompt("mcp__srv__nothing", "", &cancel)
            .await
            .unwrap_err(),
        "No MCP prompt /mcp__srv__nothing here."
    );
    plugin.shutdown().await;
}

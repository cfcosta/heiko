//! Rust-side roundtrip parity tests for the built-in `heiko-agents-policy`
//! plugin (ADR 0070): verifies that `format_batch` output parses back through
//! `heiko_agents::event::Message::parse` and matches `hops_of`.

use std::sync::OnceLock;

use hegel::{TestCase, generators as gs};
use heiko_agents::event::{Kind, Message};
use heiko_luau_plugins_host::slots::StaticAgentPolicy;
use heiko_ui_plugin::agent_policy::{AgentPolicy, BatchEvent, BatchInput};
use serde_json::json;

fn policy() -> &'static StaticAgentPolicy {
    static POLICY: OnceLock<StaticAgentPolicy> = OnceLock::new();
    POLICY.get_or_init(|| {
        block_on(StaticAgentPolicy::built_in())
            .expect("built-in heiko-agents-policy")
    })
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime")
        .block_on(future)
}

#[test]
fn built_in_format_batch_roundtrips_with_separator_edge_cases_and_truncation() {
    let huge = "é".repeat(5_000);
    let formatted = block_on(policy().format_batch(BatchInput {
        events: vec![
            BatchEvent {
                trigger: "a · b\nc".into(),
                kind: "message".into(),
                id: "·id·".into(),
                at: 1_700_000_000,
                data: json!({ "from": "digest", "hops": 3, "text": huge }),
            },
            BatchEvent {
                trigger: "inbox".into(),
                kind: "message".into(),
                id: "m2".into(),
                at: 1_700_000_045,
                data: json!({ "from": "triage", "hops": 5, "text": "ping" }),
            },
        ],
        utc_offset: -3 * 3600,
    }))
    .expect("format_batch succeeds");

    let parsed = Message::parse(&formatted.message)
        .expect("Message::parse reads Luau format_batch output");
    assert_eq!(parsed.events.len(), 2);
    assert_eq!(parsed.events[0].kind, Kind::Message);
    assert_eq!(parsed.events[1].kind, Kind::Message);
    assert!(
        parsed.events[0].data.contains("… (cut:"),
        "expected oversized payload truncation: {}",
        parsed.events[0].data
    );

    let hop_check = block_on(policy().hops_of(&formatted.message))
        .expect("hops_of succeeds");
    assert_eq!(hop_check.next_hops, 6);
    assert_eq!(hop_check.max_hops, 8);
}

#[hegel::test(test_cases = 60)]
fn format_batch_always_roundtrips_through_message_parse(tc: TestCase) {
    let kind_names = [
        ("schedule", Kind::Schedule),
        ("scheduled", Kind::Scheduled),
        ("poll", Kind::Poll),
        ("stream", Kind::Stream),
        ("mcp", Kind::Mcp),
        ("command", Kind::Command),
        ("version", Kind::Version),
        ("answer", Kind::Answer),
        ("message", Kind::Message),
    ];
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let utc_offset = tc.draw(gs::sampled_from(vec![
        -12 * 3600,
        -3 * 3600,
        0,
        5 * 3600 + 1800,
        14 * 3600,
    ]));

    let mut events = Vec::with_capacity(count);
    let mut expected_kinds = Vec::with_capacity(count);
    let mut all_messages = true;
    let mut max_hop: u64 = 0;

    for idx in 0..count {
        let kind_idx = tc.draw(
            gs::integers::<usize>().min_value(0).max_value(kind_names.len() - 1),
        );
        let (kind_str, kind_enum) = kind_names[kind_idx];
        let trigger = tc.draw(gs::sampled_from(vec![
            "inbox",
            "a · b",
            "·edge·",
            "line1\nline2",
            "café",
        ]));
        let id = tc.draw(gs::sampled_from(vec![
            "id-1",
            "a · · b",
            "·",
            "k\r\nv",
        ]));
        let at = tc.draw(
            gs::integers::<i64>()
                .min_value(1_700_000_000)
                .max_value(1_700_086_400),
        );
        let data = if kind_enum == Kind::Message {
            let hops = tc.draw(gs::integers::<u64>().min_value(0).max_value(7));
            max_hop = max_hop.max(hops);
            let big = tc.draw(gs::booleans());
            let text = if big {
                "é".repeat(4_500)
            } else {
                "hello".to_owned()
            };
            json!({ "from": "a", "hops": hops, "text": text })
        } else {
            all_messages = false;
            json!({ "idx": idx })
        };
        expected_kinds.push(kind_enum);
        events.push(BatchEvent {
            trigger: trigger.to_owned(),
            kind: kind_str.to_owned(),
            id: id.to_owned(),
            at,
            data,
        });
    }

    let formatted = block_on(policy().format_batch(BatchInput {
        events,
        utc_offset,
    }))
    .expect("format_batch succeeds");
    let parsed = Message::parse(&formatted.message).unwrap_or_else(|| {
        panic!("Message::parse failed on:\n{}", formatted.message)
    });
    assert_eq!(parsed.events.len(), count);
    for (shown, expected) in parsed.events.iter().zip(expected_kinds) {
        assert_eq!(shown.kind, expected);
    }

    let hop_check = block_on(policy().hops_of(&formatted.message))
        .expect("hops_of succeeds");
    let expected_hops = if all_messages { max_hop + 1 } else { 1 };
    assert_eq!(hop_check.next_hops, expected_hops);
}

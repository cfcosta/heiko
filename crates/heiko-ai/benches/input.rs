//! What building a request's input costs as one run's transcript grows.
//!
//! Each turn adds an assistant message (reasoning, then a tool call) and
//! its tool result of `PAYLOAD` bytes, then converts the whole transcript
//! with the session's `InputCache`, as every request does. Prints the
//! cost of the last turn and of all turns together: if a turn's cost
//! grows with the transcript, the total grows with its square.
//!
//! ```text
//! cargo bench -p heiko-ai --bench input
//! TURNS=800 PAYLOAD=16384 cargo bench -p heiko-ai --bench input
//! HISTORY=1 cargo bench -p heiko-ai --bench input
//! HISTORY=1 VERIFY=1 TURNS=60 cargo bench -p heiko-ai --bench input
//! ```

use std::{hint::black_box, time::Instant};

use heiko_ai::{
    history::Transcript,
    message::{
        AssistantBlock,
        AssistantMessage,
        InputBlock,
        Message,
        StopReason,
        TextContent,
        ThinkingContent,
        ToolCall,
        ToolResultMessage,
        Usage,
        UserContent,
        UserMessage,
    },
    responses::input::{InputCache, InputWork, to_input},
};
use serde_json::{Map, json};

fn env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn turn(n: usize, payload: usize) -> [Message; 2] {
    let id = format!("call_{n}|fc_{n}");
    let mut arguments = Map::new();
    arguments.insert("command".into(), json!(format!("cargo test {n}")));
    let reasoning = json!({
        "type": "reasoning",
        "id": format!("rs_{n}"),
        "summary": [],
        "encrypted_content": "e".repeat(2048),
    });
    let assistant = AssistantMessage {
        content: vec![
            AssistantBlock::Thinking(ThinkingContent {
                thinking: String::new(),
                thinking_signature: Some(reasoning.to_string()),
                redacted: None,
            }),
            AssistantBlock::ToolCall(ToolCall {
                id: id.clone(),
                name: "bash".into(),
                arguments,
                arguments_error: None,
            }),
        ],
        model: "gpt-6-sol".into(),
        response_id: Some(format!("resp_{n}")),
        usage: Usage::default(),
        stop_reason: StopReason::ToolUse,
        error_message: None,
        timestamp: 0,
    };
    let result = ToolResultMessage {
        tool_call_id: id,
        tool_name: "bash".into(),
        content: vec![InputBlock::Text(TextContent {
            text: "x".repeat(payload),
            text_signature: None,
        })],
        details: None,
        meter: None,
        is_error: false,
        timestamp: 0,
    };
    [Message::Assistant(assistant), Message::ToolResult(result)]
}

fn main() {
    let turns = env("TURNS", 400);
    let payload = env("PAYLOAD", 8192);
    let history = env("HISTORY", 0) == 1;
    let verify = env("VERIFY", 0) == 1;
    let mut last_snapshot = None;
    let mut work = InputWork::default();
    let mut transcript = Transcript::from(vec![Message::User(UserMessage {
        content: UserContent::Text("Fix the flaky test.".into()),
        timestamp: 0,
    })]);
    let mut cache = InputCache::new();
    let mut total = std::time::Duration::ZERO;
    let mut first = std::time::Duration::ZERO;
    let mut last = std::time::Duration::ZERO;
    for n in 0..turns {
        transcript.extend(turn(n, payload));
        let started = Instant::now();
        let spent = if history {
            // Keep the prior snapshot alive while extending, like a lane.
            last_snapshot =
                Some(black_box(cache.input_history(black_box(&transcript))));
            let elapsed = started.elapsed();
            let items = last_snapshot.as_ref().unwrap();
            assert_eq!(items.len(), 1 + 3 * (n + 1));
            if verify {
                assert!(
                    items
                        .iter()
                        .map(|v| v.as_ref())
                        .eq(to_input(&transcript).iter())
                );
            }
            elapsed
        } else {
            let items = black_box(cache.input(black_box(&transcript)));
            let elapsed = started.elapsed();
            assert_eq!(items.len(), 1 + 3 * (n + 1));
            if verify {
                assert!(
                    items
                        .iter()
                        .map(|v| v.as_ref())
                        .eq(to_input(&transcript).iter())
                );
            }
            drop(items);
            // Include releasing the vector, as the original control did.
            if verify { elapsed } else { started.elapsed() }
        };
        let current = cache.work();
        work.compared += current.compared;
        work.converted += current.converted;
        work.reselected += current.reselected;
        if n == 0 {
            first = spent;
        }
        last = spent;
        total += spent;
    }
    black_box(last_snapshot);
    if history {
        assert_eq!(work.compared, 0);
    }
    assert_eq!(work.converted, transcript.len());
    assert_eq!(work.reselected, transcript.len());
    println!("history={history} verify={verify} work={work:?}");
    println!(
        "turns={turns} payload={payload}B messages={}",
        transcript.len()
    );
    println!("first turn {first:?}  last turn {last:?}  all turns {total:?}");
}

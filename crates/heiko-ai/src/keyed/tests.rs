//! A drawn answer, written the way a provider streams it, must come back as
//! that answer. A drawn transcript, however damaged, must be one the
//! provider accepts.

use std::collections::HashSet;

use hegel::{TestCase, generators as gs};
use heiko_ai_types::providers::{Rates, WireFormat};
use serde_json::{Value, json};

use super::{
    Connection,
    SoldModel,
    chat::ChatParser,
    messages::MessagesParser,
};
use crate::{
    event::{Accumulator, AssistantEvent},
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
        UserContent,
        UserMessage,
    },
    responses::request::Settings,
    sse::SseParser,
};

#[derive(Debug, Clone)]
enum Drawn {
    Text(String),
    Thinking(String),
    Call { name: String, arguments: Value },
}

fn word(tc: &TestCase) -> String {
    tc.draw(gs::text().min_size(1).max_size(24))
}

fn pieces(tc: &TestCase, text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let size = tc.draw(gs::integers::<usize>().min_value(1).max_value(9));
    chars.chunks(size).map(|c| c.iter().collect()).collect()
}

/// Two blocks of one kind in a row would be one block on the wire.
fn answer(tc: &TestCase) -> Vec<Drawn> {
    let mut out: Vec<Drawn> = Vec::new();
    for _ in 0..tc.draw(gs::integers::<usize>().max_value(6)) {
        let next = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => Drawn::Text(word(tc)),
            1 => Drawn::Thinking(word(tc)),
            _ => Drawn::Call {
                name: format!("tool_{}", tc.draw(gs::integers::<u8>())),
                arguments: if tc.draw(gs::booleans()) {
                    json!({ "path": word(tc) })
                } else {
                    json!({})
                },
            },
        };
        match (out.last(), &next) {
            (Some(Drawn::Text(_)), Drawn::Text(_))
            | (Some(Drawn::Thinking(_)), Drawn::Thinking(_)) => {}
            _ => out.push(next),
        }
    }
    out
}

fn sse(frames: &[Value]) -> String {
    frames.iter().map(|f| format!("data: {f}\n\n")).collect()
}

fn chat_stream(tc: &TestCase, answer: &[Drawn]) -> String {
    let mut frames = Vec::new();
    let mut delta = |delta: Value| {
        frames.push(json!({
            "id": "r1",
            "choices": [{ "index": 0, "delta": delta, "finish_reason": null }],
        }));
    };
    let at_zero = tc.draw(gs::booleans());
    let repeats_id = tc.draw(gs::booleans());
    let field = tc.draw(gs::sampled_from(vec![
        "reasoning_content",
        "reasoning",
        "reasoning_text",
    ]));
    let mut calls = 0;
    for block in answer {
        match block {
            Drawn::Text(text) => {
                for piece in pieces(tc, text) {
                    delta(json!({ "content": piece }));
                }
            }
            Drawn::Thinking(text) => {
                for piece in pieces(tc, text) {
                    delta(json!({ field: piece, "content": "" }));
                }
            }
            Drawn::Call { name, arguments } => {
                let index = if at_zero { 0 } else { calls };
                let id = format!("c{calls}");
                calls += 1;
                delta(json!({ "tool_calls": [{
                    "index": index, "id": id, "type": "function",
                    "function": { "name": name, "arguments": "" },
                }] }));
                for piece in pieces(tc, &arguments.to_string()) {
                    let mut call = json!({
                        "index": index,
                        "function": { "arguments": piece },
                    });
                    if repeats_id {
                        call["id"] = json!(id);
                        call["function"]["name"] = json!(name);
                    }
                    delta(json!({ "tool_calls": [call] }));
                }
            }
        }
    }
    let reason = if calls > 0 { "tool_calls" } else { "stop" };
    frames.push(json!({
        "id": "r1",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": reason }],
    }));
    frames.push(json!({ "id": "r1", "choices": [], "usage": {
        "prompt_tokens": 100, "completion_tokens": 20, "total_tokens": 120,
        "prompt_tokens_details": { "cached_tokens": 60 },
    } }));
    let end = if tc.draw(gs::booleans()) {
        "data: [DONE]\n\n"
    } else {
        ""
    };
    sse(&frames) + end
}

fn messages_stream(tc: &TestCase, answer: &[Drawn]) -> String {
    let mut frames = vec![json!({ "type": "message_start", "message": {
        "id": "r1", "usage": {
            "input_tokens": 40, "cache_read_input_tokens": 60,
            "output_tokens": 1,
        },
    } })];
    let mut calls = 0;
    for (index, block) in answer.iter().enumerate() {
        let (start, deltas): (Value, Vec<Value>) = match block {
            Drawn::Text(text) => (
                json!({ "type": "text", "text": "" }),
                pieces(tc, text)
                    .iter()
                    .map(|p| json!({ "type": "text_delta", "text": p }))
                    .collect(),
            ),
            Drawn::Thinking(text) => (
                json!({ "type": "thinking", "thinking": "", "signature": "" }),
                pieces(tc, text)
                    .iter()
                    .map(|p| json!({ "type": "thinking_delta", "thinking": p }))
                    .chain([json!({
                        "type": "signature_delta", "signature": "sig",
                    })])
                    .collect(),
            ),
            Drawn::Call { name, arguments } => {
                calls += 1;
                (
                    json!({
                        "type": "tool_use", "id": format!("c{}", calls - 1),
                        "name": name, "input": {},
                    }),
                    pieces(tc, &arguments.to_string())
                        .iter()
                        .map(|p| {
                            json!({
                                "type": "input_json_delta", "partial_json": p,
                            })
                        })
                        .collect(),
                )
            }
        };
        frames.push(json!({
            "type": "content_block_start", "index": index,
            "content_block": start,
        }));
        frames.extend(deltas.into_iter().map(|delta| {
            json!({
                "type": "content_block_delta", "index": index, "delta": delta,
            })
        }));
        frames.push(json!({ "type": "content_block_stop", "index": index }));
    }
    let reason = if calls > 0 { "tool_use" } else { "end_turn" };
    frames.push(json!({
        "type": "message_delta", "delta": { "stop_reason": reason },
        "usage": { "output_tokens": 20 },
    }));
    frames.push(json!({ "type": "message_stop" }));
    sse(&frames)
}

fn read(
    tc: &TestCase,
    mut parser: impl SseParser,
    stream: &str,
) -> AssistantMessage {
    let size = tc.draw(gs::integers::<usize>().min_value(1).max_value(200));
    let mut events: Vec<_> = stream
        .as_bytes()
        .chunks(size)
        .flat_map(|chunk| parser.push(chunk))
        .collect();
    if !matches!(events.last(), Some(AssistantEvent::Done { .. })) {
        events.extend(parser.finish());
    }
    let mut message = Accumulator::new();
    for event in events {
        message.push(event).expect("the grammar holds");
    }
    message.into_partial().expect("an answer")
}

fn check(message: &AssistantMessage, answer: &[Drawn]) {
    assert_eq!(message.content.len(), answer.len(), "{message:?}");
    let mut ids = HashSet::new();
    for (got, drawn) in message.content.iter().zip(answer) {
        match (got, drawn) {
            (AssistantBlock::Text(got), Drawn::Text(text)) => {
                assert_eq!(&got.text, text)
            }
            (AssistantBlock::Thinking(got), Drawn::Thinking(text)) => {
                assert_eq!(&got.thinking, text)
            }
            (
                AssistantBlock::ToolCall(got),
                Drawn::Call { name, arguments },
            ) => {
                assert_eq!(&got.name, name);
                assert_eq!(&Value::Object(got.arguments.clone()), arguments);
                assert_eq!(got.arguments_error, None);
                assert!(ids.insert(got.id.clone()), "ids are unique");
            }
            other => panic!("{other:?}"),
        }
    }
    let calls = answer.iter().any(|b| matches!(b, Drawn::Call { .. }));
    let expected = if calls {
        StopReason::ToolUse
    } else {
        StopReason::Stop
    };
    assert_eq!(message.stop_reason, expected);
    let usage = &message.usage;
    assert_eq!(
        (
            usage.input,
            usage.cache_read,
            usage.output,
            usage.total_tokens
        ),
        (40, 60, 20, 120)
    );
    // 40 × $2 + 60 × $0.5 + 20 × $10, each per million.
    assert!((usage.cost.total - 310e-6).abs() < 1e-12, "{usage:?}");
}

const RATES: Rates = Rates(2.0, 10.0, 0.5, 0.0);

#[hegel::test(test_cases = 300)]
fn a_chat_stream_gives_back_the_answer_in_it(tc: TestCase) {
    let answer = answer(&tc);
    let stream = chat_stream(&tc, &answer);
    check(
        &read(&tc, ChatParser::new("groq:m", 1, RATES), &stream),
        &answer,
    );
}

#[hegel::test(test_cases = 300)]
fn a_messages_stream_gives_back_the_answer_in_it(tc: TestCase) {
    let answer = answer(&tc);
    let stream = messages_stream(&tc, &answer);
    let parser = MessagesParser::new("anthropic:m", 1, RATES);
    check(&read(&tc, parser, &stream), &answer);
}

/// A stream cut anywhere before its end is an error, and a call that was cut
/// is never ended: a tool must not run on half its arguments.
#[hegel::test(test_cases = 200)]
fn a_cut_stream_never_ends_well(tc: TestCase) {
    let answer = answer(&tc);
    let stream = messages_stream(&tc, &answer);
    let last = stream.rfind("data: ").expect("frames");
    let cut = tc.draw(gs::integers::<usize>().max_value(last));
    let mut parser = MessagesParser::new("anthropic:m", 1, RATES);
    let mut events = parser.push(&stream.as_bytes()[..cut]);
    events.extend(parser.finish());
    let mut message = Accumulator::new();
    for event in events {
        message.push(event).expect("the grammar holds");
    }
    let message = message.into_partial().expect("an answer");
    assert_eq!(message.stop_reason, StopReason::Error);
}

fn transcript(tc: &TestCase, model: &str) -> Vec<Message> {
    let id = |tc: &TestCase| {
        tc.draw(gs::sampled_from(vec![
            "a",
            "b",
            "functions.read:0",
            "call_0123456789012345678901234567890123456789|fc_1",
        ]))
        .to_owned()
    };
    let count = tc.draw(gs::integers::<usize>().max_value(10));
    (0..count)
        .map(|_| match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => Message::User(UserMessage::new(
                UserContent::Text(tc.draw(gs::text().max_size(8))),
                0,
            )),
            1 => Message::ToolResult(ToolResultMessage {
                tool_call_id: id(tc),
                tool_name: "read".into(),
                content: vec![InputBlock::text(
                    tc.draw(gs::text().max_size(8)),
                )],
                details: None,
                meter: None,
                is_error: tc.draw(gs::booleans()),
                timestamp: 0,
            }),
            _ => Message::Assistant(AssistantMessage {
                content: (0..tc.draw(gs::integers::<usize>().max_value(4)))
                    .map(|_| match tc.draw(gs::integers::<u8>().max_value(3)) {
                        0 => AssistantBlock::Text(TextContent {
                            text: tc.draw(gs::text().max_size(8)),
                            text_signature: None,
                        }),
                        1 => AssistantBlock::Thinking(ThinkingContent {
                            thinking: "hm".into(),
                            thinking_signature: Some("sig".into()),
                            redacted: None,
                        }),
                        _ => AssistantBlock::ToolCall(ToolCall {
                            id: id(tc),
                            name: "read".into(),
                            arguments: Default::default(),
                            arguments_error: None,
                        }),
                    })
                    .collect(),
                model: if tc.draw(gs::booleans()) {
                    model.to_owned()
                } else {
                    "gpt-6.2-sol".into()
                },
                response_id: None,
                usage: Default::default(),
                stop_reason: if tc.draw(gs::integers::<u8>().max_value(4)) == 0
                {
                    StopReason::Aborted
                } else {
                    StopReason::ToolUse
                },
                error_message: None,
                timestamp: 0,
            }),
        })
        .collect()
}

fn connection(provider: &str, wire: WireFormat) -> Connection {
    Connection {
        provider: provider.into(),
        name: provider.into(),
        wire,
        url: "https://api.example.com/v1".parse().unwrap(),
        key: Some("k".into()),
        models: vec![SoldModel {
            thinking_field: Some("reasoning_content".into()),
            ..SoldModel::unknown("m")
        }],
    }
}

fn settings(model: &str) -> Settings {
    Settings {
        model: model.into(),
        instructions: Some("Be brief.".into()),
        ..Settings::default()
    }
}

#[hegel::test(test_cases = 400)]
fn any_transcript_becomes_a_conversation_chat_accepts(tc: TestCase) {
    let provider = tc.draw(gs::sampled_from(vec!["groq", "mistral", "google"]));
    let model = format!("{provider}:m");
    let body = connection(provider, WireFormat::Chat)
        .body(&settings(&model), &transcript(&tc, &model));
    let rows = body["messages"].as_array().unwrap();
    assert_eq!(rows[0], json!({ "role": "system", "content": "Be brief." }));
    let mut i = 1;
    while i < rows.len() {
        let row = &rows[i];
        i += 1;
        assert_ne!(row["role"], "tool", "a result without its call");
        for call in row["tool_calls"].as_array().into_iter().flatten() {
            assert_eq!(rows[i]["role"], "tool");
            assert_eq!(rows[i]["tool_call_id"], call["id"]);
            i += 1;
            let id = call["id"].as_str().unwrap();
            if provider == "mistral" {
                assert_eq!(id.len(), 9);
                assert!(id.bytes().all(|b| b.is_ascii_alphanumeric()));
            }
            if provider == "google" {
                let signature =
                    &call["extra_content"]["google"]["thought_signature"];
                assert!(signature.is_string());
            }
        }
        if !row["tool_calls"].is_null() {
            assert!(row["reasoning_content"].is_string());
        }
    }
}

#[hegel::test(test_cases = 400)]
fn any_transcript_becomes_a_conversation_messages_accepts(tc: TestCase) {
    let model = "anthropic:m";
    let transcript = transcript(&tc, model);
    let body = connection("anthropic", WireFormat::Messages)
        .body(&settings(model), &transcript);
    let rows = body["messages"].as_array().unwrap();
    for pair in rows.windows(2) {
        assert_ne!(pair[0]["role"], pair[1]["role"], "roles alternate");
    }
    let none = Vec::new();
    let of = |row: Option<&Value>, kind: &str, field: &str| -> Vec<String> {
        row.and_then(|row| row["content"].as_array())
            .unwrap_or(&none)
            .iter()
            .filter(|block| block["type"] == kind)
            .map(|block| block[field].as_str().unwrap().to_owned())
            .collect()
    };
    for (i, row) in rows.iter().enumerate() {
        let content = row["content"].as_array().unwrap();
        assert!(!content.is_empty());
        for block in content {
            if block["type"] == "text" {
                assert!(!block["text"].as_str().unwrap().trim().is_empty());
            }
        }
        if row["role"] == "assistant" {
            assert_eq!(
                of(Some(row), "tool_use", "id"),
                of(rows.get(i + 1), "tool_result", "tool_use_id"),
            );
        } else {
            // Results come before anything the person said.
            let results =
                content.iter().take_while(|b| b["type"] == "tool_result");
            assert_eq!(
                results.count(),
                of(Some(row), "tool_result", "tool_use_id").len()
            );
        }
    }
}

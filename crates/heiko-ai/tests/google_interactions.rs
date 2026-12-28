//! Property tests (`hegel`) and local mock-server integration tests for
//! Google Interactions per-user-quota streaming (`heiko_ai::google::interactions`).

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests are synchronous entry points (ADR 0028)"
)]

use futures_util::StreamExt;
use hegel::{Generator, TestCase, generators as gs};
use heiko_ai::{
    event::Accumulator,
    google::{Google, InteractionsParser, build_request_body},
    llm::{Llm, ReasoningEffort, Settings},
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
    responses::request::ToolDefinition,
    retry::Recovery,
};
use serde_json::{Map, Value, json};

use crate::common::{
    PlainTcp,
    spawn_one_shot_server,
    sse_data_frame as sse_frame,
};

async fn signed_in_google(port: u16) -> (tempfile::TempDir, Google<PlainTcp>) {
    let dir = tempfile::tempdir().unwrap();
    let client = heiko_testing::inference::google(dir.path(), port).await;
    (dir, client)
}

// ---------------------------------------------------------------------------
// Property tests (hegel)
// ---------------------------------------------------------------------------

#[hegel::test(test_cases = 60)]
fn interactions_parser_always_produces_valid_grammar_under_arbitrary_chunking(
    tc: TestCase,
) {
    let thought_parts = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            "plan ".to_owned(),
            "step 1 ".to_owned(),
            "check".to_owned(),
        ]))
        .max_size(4),
    );
    let text_parts = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            "Hello ".to_owned(),
            "world!".to_owned(),
            " 🚀".to_owned(),
        ]))
        .min_size(1)
        .max_size(4),
    );
    let include_tool = tc.draw(gs::booleans());
    // An `incomplete` interaction was cut off by the output limit, here
    // in the middle of the tool call's arguments when there is one.
    let incomplete = tc.draw(gs::booleans());
    let chunk_size =
        tc.draw(gs::integers::<usize>().min_value(1).max_value(64));

    let mut raw = String::new();
    if !thought_parts.is_empty() {
        raw.push_str(&sse_frame(&json!({
            "event_type": "step.start",
            "step": { "type": "thought", "signature": "sig-abc" }
        })));
        for part in &thought_parts {
            raw.push_str(&sse_frame(&json!({
                "event_type": "step.delta",
                "delta": { "type": "thought_summary", "text": part }
            })));
        }
        raw.push_str(&sse_frame(&json!({ "event_type": "step.stop" })));
    }

    raw.push_str(&sse_frame(&json!({
        "event_type": "step.start",
        "step": { "type": "model_output", "content": [] }
    })));
    for part in &text_parts {
        raw.push_str(&sse_frame(&json!({
            "event_type": "step.delta",
            "delta": { "type": "text", "text": part }
        })));
    }
    raw.push_str(&sse_frame(&json!({ "event_type": "step.stop" })));

    if include_tool {
        raw.push_str(&sse_frame(&json!({
            "event_type": "step.start",
            "step": { "type": "function_call", "id": "call_1", "name": "read_file" }
        })));
        raw.push_str(&sse_frame(&json!({
            "event_type": "step.delta",
            "delta": { "type": "arguments_delta", "text": "{\"path\":" }
        })));
        if !incomplete {
            raw.push_str(&sse_frame(&json!({
                "event_type": "step.delta",
                "delta": { "type": "arguments_delta", "text": "\"README.md\"}" }
            })));
            raw.push_str(&sse_frame(&json!({ "event_type": "step.stop" })));
        }
    }

    raw.push_str(&sse_frame(&json!({
        "event_type": "interaction.completed",
        "interaction": {
            "id": "int_1",
            "status": if incomplete { "incomplete" } else { "completed" },
            "usage": {
                "total_input_tokens": 100,
                "total_cached_tokens": 40,
                "total_output_tokens": 25,
                "total_thought_tokens": 10,
                "total_tool_use_tokens": 0,
            }
        }
    })));

    let mut parser =
        InteractionsParser::new("gemini-4-hydrogen", 1_700_000_000);
    let mut acc = Accumulator::new();
    for chunk in raw.as_bytes().chunks(chunk_size) {
        for ev in parser.feed(chunk) {
            acc.push(ev).unwrap();
        }
    }
    for ev in parser.finish() {
        acc.push(ev).unwrap();
    }

    let msg = acc.finish().unwrap();
    let expected_text: String = text_parts.concat();
    assert_eq!(msg.text(), expected_text);
    assert_eq!(msg.usage.input, 60);
    assert_eq!(msg.usage.cache_read, 40);
    assert_eq!(msg.usage.output, 35);
    assert_eq!(msg.usage.reasoning, Some(10));
    assert_eq!(
        msg.stop_reason,
        if incomplete {
            StopReason::Length
        } else if include_tool {
            StopReason::ToolUse
        } else {
            StopReason::Stop
        }
    );
    if !thought_parts.is_empty() {
        let thinking = msg.content.iter().find_map(|b| match b {
            AssistantBlock::Thinking(t) => Some(t),
            _ => None,
        });
        let thinking = thinking.expect("thinking block preserved");
        assert_eq!(thinking.thinking, thought_parts.concat());
        assert_eq!(thinking.thinking_signature.as_deref(), Some("sig-abc"));
    }
}

#[hegel::test(test_cases = 40)]
fn request_body_preserves_messages_and_drops_error_turns(tc: TestCase) {
    let effort = tc.draw(gs::optional(
        gs::sampled_from(ReasoningEffort::ALL.to_vec()).print_as_debug(),
    ));
    let include_error_turn = tc.draw(gs::booleans());

    let settings = Settings {
        model: "gemini-4-neon".into(),
        instructions: Some("Be concise.".into()),
        reasoning: effort,
        tools: vec![ToolDefinition {
            name: "shell".into(),
            description: "Run a command".into(),
            parameters: json!({ "type": "object" }),
            strict: false,
        }],
        ..Settings::default()
    };

    let mut transcript = vec![Message::User(UserMessage {
        content: UserContent::Text("hi".into()),
        timestamp: 1,
    })];
    if include_error_turn {
        transcript.push(Message::Assistant(AssistantMessage {
            content: vec![AssistantBlock::Text(TextContent {
                text: "partial".into(),
                text_signature: None,
            })],
            model: "gemini-4-neon".into(),
            response_id: None,
            usage: Usage::default(),
            stop_reason: StopReason::Error,
            error_message: Some("boom".into()),
            timestamp: 2,
        }));
    }
    let mut args = Map::new();
    args.insert("cmd".into(), json!("ls"));
    transcript.push(Message::Assistant(AssistantMessage {
        content: vec![
            AssistantBlock::Thinking(ThinkingContent {
                thinking: "hmm".into(),
                thinking_signature: Some("sig-1".into()),
                redacted: None,
            }),
            AssistantBlock::ToolCall(ToolCall {
                id: "call_1".into(),
                name: "shell".into(),
                arguments: args,
                arguments_error: None,
            }),
        ],
        model: "gemini-4-neon".into(),
        response_id: None,
        usage: Usage::default(),
        stop_reason: StopReason::ToolUse,
        error_message: None,
        timestamp: 3,
    }));
    transcript.push(Message::ToolResult(ToolResultMessage {
        tool_call_id: "call_1".into(),
        tool_name: "shell".into(),
        content: vec![InputBlock::Text(TextContent {
            text: "Cargo.toml".into(),
            text_signature: None,
        })],
        is_error: false,
        details: None,
        meter: None,
        timestamp: 4,
    }));

    let body = build_request_body(&settings, &transcript);
    assert_eq!(body["model"], "gemini-4-neon");
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    assert_eq!(body["system_instruction"], "Be concise.");
    let steps = body["input"].as_array().unwrap();
    // Error assistant turn is always dropped: user + thought + function_call + function_result = 4.
    assert_eq!(steps.len(), 4);
    assert_eq!(steps[0]["type"], "user_input");
    assert_eq!(steps[1]["type"], "thought");
    assert_eq!(steps[1]["signature"], "sig-1");
    assert_eq!(steps[2]["type"], "function_call");
    assert_eq!(steps[3]["type"], "function_result");
}

#[test]
fn a_reply_cut_off_inside_a_tool_call_is_a_length_stop() {
    let raw = [
        sse_frame(&json!({
            "event_type": "step.start",
            "step": { "type": "function_call", "id": "call_1", "name": "bash" }
        })),
        sse_frame(&json!({
            "event_type": "step.delta",
            "delta": { "type": "arguments_delta", "text": "{\"command\":\"rm -rf bu" }
        })),
        sse_frame(&json!({
            "event_type": "interaction.completed",
            "interaction": { "id": "int_1", "status": "incomplete" }
        })),
    ]
    .concat();

    let mut parser =
        InteractionsParser::new("gemini-4-hydrogen", 1_700_000_000);
    let mut acc = Accumulator::new();
    for ev in parser.feed(raw.as_bytes()) {
        acc.push(ev).unwrap();
    }
    for ev in parser.finish() {
        acc.push(ev).unwrap();
    }

    let msg = acc.finish().unwrap();
    assert_eq!(msg.stop_reason, StopReason::Length);
}

// ---------------------------------------------------------------------------
// Deterministic mock-server tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn streaming_interactions_emits_thinking_text_tool_call_and_usage() {
    let sse = [
        sse_frame(&json!({
            "event_type": "step.start",
            "step": { "type": "thought", "signature": "sig-99" }
        })),
        sse_frame(&json!({
            "event_type": "step.delta",
            "delta": { "type": "thought_summary", "text": "Analyzing..." }
        })),
        sse_frame(&json!({ "event_type": "step.stop" })),
        sse_frame(&json!({
            "event_type": "step.start",
            "step": { "type": "model_output", "content": [] }
        })),
        sse_frame(&json!({
            "event_type": "step.delta",
            "delta": { "type": "text", "text": "Done." }
        })),
        sse_frame(&json!({ "event_type": "step.stop" })),
        sse_frame(&json!({
            "event_type": "interaction.completed",
            "interaction": {
                "id": "int_42",
                "status": "completed",
                "usage": {
                    "total_input_tokens": 50,
                    "total_cached_tokens": 10,
                    "total_output_tokens": 12,
                    "total_thought_tokens": 8,
                    "total_tool_use_tokens": 0,
                }
            }
        })),
    ]
    .concat();

    let (port, recorded) =
        spawn_one_shot_server(200, "text/event-stream", sse).await;
    let (_dir, google) = signed_in_google(port).await;

    let mut session = google
        .open(Settings {
            model: "gemini-4-hydrogen".into(),
            ..Settings::default()
        })
        .await
        .unwrap();
    let transcript = vec![Message::User(UserMessage {
        content: UserContent::Text("hello".into()),
        timestamp: 100,
    })];
    let mut stream = session.respond(&transcript, 200);
    let mut acc = Accumulator::new();
    while let Some(ev) = stream.next().await {
        acc.push(ev).unwrap();
    }
    let msg = acc.finish().unwrap();
    assert_eq!(msg.text(), "Done.");
    assert_eq!(msg.usage.input, 40);
    assert_eq!(msg.usage.cache_read, 10);
    assert_eq!(msg.usage.output, 20);
    assert_eq!(google.last_refusal(), None);

    let req = recorded.lock().unwrap().clone().unwrap();
    assert_eq!(req.path, "/v1beta/interactions:createPerUserQuota");
    assert_eq!(
        req.headers.get("authorization").map(String::as_str),
        Some("Bearer ya29.valid-token")
    );
    assert_eq!(
        req.headers.get("api-revision").map(String::as_str),
        Some("2026-05-20")
    );
    assert!(!req.headers.contains_key("dpop"));
    assert!(!req.headers.contains_key("x-goog-api-key"));
    let sent: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(sent["model"], "gemini-4-hydrogen");
    assert_eq!(sent["stream"], true);
    assert_eq!(sent["store"], false);
}

#[tokio::test]
async fn plan_429_daily_limit_sets_usage_limit_refusal_and_maps_flash_lite_pool()
 {
    let body = json!({
        "error": {
            "code": 429,
            "message": "You have reached today's AI Ultra limit for gemini-flash-lite-latest. It refreshes in 3 hours and 12 minutes."
        }
    })
    .to_string();
    let (port, _recorded) =
        spawn_one_shot_server(429, "application/json", body).await;
    let (_dir, google) = signed_in_google(port).await;

    let mut session = google
        .open(Settings {
            model: "gemini-flash-lite-latest".into(),
            ..Settings::default()
        })
        .await
        .unwrap();
    let mut stream = session.respond(&[], 200);
    let mut acc = Accumulator::new();
    while let Some(ev) = stream.next().await {
        acc.push(ev).unwrap();
    }
    let msg = acc.finish().unwrap();
    assert_eq!(msg.stop_reason, StopReason::Error);

    let refusal = google.last_refusal().expect("usage limit refusal recorded");
    assert_eq!(refusal.recovery, Recovery::UsageLimit);
    assert!(
        refusal.message.contains("gemini-3.5-flash-lite"),
        "expected flash-lite pool mapping, got: {}",
        refusal.message
    );
    assert!(refusal.message.contains("3 hours and 12 minutes"));
}

#[tokio::test]
async fn plan_403_not_entitled_sets_restricted_refusal() {
    let body = json!({
        "error": {
            "code": 403,
            "message": "An eligible Google AI Ultra plan is required. Visit one.google.com to upgrade."
        }
    })
    .to_string();
    let (port, _recorded) =
        spawn_one_shot_server(403, "application/json", body).await;
    let (_dir, google) = signed_in_google(port).await;

    let mut session = google
        .open(Settings {
            model: "gemini-4-hydrogen".into(),
            ..Settings::default()
        })
        .await
        .unwrap();
    let mut stream = session.respond(&[], 200);
    while stream.next().await.is_some() {}

    let refusal = google.last_refusal().expect("entitlement refusal recorded");
    assert_eq!(refusal.recovery, Recovery::Restricted);
}

#[test]
fn google_classify_http_error_recognizes_shared_context_overflow_patterns() {
    use heiko_ai::{google::classify_http_error, retry::Class};

    for body in [
        r#"{"error":{"message":"The input token count exceeds the maximum number of tokens allowed"}}"#,
        r#"{"error":{"message":"prompt is too long: 1100000 tokens > 1048576 maximum"}}"#,
        r#"{"error":{"code":"context_length_exceeded"}}"#,
    ] {
        let (class, refusal) =
            classify_http_error(400, body, "gemini-4-hydrogen");
        assert_eq!(class, Class::ContextOverflow, "{body}");
        assert!(refusal.is_none());
    }

    let (class, _) = classify_http_error(
        400,
        r#"{"error":{"message":"Invalid tool parameter schema"}}"#,
        "gemini-4-hydrogen",
    );
    assert_eq!(class, Class::Fatal);
}

/// An optional-argument tool would accept an empty object. No corrupt field,
/// unclosed call or unknown terminal may authorize that call.
#[hegel::test(test_cases = 120)]
fn google_only_authorizes_complete_well_typed_calls(tc: TestCase) {
    let (initial, valid_initial) = tc.draw(gs::sampled_from(vec![
        (Some(json!([])), false),
        (Some(json!("{}")), false),
        (Some(Value::Null), false),
        (Some(json!({})), true),
        (None, true),
    ]));
    let (fragment, valid_fragment) = tc.draw(gs::sampled_from(vec![
        (Some(json!({})), false),
        (Some(Value::Null), false),
        (Some(json!("  ")), false),
        (Some(json!("")), false),
        (Some(json!("{}")), true),
        (None, true),
    ]));
    let closed = tc.draw(gs::booleans());
    let (status, valid_status) = tc.draw(gs::sampled_from(vec![
        ("completed", true),
        ("requires_action", true),
        ("cancelled", false),
        ("unknown", false),
    ]));
    let mut step =
        json!({"type":"function_call","name":"optional","id":"call"});
    let supplied = initial.is_some() || fragment.is_some();
    if let Some(args) = initial {
        step["arguments"] = args;
    }
    let mut raw = sse_frame(&json!({"event_type":"step.start","step":step}));
    if let Some(fragment) = fragment {
        raw += &sse_frame(
            &json!({"event_type":"step.delta","delta":{"type":"arguments","arguments":fragment}}),
        );
    }
    if closed {
        raw += &sse_frame(&json!({"event_type":"step.stop"}));
    }
    raw += &sse_frame(
        &json!({"event_type":"interaction.completed","interaction":{"status":status}}),
    );
    let mut parser = InteractionsParser::new("m", 0);
    let mut acc = Accumulator::new();
    for ev in parser
        .feed(raw.as_bytes())
        .into_iter()
        .chain(parser.finish())
    {
        acc.push(ev).unwrap();
    }
    let msg = acc.finish().unwrap();
    let can_run = msg.stop_reason == StopReason::ToolUse
        && msg.tool_calls().any(|c| c.arguments_error.is_none());
    assert_eq!(
        can_run,
        closed && valid_status && valid_initial && valid_fragment && supplied,
        "{raw}"
    );
}

#[tokio::test]
async fn google_posts_the_complete_current_history_after_rewrites() {
    let payload = sse_frame(&json!({
        "event_type": "interaction.completed",
        "interaction": {"id":"id","status":"completed"}
    }));
    let replies = (0..6)
        .map(|_| crate::common::MockReply::sse(&payload))
        .collect();
    let (port, recorded) = crate::common::spawn_mock_server(replies).await;
    let (_dir, client) = signed_in_google(port).await;
    crate::common::check_http_history(
        &client,
        crate::common::model_settings("gemini-4-hydrogen"),
        recorded,
        build_request_body,
    )
    .await;
}

#[test]
fn indexed_arguments_cannot_move_to_another_google_step() {
    let start = json!({"event_type":"step.start","index":3,"step":{
        "type":"function_call","id":"unique","name":"inspect","arguments":{}
    }});
    let fragment = json!({"event_type":"step.delta","index":3,"delta":{
        "type":"arguments_delta","arguments":"{\"scope\":\"café\"}"
    }});
    let end = json!({"event_type":"step.stop","index":3});
    let parse = |frames: Vec<Value>| {
        let mut bytes: String = frames.iter().map(sse_frame).collect();
        bytes += &sse_frame(
            &json!({"event_type":"interaction.completed","interaction":{
                "id":"done","status":"requires_action",
                "usage":{"total_input_tokens":21,"total_cached_tokens":5,"total_thought_tokens":11,
                    "total_output_tokens":4,"total_tokens":36}
            }}),
        );
        let mut parser = InteractionsParser::new("m", 1);
        let mut acc = Accumulator::new();
        for byte in bytes.as_bytes().chunks(1) {
            for event in parser.feed(byte) {
                acc.push(event).unwrap();
            }
        }
        for event in parser.finish() {
            acc.push(event).unwrap();
        }
        acc.finish().unwrap()
    };
    let valid = vec![start.clone(), fragment.clone(), end.clone()];
    for (position, bad) in [
        (1, json!(2)),
        (2, json!(4)),
        (0, Value::Null),
        (1, json!("3")),
    ] {
        let mut corrupt = valid.clone();
        corrupt[position]["index"] = bad;
        assert_eq!(
            parse(corrupt).stop_reason,
            StopReason::Error,
            "step {position}"
        );
    }
    for field in ["id", "name"] {
        let mut corrupt = valid.clone();
        corrupt[0]["step"].as_object_mut().unwrap().remove(field);
        assert_eq!(parse(corrupt).stop_reason, StopReason::Error, "{field}");
    }
    for position in 0..3 {
        let mut missing = valid.clone();
        missing[position].as_object_mut().unwrap().remove("index");
        assert_eq!(
            parse(missing).stop_reason,
            StopReason::Error,
            "missing index on {position}"
        );
    }
    let mut repeated = valid.clone();
    let mut next = valid.clone();
    next[0]["step"]["id"] = json!("another");
    repeated.extend(next);
    assert_eq!(parse(repeated).stop_reason, StopReason::Error);
    let mut wrong = valid.clone();
    wrong[1]["delta"]["type"] = json!("typo");
    assert_eq!(parse(wrong).stop_reason, StopReason::Error);
    let mut duplicate = valid.clone();
    for mut event in valid.clone() {
        event["index"] = json!(4);
        duplicate.push(event);
    }
    assert_eq!(parse(duplicate).stop_reason, StopReason::Error);
    let mut no_args = start.clone();
    no_args["step"].as_object_mut().unwrap().remove("arguments");
    let mut empty = fragment.clone();
    empty["delta"]["arguments"] = json!("");
    // Missing arguments and a malformed stream must stay distinguishable
    // from an explicit empty object. The latter alone authorizes a call.
    for (frames, diagnostic) in [
        (
            vec![no_args, end.clone()],
            Some("Missing tool call arguments"),
        ),
        (
            vec![start.clone(), empty, end.clone()],
            Some("Invalid tool call arguments JSON"),
        ),
        (vec![start, end], None),
    ] {
        let message = parse(frames);
        assert_eq!(message.stop_reason, StopReason::ToolUse);
        let mut calls = message.tool_calls();
        let call = calls
            .next()
            .expect("one call even when arguments are invalid");
        assert_eq!(call.id, "unique");
        assert!(call.arguments.is_empty());
        match diagnostic {
            Some(prefix) => assert!(
                call.arguments_error
                    .as_deref()
                    .is_some_and(|s| s.starts_with(prefix))
            ),
            None => assert_eq!(call.arguments_error, None),
        }
        assert!(calls.next().is_none());
    }
    let msg = parse(valid);
    assert_eq!(msg.stop_reason, StopReason::ToolUse);
    let calls: Vec<_> = msg.tool_calls().collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].arguments["scope"], "café");
    assert_eq!(calls[0].id, "unique");
    assert_eq!(msg.usage.output, 15);
    assert_eq!(msg.usage.reasoning, Some(11));
    assert_eq!(msg.usage.total_tokens, 36);
}

#[test]
fn a_cut_after_an_invalid_step_cannot_keep_a_synthetic_tool_end() {
    let mut parser = InteractionsParser::new("m", 0);
    let mut acc = Accumulator::new();
    for frame in [
        json!({"event_type":"step.start", "index":1, "step":{
            "type":"function_call","id":"id","name":"optional","arguments":{}
        }}),
        json!({"event_type":"step.stop", "index":2}),
    ] {
        for event in parser.feed(sse_frame(&frame).as_bytes()) {
            acc.push(event).unwrap();
        }
    }
    assert!(acc.is_finished());
    assert_eq!(acc.cut(), None);
}

#[test]
fn duplicate_fields_cannot_pick_which_google_arguments_are_used() {
    for start in [
        r#"{"event_type":"step.start","step":{"type":"function_call","name":"a","name":"b","id":"id","arguments":{}}}"#,
        r#"{"event_type":"step.start","step":{"type":"function_call","name":"a","id":"id","arguments":{"a":[{"k":1,"\u006b":2}]}}}"#,
    ] {
        let raw = format!("data: {start}\n\n")
            + &sse_frame(&json!({"event_type":"step.stop"}))
            + &sse_frame(
                &json!({"event_type":"interaction.completed","interaction":{"status":"requires_action"}}),
            );
        let mut parser = InteractionsParser::new("m", 0);
        let mut acc = Accumulator::new();
        for event in parser.feed(raw.as_bytes()) {
            acc.push(event).unwrap();
        }
        let msg = acc.finish().unwrap();
        assert_eq!(msg.stop_reason, StopReason::Error);
        assert!(msg.tool_calls().next().is_none());
    }
}

#[tokio::test]
async fn interaction_start_without_an_id_still_acknowledges_a_generation() {
    use heiko_ai::retry::{AttemptBudget, Class, Delivery};
    let mut sse =
        sse_frame(&json!({"event_type":"interaction.start","interaction":{}}));
    sse.push_str(&sse_frame(&json!({"event_type":"error","error":{"status":"UNAVAILABLE","message":"busy"}})));
    let (port, _) = spawn_one_shot_server(200, "text/event-stream", sse).await;
    let (_dir, google) = signed_in_google(port).await;
    let mut session = google
        .open(Settings {
            model: "gemini-4-hydrogen".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let budget = AttemptBudget::default();
    let mut acc = Accumulator::new();
    let mut stream = session.respond_with(&[], 200, &budget);
    while let Some(event) = stream.next().await {
        acc.push(event).unwrap();
    }
    assert_eq!(acc.finish().unwrap().stop_reason, StopReason::Error);
    let record = &budget.history()[0];
    assert_eq!(record.delivery, Delivery::Accepted);
    assert_eq!(record.code.as_deref(), Some("UNAVAILABLE"));
    assert!(
        record.accepted_after.is_some() && record.first_output_after.is_none()
    );
    assert_eq!(budget.retry(Class::Retryable, 0.), None);
}

/// Bind the interaction id across status messages. An individual event
/// or step may use an unrelated id, even before the first interaction id.
#[test]
fn status_updates_and_completions_agree_on_one_google_interaction() {
    let created = json!({"event_type":"interaction.created","interaction":{}});
    let status = json!({"event_type":"interaction.status_update","id":"event","interaction_id":"first"});
    let done = json!({"event_type":"interaction.completed","interaction":{"status":"completed"}});
    let read = |frames: Vec<Value>| {
        let mut acc = Accumulator::new();
        let mut parser = InteractionsParser::new("m", 1);
        for frame in frames {
            for event in parser.feed(sse_frame(&frame).as_bytes()) {
                acc.push(event).unwrap();
            }
        }
        acc.finish().unwrap()
    };
    for frames in [
        vec![created.clone(), status.clone(), done.clone()],
        vec![status.clone(), created.clone(), done.clone()],
        vec![
            created.clone(),
            json!({"event_type":"interaction.complete","id":"first","status":"completed"}),
        ],
        vec![
            json!({"event_type":"step.start","id":"step","step":{"type":"text","text":"ok"}}),
            json!({"event_type":"step.stop"}),
            status.clone(),
            done.clone(),
        ],
    ] {
        let message = read(frames);
        assert_eq!(message.stop_reason, StopReason::Stop);
        assert_eq!(message.response_id.as_deref(), Some("first"));
    }
    for conflict in [
        json!({"event_type":"interaction.status_update","interaction_id":"second"}),
        json!({"event_type":"interaction.completed","interaction_id":"second","interaction":{"id":"first","status":"completed"}}),
        json!({"event_type":"interaction.start","interaction":{"id":false}}),
        json!({"event_type":"interaction.complete","id":" ","status":"completed"}),
    ] {
        let message = read(vec![status.clone(), conflict, done.clone()]);
        assert_eq!(message.stop_reason, StopReason::Error);
        assert_eq!(message.response_id.as_deref(), Some("first"));
    }
}

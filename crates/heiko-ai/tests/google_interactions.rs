//! Property tests (`hegel`) and local mock-server integration tests for
//! Google Interactions per-user-quota streaming (`heiko_ai::google::interactions`).

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests are synchronous entry points (ADR 0028)"
)]

use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex},
};

use futures_util::StreamExt;
use hegel::{Generator, TestCase, generators as gs};
use heiko_ai::{
    event::Accumulator,
    google::{
        AccountRecord,
        DpopBinding,
        DpopKey,
        Endpoints,
        Google,
        GoogleAuth,
        InteractionsParser,
        OAuthClientConfig,
        SCOPES,
        Store,
        Tokens,
        build_request_body,
    },
    http::Dialer,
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
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use url::Url;

#[derive(Clone, Copy)]
struct PlainTcp;

impl Dialer for PlainTcp {
    type Stream = TcpStream;

    async fn dial(&self, url: &Url) -> io::Result<Self::Stream> {
        let host = url.host_str().unwrap_or("127.0.0.1");
        let port = url.port_or_known_default().unwrap_or(80);
        TcpStream::connect((host, port)).await
    }
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

async fn spawn_one_shot_server(
    status: u16,
    content_type: &'static str,
    response_body: String,
) -> (u16, Arc<Mutex<Option<RecordedRequest>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(None));
    let recorded_out = recorded.clone();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let req = read_http_request(&mut socket).await;
        *recorded.lock().unwrap() = Some(req);
        let reason = match status {
            200 => "OK",
            403 => "Forbidden",
            429 => "Too Many Requests",
            _ => "Error",
        };
        let head = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            response_body.len()
        );
        socket.write_all(head.as_bytes()).await.unwrap();
        socket.write_all(response_body.as_bytes()).await.unwrap();
        let _ = socket.shutdown().await;
    });
    (port, recorded_out)
}

async fn read_http_request(socket: &mut TcpStream) -> RecordedRequest {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let n = socket.read(&mut chunk).await.unwrap();
        assert!(n > 0);
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end - 4]);
    let mut lines = head.lines();
    let path = lines
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_owned();
    let mut headers = HashMap::new();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_owned();
            if key == "content-length" {
                content_len = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        let n = socket.read(&mut chunk).await.unwrap();
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    RecordedRequest {
        path,
        headers,
        body: String::from_utf8_lossy(&body[..content_len]).into_owned(),
    }
}

async fn signed_in_google(port: u16) -> (tempfile::TempDir, Google<PlainTcp>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_async(dir.path()).await.unwrap();
    let key = DpopKey::generate().unwrap();
    let record = AccountRecord {
        subject: "sub-1".into(),
        email: Some("u@example.com".into()),
        label: "u@example.com".into(),
        client_id: "cid".into(),
        tokens: Some(Tokens {
            access_token: "ya29.valid-token".into(),
            refresh_token: "1//ref".into(),
            expires_at_ms: i64::MAX,
            refresh_expires_at_ms: None,
            scope: SCOPES.into(),
        }),
        dpop: Some(DpopBinding {
            pkcs8_b64: key.to_pkcs8_b64(),
            nonce: None,
        }),
    };
    let id = record.id();
    store.save_account(&record).await.unwrap();
    let endpoints = Endpoints {
        api_base_url: Url::parse(&format!("http://127.0.0.1:{port}/v1beta"))
            .unwrap(),
        ..Endpoints::default()
    };
    let auth = GoogleAuth::with_endpoints(
        store,
        OAuthClientConfig::new("cid", "csec"),
        endpoints,
        PlainTcp,
    );
    (dir, Google::new(auth, id))
}

fn sse_frame(value: &Value) -> String {
    format!("data: {value}\n\n")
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

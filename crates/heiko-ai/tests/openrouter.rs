//! Tests for OpenRouter OAuth PKCE, local account storage, and Responses SSE
//! streaming client.

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests are synchronous entry points (ADR 0028)"
)]

use std::io;

use futures_util::StreamExt;
use hegel::{TestCase, generators as gs};
use heiko_ai::{
    event::{Accumulator, AssistantEvent, DoneReason},
    http::Dialer,
    llm::Llm as _,
    message::{Message, Timestamp, UserContent, UserMessage},
    openrouter::{
        APP_REFERER,
        APP_TITLE,
        Endpoints,
        OpenRouter,
        OpenRouterAuth,
        SseResponsesParser,
        Store,
        build_request_body,
        classify_http_error,
        parse_callback,
    },
    responses::request::Settings,
    retry::{Class, Recovery},
};
use serde_json::json;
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

fn user_msg(text: &str, timestamp: Timestamp) -> Message {
    Message::User(UserMessage {
        content: UserContent::Text(text.to_owned()),
        timestamp,
    })
}

fn sample_settings(model: &str) -> Settings {
    Settings {
        speed: Default::default(),
        model: model.to_owned(),
        instructions: Some("be concise".into()),
        tools: Vec::new(),
        reasoning: None,
        text_format: None,
        max_output_tokens: Some(1024),
        lineage: None,
    }
}

fn sample_sse_payload() -> Vec<u8> {
    let frames = [
        ": OPENROUTER PROCESSING\n\n".to_owned(),
        format!(
            "data: {}\n\n",
            json!({
                "type": "response.created",
                "response": { "id": "resp_or_1", "status": "in_progress" }
            })
        ),
        format!(
            "data: {}\n\n",
            json!({
                "type": "response.output_item.added",
                "output_index": 0,
                "item": { "type": "message", "id": "msg_1", "role": "assistant", "content": [] }
            })
        ),
        format!(
            "data: {}\n\n",
            json!({
                "type": "response.output_text.delta",
                "output_index": 0,
                "content_index": 0,
                "delta": "Hello "
            })
        ),
        format!(
            "data: {}\n\n",
            json!({
                "type": "response.output_text.delta",
                "output_index": 0,
                "content_index": 0,
                "delta": "from OpenRouter"
            })
        ),
        format!(
            "data: {}\n\n",
            json!({
                "type": "response.output_item.done",
                "output_index": 0,
                "item": {
                    "type": "message",
                    "id": "msg_1",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": "Hello from OpenRouter" }]
                }
            })
        ),
        format!(
            "data: {}\n\n",
            json!({
                "type": "response.completed",
                "response": {
                    "id": "resp_or_1",
                    "status": "completed",
                    "usage": {
                        "input_tokens": 12,
                        "output_tokens": 4,
                        "total_tokens": 16
                    }
                }
            })
        ),
        "data: [DONE]\n\n".to_owned(),
    ];
    frames.concat().into_bytes()
}

#[hegel::test(test_cases = 100)]
fn sse_parser_is_invariant_to_arbitrary_chunking(tc: TestCase) {
    let payload = sample_sse_payload();
    let ts: Timestamp = 1_700_000_000_000;

    let mut whole = SseResponsesParser::new("anthropic/claude-sonnet-4.6", ts);
    let mut expected = whole.push(&payload);
    expected.extend(whole.finish());

    let cuts = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(32))
            .min_size(1)
            .max_size(40),
    );
    let mut chunked =
        SseResponsesParser::new("anthropic/claude-sonnet-4.6", ts);
    let mut actual = Vec::new();
    let mut pos = 0;
    for step in cuts {
        if pos >= payload.len() {
            break;
        }
        let next = (pos + step).min(payload.len());
        actual.extend(chunked.push(&payload[pos..next]));
        pos = next;
    }
    if pos < payload.len() {
        actual.extend(chunked.push(&payload[pos..]));
    }
    actual.extend(chunked.finish());

    assert_eq!(actual, expected);

    // Every emitted event obeys the strict AssistantEvent grammar.
    let mut acc = Accumulator::new();
    for ev in &actual {
        acc.push(ev.clone()).expect("valid event grammar");
    }
    assert!(matches!(
        actual.last(),
        Some(AssistantEvent::Done {
            reason: DoneReason::Stop,
            ..
        })
    ));
}

#[test]
fn parse_callback_extracts_code_and_rejects_errors() {
    assert_eq!(
        parse_callback("http://127.0.0.1:8788/oauth2callback?code=or_abc123")
            .unwrap(),
        "or_abc123"
    );
    assert_eq!(
        parse_callback("/oauth2callback?code=or_xyz").unwrap(),
        "or_xyz"
    );
    assert!(
        parse_callback("http://127.0.0.1:8788/oauth2callback?error=denied")
            .is_err()
    );
    assert!(parse_callback("http://127.0.0.1:8788/oauth2callback").is_err());
}

#[test]
fn build_request_body_is_stateless_and_streaming() {
    let body = build_request_body(
        &sample_settings("anthropic/claude-sonnet-4.6"),
        &[user_msg("hi", 1)],
    );
    assert_eq!(body["model"], "anthropic/claude-sonnet-4.6");
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    assert!(body.get("type").is_none());
    assert!(body.get("prompt_cache_key").is_none());
}

#[test]
fn http_error_classification_maps_credits_auth_and_rate_limits() {
    let (class, _, refusal) = classify_http_error(
        402,
        r#"{"error":{"message":"Insufficient credits"}}"#,
    );
    assert_eq!(class, Class::Fatal);
    assert_eq!(refusal.unwrap().recovery, Recovery::UsageLimit);

    let (class, _, refusal) =
        classify_http_error(401, r#"{"error":{"message":"Invalid key"}}"#);
    assert_eq!(class, Class::Fatal);
    assert_eq!(refusal.unwrap().recovery, Recovery::SignInAgain);

    let (class, _, refusal) =
        classify_http_error(429, r#"{"error":{"message":"Rate limited"}}"#);
    assert_eq!(class, Class::Retryable);
    assert_eq!(refusal.unwrap().recovery, Recovery::RetryLater);

    // Anthropic & OpenAI context-overflow HTTP 400s classify as ContextOverflow.
    for body in [
        r#"{"error":{"message":"prompt is too long: 210432 tokens > 200000 maximum"}}"#,
        r#"{"error":{"code":"context_length_exceeded","message":"bad request"}}"#,
    ] {
        let (class, _, refusal) = classify_http_error(400, body);
        assert_eq!(class, Class::ContextOverflow, "{body}");
        assert!(refusal.is_none());
    }

    // Non-overflow HTTP 400 mentioning "token" must remain Fatal, not ContextOverflow.
    let (class, _, _) = classify_http_error(
        400,
        r#"{"error":{"message":"max_output_tokens must be positive"}}"#,
    );
    assert_eq!(class, Class::Fatal);
}

async fn start_mock_openrouter() -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let sse = sample_sse_payload();
    let handle = tokio::spawn(async move {
        for _ in 0..3 {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            if first_line.starts_with("POST /api/v1/auth/keys ") {
                assert!(req.contains("code_challenge_method"));
                let body = r#"{"key":"sk-or-v1-test-key","user_id":"user-42"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            } else if first_line.starts_with("GET /api/v1/key ") {
                assert!(
                    req.contains("authorization: Bearer sk-or-v1-test-key")
                        || req.contains(
                            "Authorization: Bearer sk-or-v1-test-key"
                        )
                );
                let body = r#"{"data":{"label":"heiko-desktop"}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            } else if first_line.starts_with("POST /api/v1/responses ") {
                assert!(req.contains(APP_REFERER));
                assert!(req.contains(APP_TITLE));
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    sse.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&sse).await;
            }
        }
    });
    (format!("http://{addr}"), handle)
}

#[tokio::test]
async fn oauth_pkce_exchange_and_streaming_responses_end_to_end() {
    let (base, server) = start_mock_openrouter().await;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_async(dir.path().join("openrouter"))
        .await
        .unwrap();
    let endpoints = Endpoints {
        auth_url: Url::parse(&format!("{base}/auth")).unwrap(),
        exchange_url: Url::parse(&format!("{base}/api/v1/auth/keys")).unwrap(),
        key_info_url: Url::parse(&format!("{base}/api/v1/key")).unwrap(),
        api_base_url: Url::parse(&format!("{base}/api/v1")).unwrap(),
    };
    let auth = OpenRouterAuth::with_dialer(store.clone(), endpoints, PlainTcp);

    let sign_in = auth.begin_sign_in("http://127.0.0.1:8788/oauth2callback");
    assert!(sign_in.url.as_str().contains("code_challenge_method=S256"));
    let signed = auth.exchange("auth_code_1", &sign_in.pkce).await.unwrap();
    assert_eq!(signed.account.label, "heiko-desktop");
    assert_eq!(
        store.active_async().await.unwrap(),
        Some(signed.account.id.clone())
    );

    let client = OpenRouter::new(auth.clone(), signed.account.id.clone());
    let mut session = client
        .open(sample_settings("anthropic/claude-sonnet-4.6"))
        .await
        .unwrap();
    let mut stream = session.respond(&[user_msg("hello", 1)], 2);
    let mut text = String::new();
    let mut done = false;
    while let Some(ev) = stream.next().await {
        match ev {
            AssistantEvent::TextDelta { delta, .. } => text.push_str(&delta),
            AssistantEvent::Done {
                reason: DoneReason::Stop,
                ..
            } => done = true,
            _ => {}
        }
    }
    assert_eq!(text, "Hello from OpenRouter");
    assert!(done);

    auth.sign_out(&signed.account.id).await.unwrap();
    assert!(store.active_async().await.unwrap().is_none());
    let _ = server.await;
}

#[test]
fn premature_sse_close_reports_openrouter_message_and_valid_grammar() {
    let mut parser = SseResponsesParser::new("anthropic/claude-sonnet-4.6", 1);
    let mut events = parser.push(
        b"data: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\"}}\n\n",
    );
    events.extend(parser.finish());

    let mut acc = Accumulator::new();
    for ev in &events {
        acc.push(ev.clone()).expect("valid event grammar");
    }
    match events.last() {
        Some(AssistantEvent::Error { message, .. }) => {
            assert!(
                message.contains("OpenRouter stream closed"),
                "unexpected message: {message}"
            );
        }
        other => panic!("expected terminal Error, got {other:?}"),
    }

    let mut parser = SseResponsesParser::new("anthropic/claude-sonnet-4.6", 1);
    let err_events = parser.finish_with_error(Some("connection reset"));
    match err_events.last() {
        Some(AssistantEvent::Error { message, .. }) => {
            assert!(
                message.contains("connection reset"),
                "unexpected message: {message}"
            );
        }
        other => panic!("expected terminal Error, got {other:?}"),
    }
}

#[tokio::test]
async fn last_refusal_records_request_id_and_clears_on_next_success() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let sse = sample_sse_payload();
    let server = tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let _ = socket.read(&mut buf).await;
            if attempt == 0 {
                let body = r#"{"error":{"message":"Out of credits"}}"#;
                let resp = format!(
                    "HTTP/1.1 402 Payment Required\r\n\
                     Content-Type: application/json\r\n\
                     x-request-id: req-or-402\r\n\
                     Content-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            } else {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\n\
                     Content-Type: text/event-stream\r\n\
                     Content-Length: {}\r\n\
                     Connection: close\r\n\r\n",
                    sse.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.write_all(&sse).await;
            }
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_async(dir.path().join("openrouter"))
        .await
        .unwrap();
    let id = heiko_ai::openrouter::AccountId::from_seed("u1");
    store
        .save(&heiko_ai::openrouter::AccountRecord {
            id: id.clone(),
            label: "acct".into(),
            api_key: "sk-or-v1-test".into(),
            user_id: Some("u1".into()),
        })
        .await
        .unwrap();
    let base = format!("http://{addr}");
    let endpoints = Endpoints {
        auth_url: Url::parse(&format!("{base}/auth")).unwrap(),
        exchange_url: Url::parse(&format!("{base}/api/v1/auth/keys")).unwrap(),
        key_info_url: Url::parse(&format!("{base}/api/v1/key")).unwrap(),
        api_base_url: Url::parse(&format!("{base}/api/v1")).unwrap(),
    };
    let auth = OpenRouterAuth::with_dialer(store, endpoints, PlainTcp);
    let client = OpenRouter::new(auth, id);
    let mut session = client
        .open(sample_settings("anthropic/claude-sonnet-4.6"))
        .await
        .unwrap();

    // First turn hits 402 -> records UsageLimit refusal with x-request-id.
    let events: Vec<_> =
        session.respond(&[user_msg("hi", 1)], 2).collect().await;
    assert!(matches!(events.last(), Some(AssistantEvent::Error { .. })));
    let refusal = client.last_refusal().expect("402 refusal recorded");
    assert_eq!(refusal.recovery, Recovery::UsageLimit);
    assert_eq!(refusal.request_id.as_deref(), Some("req-or-402"));

    // Second turn succeeds -> clears stale refusal.
    let events: Vec<_> = session
        .respond(&[user_msg("hi again", 3)], 4)
        .collect()
        .await;
    assert!(matches!(events.last(), Some(AssistantEvent::Done { .. })));
    assert_eq!(client.last_refusal(), None);

    let _ = server.await;
}

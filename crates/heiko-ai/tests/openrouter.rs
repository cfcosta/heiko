//! Tests for OpenRouter OAuth PKCE, local account storage, and Responses SSE
//! streaming client.

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests are synchronous entry points (ADR 0028)"
)]

use futures_util::StreamExt;
use hegel::{TestCase, generators as gs};
use heiko_ai::{
    event::{Accumulator, AssistantEvent, DoneReason},
    llm::Llm as _,
    message::Timestamp,
    openrouter::{
        APP_REFERER,
        APP_TITLE,
        AccountStore,
        OpenRouter,
        OpenRouterAuth,
        SseResponsesParser,
        Store,
        build_request_body,
        classify_http_error,
        parse_callback,
    },
    responses::request::Settings,
    retry::{AttemptBudget, Class, Delivery, Recovery},
};
use heiko_testing::inference::openrouter_endpoints as mock_endpoints;

use crate::common::{
    MockReply,
    PlainTcp,
    openrouter_sse_payload,
    spawn_mock_server,
    user_msg,
};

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
    openrouter_sse_payload(
        "resp_or_1",
        &["Hello ", "from OpenRouter"],
        false,
        12,
        4,
    )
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

#[tokio::test]
async fn oauth_pkce_exchange_and_streaming_responses_end_to_end() {
    let sse = String::from_utf8(sample_sse_payload()).unwrap();
    let (port, recorded) = spawn_mock_server(vec![
        MockReply::json(
            200,
            r#"{"key":"sk-or-v1-test-key","user_id":"user-42"}"#,
        ),
        MockReply::json(200, r#"{"data":{"label":"heiko-desktop"}}"#),
        MockReply::sse(sse),
    ])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_async(dir.path().join("openrouter"))
        .await
        .unwrap();
    let auth = OpenRouterAuth::with_dialer(
        store.clone(),
        mock_endpoints(port),
        PlainTcp,
    );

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

    let recorded = recorded.lock().unwrap();
    assert_eq!(recorded.len(), 3);
    assert_eq!(recorded[0].path, "/api/v1/auth/keys");
    assert!(recorded[0].body.contains("code_challenge_method"));
    assert_eq!(recorded[1].path, "/api/v1/key");
    assert_eq!(
        recorded[1].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-or-v1-test-key")
    );
    assert_eq!(recorded[2].path, "/api/v1/responses");
    assert!(
        recorded[2]
            .headers
            .values()
            .any(|v| v.contains(APP_REFERER))
    );
    assert!(recorded[2].headers.values().any(|v| v.contains(APP_TITLE)));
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
    let sse = String::from_utf8(sample_sse_payload()).unwrap();
    let (port, _recorded) = spawn_mock_server(vec![
        MockReply::json_with_headers(
            402,
            vec![("x-request-id".into(), "req-or-402".into())],
            r#"{"error":{"message":"Out of credits"}}"#,
        ),
        MockReply::sse(sse),
    ])
    .await;

    let (_dir, client) = local_client(port).await;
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

    // Second turn succeeds and clears the stale refusal.
    let events: Vec<_> = session
        .respond(&[user_msg("hi again", 3)], 4)
        .collect()
        .await;
    assert!(matches!(events.last(), Some(AssistantEvent::Done { .. })));
    assert_eq!(client.last_refusal(), None);
}

async fn local_client(port: u16) -> (tempfile::TempDir, OpenRouter<PlainTcp>) {
    let dir = tempfile::tempdir().unwrap();
    let client = heiko_testing::inference::openrouter(dir.path(), port).await;
    (dir, client)
}

#[tokio::test]
async fn retry_hints_and_request_ids_belong_to_their_attempt() {
    use std::time::Duration;
    let (port, recorded) = spawn_mock_server(vec![
        MockReply::json_with_headers(
            429,
            vec![
                ("X-Request-Id".into(), "req_first".into()),
                ("Retry-After".into(), "0".into()),
                ("Retry-After-Ms".into(), "24".into()),
            ],
            r#"{"error":{"message":"busy"}}"#,
        ),
        MockReply::sse(String::from_utf8(sample_sse_payload()).unwrap()),
    ])
    .await;
    let (_dir, client) = local_client(port).await;
    let mut session = client
        .open(sample_settings("anthropic/claude-sonnet-4.6"))
        .await
        .unwrap();
    let input = [user_msg("hi", 1)];
    let budget = AttemptBudget::default();
    let events: Vec<_> =
        session.respond_with(&input, 2, &budget).collect().await;
    assert!(matches!(
        events.last(),
        Some(AssistantEvent::Error {
            class: Class::Retryable,
            ..
        })
    ));
    assert_eq!(
        budget.history()[0].retry_after,
        Some(Duration::from_millis(24))
    );
    let delay = budget.retry(Class::Retryable, 0.0).unwrap();
    assert!(delay <= Duration::from_millis(24));
    assert!(budget.history()[1].not_before >= budget.history()[0].retry_at);
    tokio::time::sleep(delay).await;
    let events: Vec<_> =
        session.respond_with(&input, 3, &budget).collect().await;
    assert!(matches!(events.last(), Some(AssistantEvent::Done { .. })));
    let attempts = budget.history();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0].request_id.as_deref(), Some("req_first"));
    assert_eq!(attempts[0].status, Some(429));
    assert_eq!(attempts[0].delivery, Delivery::Rejected);
    assert_eq!(attempts[1].request_id, None);
    assert_eq!(attempts[1].delivery, Delivery::Completed);
    assert_eq!(attempts[1].retry_after, None);
    assert_eq!(recorded.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_read_post_lost_before_the_headers_cannot_retry() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let (_dir, client) =
        local_client(listener.local_addr().unwrap().port()).await;
    let mut session = client
        .open(sample_settings("anthropic/claude-sonnet-4.6"))
        .await
        .unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        crate::common::read_http_request(&mut socket).await
    });
    let budget = AttemptBudget::default();
    let events: Vec<_> = session
        .respond_with(&[user_msg("sent once", 1)], 2, &budget)
        .collect()
        .await;
    assert!(server.await.unwrap().body.contains("sent once"));
    assert!(matches!(
        events.last(),
        Some(AssistantEvent::Error {
            class: Class::Fatal,
            ..
        })
    ));
    assert_eq!(budget.history()[0].delivery, Delivery::Ambiguous);
    assert_eq!(budget.retry(Class::Retryable, 0.0), None);
}

/// The store's files, byte for byte: the record under its id, and the
/// active file naming the account in use or none.
#[tokio::test]
async fn store_files_are_pinned() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("openrouter");
    let store = Store::open_async(&root).await.unwrap();
    let record = heiko_ai::openrouter::AccountRecord {
        id: heiko_ai::openrouter::AccountId::from_seed("user-1"),
        label: "heiko-key".into(),
        api_key: "sk-or-v1-secret".into(),
        user_id: None,
    };
    let id = record.id.as_str().to_owned();
    store.save(&record).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(
            root.join("accounts").join(format!("{id}.json"))
        )
        .unwrap(),
        format!(
            "{{\n  \"id\": \"{id}\",\n  \"label\": \"heiko-key\",\n  \
             \"api_key\": \"sk-or-v1-secret\"\n}}"
        )
    );
    assert_eq!(store.load(&record.id).unwrap().as_ref(), Some(&record));
    assert_eq!(
        store.load_async(&record.id).await.unwrap().as_ref(),
        Some(&record)
    );

    let active = root.join("active");
    store.set_active(&record.id).await.unwrap();
    assert_eq!(std::fs::read_to_string(&active).unwrap(), id);
    assert_eq!(store.active().unwrap(), Some(record.id.clone()));
    assert_eq!(store.active_async().await.unwrap(), Some(record.id.clone()));

    store.clear_active().await.unwrap();
    assert!(!active.exists());
    assert_eq!(store.active().unwrap(), None);
}

#[test]
fn explicit_denials_beat_status_and_overflow_wording() {
    for (status, code, expected) in [
        (429, "insufficient_quota", Recovery::UsageLimit),
        (503, "billing_hard_limit_reached", Recovery::UsageLimit),
        (400, "invalid_api_key", Recovery::SignInAgain),
        (401, "server_error", Recovery::SignInAgain),
        (403, "rate_limit_exceeded", Recovery::Restricted),
    ] {
        let body = serde_json::json!({
            "error": {"code": code, "message":"maximum context length exceeded"}
        })
        .to_string();
        let (class, _, refusal) = classify_http_error(status, &body);
        assert_eq!(class, Class::Fatal, "{status} {code}");
        let refusal = refusal.expect("provider denial");
        assert_eq!(refusal.recovery, expected);
        assert_eq!(refusal.code.as_deref(), Some(code));
    }
}

#[tokio::test]
async fn streaming_requires_the_declared_event_format() {
    let sse = String::from_utf8(sample_sse_payload()).unwrap();
    let mut valid = MockReply::sse(&sse);
    valid.content_type = "Text/Event-Stream; charset=utf-8";
    let (port, recorded) =
        spawn_mock_server(vec![MockReply::json(200, sse), valid]).await;
    let (_dir, client) = local_client(port).await;
    let mut session = client.open(sample_settings("m")).await.unwrap();
    let budget = AttemptBudget::default();
    let events: Vec<_> = session.respond_with(&[], 1, &budget).collect().await;
    assert!(matches!(events.as_slice(), [
        AssistantEvent::Start { .. },
        AssistantEvent::Error { class: Class::Fatal, message, .. }
    ] if message.contains("text/event-stream")));
    assert_eq!(budget.history()[0].delivery, Delivery::Ambiguous);
    let second: Vec<_> = session.respond(&[], 2).collect().await;
    assert!(matches!(second.last(), Some(AssistantEvent::Done { .. })));
    assert_eq!(recorded.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_truncated_or_too_large_refusal_cannot_authorize_retry() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let (_dir, client) =
        local_client(listener.local_addr().unwrap().port()).await;
    let mut session = client.open(sample_settings("m")).await.unwrap();
    let server = tokio::spawn(async move {
        for n in [3, 65537] {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = crate::common::read_http_request(&mut socket).await;
            socket.write_all(b"HTTP/1.1 429 Busy\r\nContent-Length: 65537\r\nX-Request-Id: req1\r\n\r\n").await.unwrap();
            let _ = socket.write_all(&vec![b'a'; n]).await;
        }
    });
    for _ in 0..2 {
        let budget = AttemptBudget::default();
        let events: Vec<_> =
            session.respond_with(&[], 1, &budget).collect().await;
        assert!(matches!(events.last(), Some(AssistantEvent::Error {
            class: Class::Fatal, message, ..
        }) if message.contains("429") && message.len() < 256));
        assert_eq!(budget.history()[0].request_id.as_deref(), Some("req1"));
        assert_eq!(budget.retry(Class::Retryable, 0.0), None);
        assert!(client.last_refusal().is_none());
    }
    server.await.unwrap();
}

#[tokio::test]
async fn clones_share_the_connection_and_never_replay_after_a_lost_reply() {
    use std::time::Duration;

    use tokio::{io::AsyncWriteExt, net::TcpListener, time::timeout};

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let (_dir, client) =
        local_client(listener.local_addr().unwrap().port()).await;
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        for turn in 1..=3 {
            let req = crate::common::read_http_request(&mut socket).await;
            assert_eq!(req.path, "/api/v1/responses");
            assert!(!req.headers.contains_key("connection"));
            assert!(req.body.contains(&format!("question {turn}")));
            if turn == 3 {
                break;
            }
            let payload = sample_sse_payload();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n",
                payload.len()
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&payload).await.unwrap();
        }
        drop(socket);
        // No reconnect or second POST may be hidden below AttemptBudget.
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    });
    let mut first = client.open(sample_settings("m")).await.unwrap();
    let mut other = client.clone().open(sample_settings("m")).await.unwrap();
    timeout(Duration::from_secs(3), async {
        for turn in 1..=3 {
            let session = if turn == 2 { &mut other } else { &mut first };
            let budget = AttemptBudget::default();
            let events = session
                .respond_with(
                    &[user_msg(&format!("question {turn}"), 1)],
                    2,
                    &budget,
                )
                .collect::<Vec<_>>()
                .await;
            if turn < 3 {
                assert!(
                    matches!(events.last(), Some(AssistantEvent::Done { .. })),
                    "{events:?}"
                );
            } else {
                assert!(matches!(
                    events.last(),
                    Some(AssistantEvent::Error {
                        class: Class::Fatal,
                        ..
                    })
                ));
                assert_eq!(budget.history()[0].delivery, Delivery::Ambiguous);
                assert_eq!(budget.retry(Class::Retryable, 0.0), None);
            }
        }
        server.await.unwrap();
    })
    .await
    .expect("the same open socket serves both clients");
}

#[tokio::test]
async fn openrouter_posts_the_complete_current_history_after_rewrites() {
    let payload = String::from_utf8(sample_sse_payload()).unwrap();
    let (port, recorded) =
        spawn_mock_server((0..6).map(|_| MockReply::sse(&payload)).collect())
            .await;
    let (_dir, client) = local_client(port).await;
    crate::common::check_http_history(
        &client,
        sample_settings("anthropic/claude-sonnet-4.6"),
        recorded,
        build_request_body,
    )
    .await;
}

#[tokio::test]
async fn a_response_acknowledgement_blocks_replay_even_without_output() {
    let cases = [
        (
            r#"{"type":"error","code":"server_error","usage":{"input_tokens":8}}"#,
            8,
        ),
        (
            r#"{"type":"response.queued","response":{}}

data: {"type":"error","code":"server_error"}"#,
            0,
        ),
        (
            r#"{"type":"response.in_progress"}

data: {"type":"error","code":"server_error"}"#,
            0,
        ),
        (
            r#"{"type":"error","code":"server_error","response":{"usage":{"input_tokens":17}}}"#,
            17,
        ),
        (
            r#"{"type":"response.failed","response":{"error":{"code":"server_error"},"usage":{"input_tokens":2}}}"#,
            2,
        ),
        (
            r#"{"type":"response.created","response":{}}

data: {"type":"error","code":"server_error"}"#,
            0,
        ),
        (
            r#"{"type":"response.in_progress","response":{"id":"accepted"}}

data: {"type":"error","code":"server_error"}"#,
            0,
        ),
    ];
    let (port, recorded) = spawn_mock_server(
        cases
            .iter()
            .map(|(body, _)| MockReply::sse(format!("data: {body}\n\n")))
            .collect(),
    )
    .await;
    let (_dir, client) = local_client(port).await;
    let mut session = client.open(sample_settings("model")).await.unwrap();
    for (body, billed) in cases {
        let budget = AttemptBudget::default();
        let events: Vec<_> = session
            .respond_with(&[user_msg("hello", 1)], 2, &budget)
            .collect()
            .await;
        let [
            AssistantEvent::Start { .. },
            AssistantEvent::Error { class, usage, .. },
        ] = events.as_slice()
        else {
            panic!("{events:?}")
        };
        assert_eq!(*class, Class::Fatal, "{body}");
        assert_eq!(usage.input, billed, "{body}");
        let attempt = &budget.history()[0];
        assert_eq!(attempt.delivery, Delivery::Accepted, "{body}");
        assert_eq!(attempt.code.as_deref(), Some("server_error"));
        assert_eq!(budget.retry(Class::Retryable, 0.0), None);
        assert!(!budget.can_repair());
    }
    assert_eq!(recorded.lock().unwrap().len(), cases.len());
}

#[tokio::test]
async fn a_gateway_error_does_not_prove_rejection_of_an_inference_post() {
    let cases = [
        (500, Delivery::Ambiguous),
        (502, Delivery::Ambiguous),
        (504, Delivery::Ambiguous),
        (503, Delivery::Rejected),
        (429, Delivery::Rejected),
        (408, Delivery::Rejected),
    ];
    let (port, received) = spawn_mock_server(cases.iter().map(|(status,_)|
        MockReply::json_with_headers(
            *status,
            vec![("Retry-After".into(), "1".into())],
            r#"{"error":{"code":"server_error","message":"try again"}}"#,
        )).collect()).await;
    let (_dir, client) = local_client(port).await;
    let mut session = client.open(sample_settings("model")).await.unwrap();
    for (i, (status, delivery)) in cases.into_iter().enumerate() {
        let budget = AttemptBudget::default();
        let events: Vec<_> = session
            .respond_with(&[user_msg("once", 1)], 2, &budget)
            .collect()
            .await;
        let allowed = delivery == Delivery::Rejected;
        let expected = if allowed {
            Class::Retryable
        } else {
            Class::Fatal
        };
        assert!(
            matches!(events.last(), Some(AssistantEvent::Error {class, ..}) if *class == expected),
            "{status}: {events:?}"
        );
        let attempt = &budget.history()[0];
        assert_eq!(attempt.delivery, delivery, "{status}");
        assert_eq!(attempt.class, Some(expected));
        assert_eq!(attempt.status, Some(status));
        assert_eq!(
            attempt.retry_after,
            Some(std::time::Duration::from_secs(1))
        );
        let delay = budget.retry(Class::Retryable, 0.);
        assert_eq!(delay.is_some(), allowed);
        if allowed {
            assert!(delay.unwrap() <= std::time::Duration::from_secs(1));
            assert!(
                budget.history()[1].not_before.unwrap()
                    >= attempt.retry_at.unwrap()
            );
        }
        assert_eq!(received.lock().unwrap().len(), i + 1);
    }
}

#[tokio::test]
async fn a_throttle_requires_an_unambiguous_body_without_acceptance_evidence() {
    let cases = [
        (
            r#"{"error":{"code":"insufficient_quota","code":"server_error"}}"#,
            Delivery::Ambiguous,
        ),
        (r#"{"error":{"message":"busy""#, Delivery::Ambiguous),
        (
            r#"{"response":{"id":"r","status":"failed"}}"#,
            Delivery::Accepted,
        ),
        (
            r#"{"response":{"usage":{"input_tokens":11}}}"#,
            Delivery::Accepted,
        ),
    ];
    let (port, received) = spawn_mock_server(
        cases
            .iter()
            .map(|(body, _)| MockReply::json(429, *body))
            .collect(),
    )
    .await;
    let (_dir, client) = local_client(port).await;
    let mut session = client.open(sample_settings("model")).await.unwrap();
    for (body, expected) in cases {
        let budget = AttemptBudget::default();
        let events: Vec<_> = session
            .respond_with(&[user_msg("once", 1)], 2, &budget)
            .collect()
            .await;
        assert!(
            matches!(
                events.last(),
                Some(AssistantEvent::Error {
                    class: Class::Fatal,
                    ..
                })
            ),
            "{body}: {events:?}"
        );
        let attempt = &budget.history()[0];
        assert_eq!(attempt.delivery, expected);
        assert_eq!(
            attempt.accepted_after.is_some(),
            expected == Delivery::Accepted
        );
        assert_ne!(attempt.recovery, Some(Recovery::RetryLater));
        assert_eq!(budget.retry(Class::Retryable, 0.), None);
        assert!(!budget.can_repair());
    }
    assert_eq!(received.lock().unwrap().len(), cases.len());
}

#[test]
fn only_the_router_charge_counts_even_when_an_upstream_cost_is_present() {
    use heiko_ai::message::Usage;
    let mut sum = Usage::default();
    for (charge, expected) in [
        (serde_json::json!(0.125), 0.125),
        (serde_json::json!(null), 0.),
        (serde_json::json!("0.8"), 0.),
        (serde_json::json!(-2.), 0.),
        (serde_json::json!(1.0e308), 1.0e308),
    ] {
        for kind in [
            "response.completed",
            "response.failed",
            "response.incomplete",
        ] {
            let frame = serde_json::json!({
                "type": kind,
                "response":{
                    "status":kind.trim_start_matches("response."),
                    "incomplete_details":{"reason":"max_output_tokens"},
                    "error":{"message":"failure","code":"server_error"},
                    "usage":{"cost":charge,"total_tokens":14,
                        "cost_details":{"upstream_inference_cost":5.,"upstream_inference_input_cost":1.,"upstream_inference_output_cost":4.}}
                }
            });
            let mut parser = SseResponsesParser::new("model", 1);
            let events = parser.push(format!("data: {frame}\n\n").as_bytes());
            let Some(
                AssistantEvent::Done { usage, .. }
                | AssistantEvent::Error { usage, .. },
            ) = events.last()
            else {
                panic!("{events:?}")
            };
            assert_eq!(usage.total_tokens, 14);
            assert_eq!(usage.cost.total, expected);
            assert_eq!((usage.cost.input, usage.cost.output), (0., 0.));
            sum += usage;
        }
    }
    assert_eq!(sum.cost.total, f64::MAX);
}

#[test]
fn router_error_types_disambiguate_the_responses_code() {
    for (status, kind, native, expected, recovery) in [
        (
            400,
            "context_length_exceeded",
            "invalid_prompt",
            Class::ContextOverflow,
            None,
        ),
        (
            400,
            "invalid_request",
            "invalid_prompt",
            Class::Fatal,
            Some(Recovery::FixRequest),
        ),
        (
            429,
            "authentication",
            "server_error",
            Class::Fatal,
            Some(Recovery::SignInAgain),
        ),
        (
            429,
            "payment_required",
            "server_error",
            Class::Fatal,
            Some(Recovery::UsageLimit),
        ),
        (
            503,
            "permission_denied",
            "server_error",
            Class::Fatal,
            Some(Recovery::Restricted),
        ),
        (
            502,
            "provider_unavailable",
            "server_error",
            Class::Fatal,
            None,
        ),
        (408, "timeout", "server_error", Class::Fatal, None),
        (
            503,
            "provider_overloaded",
            "server_error",
            Class::Retryable,
            Some(Recovery::RetryLater),
        ),
        (
            429,
            "rate_limit_exceeded",
            "rate_limit_exceeded",
            Class::Retryable,
            Some(Recovery::RetryLater),
        ),
    ] {
        let body = serde_json::json!({"error_type":kind, "error":{"message":"failure","code":native}});
        let (class, _, refusal) =
            classify_http_error(status, &body.to_string());
        assert_eq!(class, expected, "{kind}");
        assert_eq!(refusal.as_ref().map(|r| r.recovery), recovery, "{kind}");
        if let Some(r) = refusal {
            assert_eq!(r.code.as_deref(), Some(kind));
        }
    }
}

#[tokio::test]
async fn a_router_stream_can_explain_a_generic_error_without_replaying_accepted_work()
 {
    let cases = [
        (
            "authentication",
            false,
            Class::Fatal,
            Some(Recovery::SignInAgain),
        ),
        ("provider_unavailable", false, Class::Fatal, None),
        (
            "provider_overloaded",
            false,
            Class::Retryable,
            Some(Recovery::RetryLater),
        ),
        ("provider_overloaded", true, Class::Fatal, None),
        (
            "authentication",
            true,
            Class::Fatal,
            Some(Recovery::SignInAgain),
        ),
        ("unknown_failure", false, Class::Fatal, None),
    ];
    let (port,received)=spawn_mock_server(cases.iter().map(|(kind,accepted,_,_)| {
        let mut response=serde_json::json!({"error_type":kind,"error":{"message":"failure","code":"server_error"}});
        if *accepted {
            response["id"]="accepted".into();
        }
        let frame=serde_json::json!({"type":"response.failed","response":response});
        let mut reply=MockReply::sse(format!("data: {frame}\n\n"));
        reply.headers.push(("x-request-id".into(),"which".into()));
        reply
    }).collect()).await;
    let (_dir, client) = local_client(port).await;
    let mut session = client.open(sample_settings("model")).await.unwrap();
    for (kind, accepted, expected, recovery) in cases {
        let budget = AttemptBudget::default();
        let events: Vec<_> = session
            .respond_with(&[user_msg("once", 1)], 2, &budget)
            .collect()
            .await;
        assert!(
            matches!(events.last(),Some(AssistantEvent::Error{class,..}) if *class==expected),
            "{kind}: {events:?}"
        );
        let attempt = &budget.history()[0];
        assert_eq!(attempt.delivery == Delivery::Accepted, accepted, "{kind}");
        assert_eq!(attempt.code.as_deref(), Some(kind), "{kind}");
        assert_eq!(attempt.request_id.as_deref(), Some("which"));
        assert_eq!(attempt.recovery, recovery);
        assert_eq!(
            budget.retry(Class::Retryable, 0.).is_some(),
            expected == Class::Retryable
        );
        assert_eq!(client.last_refusal().map(|r| r.recovery), recovery);
    }
    assert_eq!(received.lock().unwrap().len(), cases.len());
}

#[tokio::test]
async fn a_redirect_cannot_forward_credentials_or_turn_a_post_into_a_get() {
    let (other, trap) = spawn_mock_server(vec![MockReply::sse(
        String::from_utf8(sample_sse_payload()).unwrap(),
    )])
    .await;
    let statuses = [301, 302, 303, 307, 308, 407];
    let (port, requests) = spawn_mock_server(
        statuses
            .into_iter()
            .map(|status| {
                MockReply::json_with_headers(
                    status,
                    vec![(
                        "Location".into(),
                        format!("http://127.0.0.1:{other}/unexpected"),
                    )],
                    "{}",
                )
            })
            .collect(),
    )
    .await;
    let (_dir, client) = local_client(port).await;
    let mut session = client.open(sample_settings("model")).await.unwrap();
    for status in statuses {
        let budget = AttemptBudget::default();
        let events: Vec<_> = session
            .respond_with(&[user_msg("private", 1)], 2, &budget)
            .collect()
            .await;
        assert!(
            matches!(
                events.last(),
                Some(AssistantEvent::Error {
                    class: Class::Fatal,
                    ..
                })
            ),
            "{events:?}"
        );
        assert_eq!(budget.history()[0].status, Some(status));
        assert!(budget.retry(Class::Retryable, 0.).is_none());
        assert!(trap.lock().unwrap().is_empty());
    }
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), statuses.len());
    assert!(requests.iter().all(|r| r.method == "POST"
        && r.headers["authorization"] == "Bearer sk-or-v1-test"));
}

#[tokio::test]
async fn only_an_exact_fit_reaches_the_http_peer_after_json_escaping() {
    let (port, wire) = spawn_mock_server(vec![MockReply::sse(
        String::from_utf8(sample_sse_payload()).unwrap(),
    )])
    .await;
    let (_dir, client) = local_client(port).await;
    let input = [user_msg(&"\0".repeat(1000), 1)];
    let settings = sample_settings("model");
    let expected = build_request_body(&settings, &input);
    let size = serde_json::to_vec(&expected).unwrap().len();
    assert!(size > 6000);
    for exact in [false, true] {
        let client = client.clone().with_limits(
            heiko_ai::http::Limits {
                max_request_bytes: size - usize::from(!exact),
                ..Default::default()
            },
            Default::default(),
        );
        let mut session = client.open(settings.clone()).await.unwrap();
        let budget = AttemptBudget::default();
        let events: Vec<_> =
            session.respond_with(&input, 2, &budget).collect().await;
        if exact {
            assert!(
                matches!(events.last(), Some(AssistantEvent::Done { .. })),
                "{events:?}"
            );
        } else {
            assert!(
                matches!(events.last(),Some(AssistantEvent::Error{class:Class::Fatal,message,..}) if message.contains("byte limit"))
            );
            assert_eq!(budget.history()[0].delivery, Delivery::Rejected);
            assert!(wire.lock().unwrap().is_empty());
        }
    }
    let requests = wire.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].body.len(), size);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&requests[0].body).unwrap(),
        expected
    );
}

#[tokio::test]
async fn a_retry_after_beyond_the_clock_range_stops_backoff() {
    let (port, recorded) =
        spawn_mock_server(vec![MockReply::json_with_headers(
            429,
            vec![
                ("Retry-After".into(), "1".into()),
                ("Retry-After-Ms".into(), "9".repeat(200)),
            ],
            r#"{"error":{"message":"busy"}}"#,
        )])
        .await;
    let (_dir, client) = local_client(port).await;
    let mut session = client.open(sample_settings("model")).await.unwrap();
    let budget = AttemptBudget::default();
    let events: Vec<_> = session
        .respond_with(&[user_msg("hi", 1)], 2, &budget)
        .collect()
        .await;
    assert!(matches!(
        events.last(),
        Some(AssistantEvent::Error {
            class: Class::Retryable,
            ..
        })
    ));
    assert_eq!(budget.retry(Class::Retryable, 0.), None);
    assert_eq!(
        budget.history()[0].retry_after,
        Some(std::time::Duration::MAX)
    );
    assert_eq!(budget.number(), 1);
    assert_eq!(recorded.lock().unwrap().len(), 1);
}

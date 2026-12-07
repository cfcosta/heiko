//! Property tests (`hegel`) and deterministic unit tests for the shared
//! sans-IO SSE turn state machine (`heiko_ai::sse`) and OAuth sign-in state
//! machine (`heiko_ai::oauth::SignInMachine`).

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use hegel::{TestCase, generators as gs};
use heiko_ai::{
    event::{Accumulator, AssistantEvent, DoneReason},
    google::InteractionsParser,
    oauth::SignInMachine,
    openrouter::{SseResponsesParser, classify_http_error},
    refusal::Refusal,
    retry::{Class, Recovery},
    sse::{SseDecoder, SseEvent, SseTurn},
};
use serde_json::json;

fn sample_openrouter_sse() -> Vec<u8> {
    let frames = [
        ": OPENROUTER PROCESSING\n\n".to_owned(),
        format!(
            "data: {}\n\n",
            json!({
                "type": "response.created",
                "response": { "id": "resp_1", "status": "in_progress" }
            })
        ),
        format!(
            "data: {}\r\n\r\n",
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
                "delta": "hello"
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
                    "content": [{ "type": "output_text", "text": "hello" }]
                }
            })
        ),
        format!(
            "data: {}\n\n",
            json!({
                "type": "response.completed",
                "response": {
                    "id": "resp_1",
                    "status": "completed",
                    "usage": { "input_tokens": 5, "output_tokens": 2, "total_tokens": 7 }
                }
            })
        ),
        "data: [DONE]\n\n".to_owned(),
    ];
    frames.concat().into_bytes()
}

fn sample_google_sse() -> Vec<u8> {
    let frames = [
        format!(
            "event: interaction.start\ndata: {}\n\n",
            json!({ "event_type": "interaction.start", "interaction": { "id": "i1" } })
        ),
        format!(
            "data: {}\r\n\r\n",
            json!({
                "event_type": "content.delta",
                "delta": { "type": "text", "text": "hi" }
            })
        ),
        format!(
            "data: {}\n\n",
            json!({
                "event_type": "interaction.completed",
                "interaction": { "id": "i1", "status": "completed" }
            })
        ),
    ];
    frames.concat().into_bytes()
}

#[hegel::test(test_cases = 100)]
fn sse_decoder_is_invariant_to_arbitrary_chunking(tc: TestCase) {
    let payload = b": keepalive\n\nevent: msg\ndata: line1\ndata: line2\r\n\r\ndata: tail";
    let mut whole = SseDecoder::new();
    let mut expected = whole.push(payload);
    if let Some(last) = whole.finish() {
        expected.push(last);
    }

    let cuts = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(16))
            .min_size(1)
            .max_size(40),
    );
    let mut chunked = SseDecoder::new();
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
    if let Some(last) = chunked.finish() {
        actual.push(last);
    }

    assert_eq!(actual, expected);
    assert_eq!(
        actual,
        vec![
            SseEvent {
                event: Some("msg".into()),
                data: "line1\nline2".into(),
            },
            SseEvent {
                event: None,
                data: "tail".into(),
            },
        ]
    );
}

#[hegel::test(test_cases = 100)]
fn sse_turn_upholds_event_grammar_across_all_paths(tc: TestCase) {
    let use_google = tc.draw(gs::booleans());
    let mode = tc.draw(gs::integers::<u8>().min_value(0).max_value(5));
    let payload = if use_google {
        sample_google_sse()
    } else {
        sample_openrouter_sse()
    };
    let cut_at = tc.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(payload.len()),
    );
    let step_size = tc.draw(gs::integers::<usize>().min_value(1).max_value(24));

    let events: Vec<AssistantEvent> = if use_google {
        let mut turn = SseTurn::new(
            "gemini-4-neon",
            1,
            InteractionsParser::new("gemini-4-neon", 1),
            |status, body| {
                let (c, r) =
                    heiko_ai::google::classify_http_error(status, body, "m");
                (c, format!("HTTP {status}"), r)
            },
        );
        drive_mode(&mut turn, mode, &payload, cut_at, step_size)
    } else {
        let mut turn = SseTurn::new(
            "anthropic/claude-sonnet-4.6",
            1,
            SseResponsesParser::new("anthropic/claude-sonnet-4.6", 1),
            classify_http_error,
        );
        drive_mode(&mut turn, mode, &payload, cut_at, step_size)
    };

    assert!(!events.is_empty());
    let mut acc = Accumulator::new();
    for ev in &events {
        acc.push(ev.clone()).expect("SseTurn must uphold grammar");
    }
    assert!(matches!(
        events.last(),
        Some(AssistantEvent::Done { .. } | AssistantEvent::Error { .. })
    ));
}

fn drive_mode<P, F>(
    turn: &mut SseTurn<P, F>,
    mode: u8,
    payload: &[u8],
    cut_at: usize,
    step: usize,
) -> Vec<AssistantEvent>
where
    P: heiko_ai::sse::SseParser,
    F: Fn(u16, &str) -> (Class, String, Option<Refusal>),
{
    let mut out = Vec::new();
    match mode {
        0 => {
            let (evs, refusal) = turn.fail_before_open(
                "not signed in".into(),
                Class::Fatal,
                Some(Refusal::sign_in_again("not signed in")),
            );
            assert!(refusal.is_some());
            out.extend(evs);
        }
        1 => {
            let (evs, refusal) = turn.http_error(
                402,
                Some("req-123".into()),
                r#"{"error":{"message":"no credits"}}"#,
            );
            if let Some(r) = refusal {
                assert_eq!(r.request_id.as_deref(), Some("req-123"));
            }
            out.extend(evs);
        }
        2 => {
            // Full stream in chunks + clean EOF + extra post-terminal calls.
            for chunk in payload.chunks(step) {
                out.extend(turn.chunk(chunk));
            }
            out.extend(turn.eof());
            // Post-terminal transport error must be a no-op!
            out.extend(turn.transport_error("late reset"));
        }
        3 => {
            // Truncated stream + premature EOF.
            for chunk in payload[..cut_at].chunks(step) {
                out.extend(turn.chunk(chunk));
            }
            out.extend(turn.eof());
        }
        4 => {
            // Truncated stream + mid-stream transport error.
            for chunk in payload[..cut_at].chunks(step) {
                out.extend(turn.chunk(chunk));
            }
            out.extend(turn.transport_error("connection reset"));
        }
        _ => {
            // Full stream followed by transport error after Done.
            out.extend(turn.chunk(payload));
            out.extend(turn.transport_error("eof after done"));
        }
    }
    assert!(turn.is_finished());
    // Any extra calls after finished must return empty.
    assert!(turn.chunk(b"data: {}\n\n").is_empty());
    assert!(turn.eof().is_empty());
    assert!(turn.transport_error("ignored").is_empty());
    out
}

#[test]
fn google_turn_ignores_transport_error_after_completed_event() {
    let mut turn = SseTurn::new(
        "gemini-4-neon",
        1,
        InteractionsParser::new("gemini-4-neon", 1),
        |status, body| {
            let (c, r) =
                heiko_ai::google::classify_http_error(status, body, "m");
            (c, format!("HTTP {status}"), r)
        },
    );
    let mut events = turn.chunk(&sample_google_sse());
    assert!(turn.is_finished());
    assert!(matches!(
        events.last(),
        Some(AssistantEvent::Done {
            reason: DoneReason::Stop,
            ..
        })
    ));
    // Transport error after Done must not append a second terminal Error.
    events.extend(turn.transport_error("peer closed without close_notify"));
    let mut acc = Accumulator::new();
    for ev in &events {
        acc.push(ev.clone()).expect("valid grammar");
    }
}

#[test]
fn sse_turn_attaches_request_id_to_refusal_on_http_error() {
    let mut turn = SseTurn::new(
        "anthropic/claude-sonnet-4.6",
        1,
        SseResponsesParser::new("anthropic/claude-sonnet-4.6", 1),
        classify_http_error,
    );
    let (events, refusal) = turn.http_error(
        401,
        Some("req-auth-1".into()),
        r#"{"error":{"message":"bad key"}}"#,
    );
    assert_eq!(events.len(), 2);
    let refusal = refusal.expect("401 produces refusal");
    assert_eq!(refusal.recovery, Recovery::SignInAgain);
    assert_eq!(refusal.request_id.as_deref(), Some("req-auth-1"));
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum TestSignIn {
    #[default]
    Idle,
    Waiting(u64),
    Connected(u64),
    Failed(u64),
}

struct DropCounter(Arc<AtomicUsize>);

impl Drop for DropCounter {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[hegel::test(test_cases = 100)]
fn sign_in_machine_ignores_superseded_and_cancelled_completions(tc: TestCase) {
    let drops = Arc::new(AtomicUsize::new(0));
    let mut machine: SignInMachine<TestSignIn, DropCounter> =
        SignInMachine::default();
    let mut started: Vec<u64> = Vec::new();
    let mut expected_active: Option<u64> = None;
    let mut created_handles = 0usize;

    let ops = tc.draw(
        gs::vecs(gs::integers::<u8>().min_value(0).max_value(4))
            .min_size(1)
            .max_size(40),
    );
    for op in ops {
        match op {
            0 => {
                // Begin new attempt.
                let next_expected = started.last().copied().unwrap_or(0) + 1;
                let id = machine.begin(
                    TestSignIn::Waiting(next_expected),
                    DropCounter(drops.clone()),
                );
                assert_eq!(id, next_expected);
                started.push(id);
                created_handles += 1;
                expected_active = Some(id);
                assert_eq!(machine.in_flight_attempt(), Some(id));
                assert_eq!(machine.state(), &TestSignIn::Waiting(id));
            }
            1 if !started.is_empty() => {
                // Finish some previously started attempt (possibly stale!).
                let idx = tc.draw(
                    gs::integers::<usize>()
                        .min_value(0)
                        .max_value(started.len() - 1),
                );
                let attempt = started[idx];
                let ok = tc.draw(gs::booleans());
                let next = if ok {
                    TestSignIn::Connected(attempt)
                } else {
                    TestSignIn::Failed(attempt)
                };
                let before = machine.state().clone();
                let committed = machine.finish(attempt, next.clone());
                if expected_active == Some(attempt) {
                    assert!(committed);
                    assert_eq!(machine.state(), &next);
                    assert_eq!(machine.in_flight_attempt(), None);
                    expected_active = None;
                } else {
                    assert!(!committed);
                    assert_eq!(machine.state(), &before);
                }
            }
            2 => {
                // Cancel.
                machine.cancel(TestSignIn::Idle);
                expected_active = None;
                assert_eq!(machine.in_flight_attempt(), None);
                assert_eq!(machine.state(), &TestSignIn::Idle);
            }
            3 => {
                // Reset (e.g. sign-out or pre-browser failure).
                machine.reset(TestSignIn::Failed(0));
                expected_active = None;
                assert_eq!(machine.in_flight_attempt(), None);
                assert_eq!(machine.state(), &TestSignIn::Failed(0));
            }
            _ => {}
        }
        // Every non-active handle must have been dropped (triggers cancel).
        let live = usize::from(expected_active.is_some());
        assert_eq!(drops.load(Ordering::SeqCst) + live, created_handles);
    }
}

/// Events written with any mix of line ends (each line, the blank line
/// that ends an event too, by LF or CRLF, as the spec allows) decode to
/// exactly those events, in any chunking.
#[hegel::test(test_cases = 200)]
fn sse_events_decode_with_any_line_ends(tc: TestCase) {
    let events: Vec<SseEvent> = tc
        .draw(
            gs::vecs(
                gs::vecs(gs::text().alphabet("ab {}:").min_size(1).max_size(6))
                    .min_size(1)
                    .max_size(3),
            )
            .min_size(1)
            .max_size(5),
        )
        .into_iter()
        .map(|lines| SseEvent {
            event: None,
            data: lines.join("\n"),
        })
        .collect();
    let mut bytes = Vec::new();
    for event in &events {
        for line in event.data.split('\n') {
            bytes.extend(format!("data: {line}").bytes());
            bytes.extend(if tc.draw(gs::booleans()) {
                &b"\r\n"[..]
            } else {
                b"\n"
            });
        }
        bytes.extend(if tc.draw(gs::booleans()) {
            &b"\r\n"[..]
        } else {
            b"\n"
        });
    }
    let cuts = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(8))
            .max_size(40),
    );
    let mut decoder = SseDecoder::new();
    let mut decoded = Vec::new();
    let mut pos = 0;
    for step in cuts {
        let next = (pos + step).min(bytes.len());
        decoded.extend(decoder.push(&bytes[pos..next]));
        pos = next;
    }
    decoded.extend(decoder.push(&bytes[pos..]));
    decoded.extend(decoder.finish());
    assert_eq!(decoded, events, "{:?}", String::from_utf8_lossy(&bytes));
}

/// The case found: a line ended by LF and then a blank line ended by
/// CRLF ended no event, and the next one ran into it.
#[test]
fn an_lf_line_then_a_crlf_blank_line_ends_an_event() {
    let mut decoder = SseDecoder::new();
    let decoded = decoder.push(b"data: one\n\r\ndata: two\n\n");
    assert_eq!(
        decoded,
        vec![
            SseEvent {
                event: None,
                data: "one".into(),
            },
            SseEvent {
                event: None,
                data: "two".into(),
            },
        ]
    );
}

#[hegel::test(test_cases = 200)]
fn oauth_callback_rejects_duplicate_params_and_mismatched_states(tc: TestCase) {
    use heiko_ai::oauth::{CallbackError, read_callback};

    let state = tc.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz0123456789-_")
            .min_size(1)
            .max_size(24),
    );
    let code = tc.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz0123456789-_/")
            .min_size(1)
            .max_size(24),
    );
    let extra = tc.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz0123456789")
            .min_size(1)
            .max_size(12),
    );
    let dup_key = tc.draw(gs::sampled_from(vec![
        "state",
        "code",
        "error",
        "error_description",
        "iss",
        "client_id",
        "scope",
    ]));

    let mut valid = url::form_urlencoded::Serializer::new(String::new());
    valid
        .append_pair("state", &state)
        .append_pair("code", &code);
    let valid_target = format!("/cb?{}", valid.finish());
    let ok = read_callback(&valid_target, "/cb", &state).unwrap();
    assert_eq!(ok.code, code);

    // Duplicating any recognized OAuth query parameter must be rejected.
    let mut dup = url::form_urlencoded::Serializer::new(String::new());
    dup.append_pair("state", &state).append_pair("code", &code);
    if dup_key != "state" && dup_key != "code" {
        dup.append_pair(dup_key, &extra);
    }
    dup.append_pair(dup_key, &extra);
    let dup_target = format!("/cb?{}", dup.finish());
    let err = read_callback(&dup_target, "/cb", &state).unwrap_err();
    if dup_key == "state" {
        assert_eq!(err, CallbackError::StateMismatch);
    } else {
        assert_eq!(err, CallbackError::DuplicateParameter(dup_key));
    }
}

#[tokio::test]
#[allow(
    clippy::disallowed_methods,
    reason = "integration test is a synchronous entry point (ADR 0028)"
)]
async fn openrouter_loopback_renders_unescaped_html_and_rejects_duplicate_code()
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    assert!(
        heiko_ai::openrouter::parse_callback(
            "http://127.0.0.1:8788/oauth2callback?code=a&code=b"
        )
        .is_err()
    );

    let loopback = heiko_ai::openrouter::Loopback::bind_port(0).await.unwrap();
    let port = loopback.port();

    let browser = tokio::spawn(async move {
        let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        sock.write_all(
            b"GET /oauth2callback?code=or_code_77 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        )
        .await
        .unwrap();
        let mut resp = String::new();
        sock.read_to_string(&mut resp).await.unwrap();
        resp
    });

    let code = loopback.wait_for_code().await.unwrap().unwrap();
    assert_eq!(code, "or_code_77");

    let html = browser.await.unwrap();
    assert!(html.starts_with("HTTP/1.1 200 OK"), "{html}");
    assert!(
        html.contains(
            "<p>OpenRouter is connected to heiko. You can close this tab.</p>"
        ),
        "{html}"
    );
    assert!(
        !html.contains("&lt;!doctype"),
        "HTML wrapper must not be double-escaped: {html}"
    );
}

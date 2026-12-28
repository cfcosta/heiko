//! Property tests (`hegel`) and deterministic unit tests for the shared
//! sans-IO SSE turn state machine (`heiko_ai::sse`) and OAuth sign-in state
//! machine (`heiko_ai::oauth::SignInMachine`).

mod framing;

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use hegel::{TestCase, generators as gs};
use heiko_ai::{
    event::{Accumulator, AssistantEvent},
    google::InteractionsParser,
    oauth::SignInMachine,
    openrouter::{SseResponsesParser, classify_http_error},
    refusal::Refusal,
    retry::Class,
    sse::{SseDecoder, SseEvent, SseFrame, SseParser, SseTurn},
};
use serde_json::json;

use crate::common::openrouter_sse_payload;

fn sample_openrouter_sse() -> Vec<u8> {
    openrouter_sse_payload("resp_1", &["hello"], true, 5, 2)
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
                "event_type": "step.delta",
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
    if matches!(mode, 2 | 5) {
        let live = events
            .iter()
            .filter_map(|e| match e {
                AssistantEvent::TextDelta { delta, .. } => Some(delta.as_str()),
                _ => None,
            })
            .collect::<String>();
        let (text, id) = if use_google {
            ("hi", "i1")
        } else {
            ("hello", "resp_1")
        };
        let message = acc.finish().unwrap();
        assert_eq!(live, text);
        assert_eq!(message.text(), text);
        assert_eq!(message.response_id.as_deref(), Some(id));
        assert!(matches!(events.last(), Some(AssistantEvent::Done { .. })));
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
            id: None,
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
                id: None,
            },
            SseEvent {
                event: None,
                data: "two".into(),
                id: None,
            },
        ]
    );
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

/// The same finishing rule must hold for both providers on EOF and reset.
/// A complete JSON value by itself is not a delivered event.
#[test]
fn inference_commits_only_delimited_terminals() {
    for (google, terminal) in [
        (
            true,
            json!({"event_type":"interaction.completed","interaction":{"status":"completed"}}),
        ),
        (
            false,
            json!({"type":"response.completed","response":{"status":"completed"}}),
        ),
    ] {
        for line_end in ["\n", "\r", "\r\n"] {
            for prefix in ["", "\u{feff}"] {
                let raw =
                    format!("{prefix}data: {terminal}{line_end}{line_end}");
                // The last LF of CRLF is optional after an already-dispatched CR.
                let end = raw.len() - usize::from(line_end == "\r\n");
                for cut in 0..=raw.len() {
                    for reset in [false, true] {
                        let mut parser: Box<dyn SseParser> = if google {
                            Box::new(InteractionsParser::new("m", 0))
                        } else {
                            Box::new(SseResponsesParser::new("m", 0))
                        };
                        let mut events = Vec::new();
                        for byte in raw.as_bytes()[..cut].chunks(1) {
                            events.extend(parser.push(byte));
                        }
                        events.extend(if reset {
                            parser.finish_with_error("reset")
                        } else {
                            parser.finish()
                        });
                        assert!(matches!(
                            &events[..],
                            [
                                AssistantEvent::Start { .. },
                                AssistantEvent::Done { .. }
                                    | AssistantEvent::Error { .. }
                            ]
                        ));
                        assert_eq!(
                            matches!(events[1], AssistantEvent::Done { .. }),
                            cut >= end,
                            "google={google} cut={cut} reset={reset} line end={line_end:?}"
                        );
                        assert!(parser.finish().is_empty());
                    }
                }
            }
        }
    }
}

#[test]
fn corrupt_sse_data_cannot_be_hidden_by_a_later_success() {
    for corrupt in [
        b"data: {bad}\n\n".as_slice(),
        b"data: {\"type\":\"\xff\"}\n\n",
        b"data: null\n\n",
    ] {
        for (mut parser, success) in [
            (
                Box::new(InteractionsParser::new("m", 0)) as Box<dyn SseParser>,
                sample_google_sse(),
            ),
            (
                Box::new(SseResponsesParser::new("m", 0)),
                sample_openrouter_sse(),
            ),
        ] {
            let events = parser.push(&[corrupt, &success].concat());
            assert!(matches!(
                &events[..],
                [
                    AssistantEvent::Start { .. },
                    AssistantEvent::Error {
                        class: Class::Fatal,
                        ..
                    }
                ]
            ));
        }
    }
}

#[test]
fn oversized_lines_never_publish_a_partial_event() {
    let mut decoder = SseDecoder::with_limit(None, 8);
    let mut frames =
        decoder.push_frames(b"data: x\ndata: far too long\n\ndata: y\n\n");
    assert_eq!(frames.len(), 2);
    assert_eq!(frames.remove(0), SseFrame::TooLarge);
    assert!(matches!(&frames[0], SseFrame::Event(ev) if ev.data=="y"));
    decoder.push_frames(b"data: x\ndata: much longer");
    assert_eq!(decoder.finish(), None);
}

#[test]
fn every_split_preserves_ids_retries_empty_fields_and_overflow_recovery() {
    // Include a codepoint split inside the BOM and inside a field value,
    // and a CR/LF split across an empty chunk. A single oversized line
    // and many small data lines must each produce exactly one rejection.
    let wire = concat!(
        "\u{feff}id: α\rretry: 42\r\nevent: pong\n: comment\r",
        "data:\ndata: café\rdata\r\r\n",
        "id: bad\0value\nretry: -1\ndata: abcdefghijkl\n\n",
        "data: abcdefghi\ndata: ghijklm\n\n",
        "data: 1234567890\r\r",
        "id:\ndata: 🍵\n\ndata: tail",
    )
    .as_bytes();
    let event = |event: Option<&str>, data: &str, id: &str| {
        SseFrame::Event(SseEvent {
            event: event.map(str::to_owned),
            data: data.to_owned(),
            id: Some(id.to_owned()),
        })
    };
    let expected = [
        event(Some("pong"), "\ncafé\n", "α"),
        SseFrame::TooLarge,
        SseFrame::TooLarge,
        event(None, "1234567890", "α"),
        event(None, "🍵", ""),
    ];
    for cut in 0..=wire.len() {
        let mut decoder = SseDecoder::with_limit(Some("seed".into()), 16);
        let frames = [&wire[..cut], &[], &wire[cut..]]
            .into_iter()
            .flat_map(|slice| decoder.push_frames(slice))
            .collect::<Vec<_>>();
        assert_eq!(frames, expected, "cut {cut}");
        assert_eq!(decoder.last_id(), Some(""));
        assert_eq!(decoder.retry(), Some(std::time::Duration::from_millis(42)));
        assert_eq!(
            decoder.finish().map(SseFrame::Event),
            Some(event(None, "tail", ""))
        );
        assert!(decoder.finish().is_none());
    }
}

/// A failed POST and an in-band failure can both carry a final bill.
/// An empty nested placeholder cannot hide the top-level counters.
#[test]
fn the_same_usage_survives_every_terminal_path() {
    fn check<P: SseParser>(
        parser: impl Fn() -> P,
        envelope: &str,
        failure: serde_json::Value,
        report: serde_json::Value,
    ) {
        for nested in [false, true] {
            let mut event = failure.clone();
            event[envelope]["usage"] =
                if nested { report.clone() } else { json!({}) };
            event["usage"] = if nested { json!({}) } else { report.clone() };
            for mode in ["http", "event", "read error", "eof"] {
                let mut turn = SseTurn::new("m", 0, parser(), |_, _| {
                    (Class::Retryable, "busy".into(), None)
                });
                let mut events = Vec::new();
                match mode {
                    "http" => events.extend(
                        turn.http_error(429, None, &event.to_string()).0,
                    ),
                    "event" => events.extend(
                        turn.chunk(format!("data: {event}\n\n").as_bytes()),
                    ),
                    _ => {
                        let mut frame = event.clone();
                        frame["type"] = json!("progress");
                        frame.as_object_mut().unwrap().remove("error");
                        events.extend(
                            turn.chunk(format!("data: {frame}\n\n").as_bytes()),
                        );
                        let placeholder = json!({"type":"progress","usage":{}});
                        events.extend(turn.chunk(
                            format!("data: {placeholder}\n\n").as_bytes(),
                        ));
                        events.extend(if mode == "eof" {
                            turn.eof()
                        } else {
                            turn.transport_error("reset")
                        });
                    }
                }
                assert!(turn.is_finished());
                assert!(turn.chunk(b"data: {}\n\n").is_empty());
                assert!(turn.eof().is_empty());
                assert!(turn.transport_error("late").is_empty());
                assert!(turn.http_error(429, None, "busy").0.is_empty());
                let [
                    AssistantEvent::Start { .. },
                    AssistantEvent::Error { class, usage, .. },
                ] = events.as_slice()
                else {
                    panic!("{envelope} {mode} {nested}: {events:?}");
                };
                assert_eq!(*class, Class::Fatal);
                assert_eq!(
                    (usage.input, usage.output),
                    (11, 7),
                    "{envelope} {mode} {nested}"
                );
            }
        }
    }
    let error = json!({"type":"error","error":{"code":"rate_limit_exceeded","message":"busy"}});
    check(
        || SseResponsesParser::new("m", 0),
        "response",
        error.clone(),
        json!({"input_tokens":11,"output_tokens":7}),
    );
    check(
        || InteractionsParser::new("m", 0),
        "interaction",
        error,
        json!({"total_input_tokens":11,"total_output_tokens":7}),
    );
}

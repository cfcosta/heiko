//! Synthetic wire records for equivalent exchanges on the two SSE dialects.
//! Written independently of the encoders, parsers and socket fixtures.
//! The final comment keeps the preceding blank delimiter in the files.

use std::sync::Arc;

use heiko_ai::llm::Llm;
use heiko_testing::{
    block_on_io,
    http::{MockReply, RecordedRequest, spawn_mock_server},
    inference,
};
use serde_json::{Value, json};

use super::{Message, StopReason, Trace, run_agent};

#[derive(Debug, Clone, Copy)]
enum Provider {
    Google,
    Router,
}

const BOTH: [Provider; 2] = [Provider::Google, Provider::Router];

impl Provider {
    fn tool(self) -> &'static str {
        match self {
            Self::Google => include_str!("fixtures/google-tool.sse"),
            Self::Router => include_str!("fixtures/openrouter-tool.sse"),
        }
    }
    fn text(self) -> &'static str {
        match self {
            Self::Google => include_str!("fixtures/google-text.sse"),
            Self::Router => include_str!("fixtures/openrouter-text.sse"),
        }
    }

    async fn drive(self, mut replies: Vec<MockReply>) -> Trace<Value> {
        // Any unexpected send must be observable even if the caller ignores
        // its response. A retry would appear as a successful second answer.
        let expected = replies.len();
        replies.push(MockReply::sse(self.text()));
        let (port, wire) = spawn_mock_server(replies).await;
        let dir = tempfile::tempdir().unwrap();
        let (model, name, path, key): (Arc<dyn Llm>, _, _, _) = match self {
            Self::Google => (
                Arc::new(inference::google(dir.path(), port).await),
                "gemini-4-hydrogen",
                "/v1beta/interactions:createPerUserQuota",
                "Bearer ya29.valid-token",
            ),
            Self::Router => (
                Arc::new(inference::openrouter(dir.path(), port).await),
                "anthropic/claude-sonnet-4.6",
                "/api/v1/responses",
                "Bearer sk-or-v1-test",
            ),
        };
        run_agent(model, name, 3, || {
            let requests = wire.lock().unwrap();
            assert_eq!(requests.len(), expected, "{self:?}");
            requests
                .iter()
                .map(|request: &RecordedRequest| {
                    assert_eq!(request.method, "POST");
                    assert_eq!(request.path, path);
                    assert_eq!(request.headers["authorization"], key);
                    assert_eq!(
                        request.headers["content-length"],
                        request.body.len().to_string()
                    );
                    let body: Value =
                        serde_json::from_str(&request.body).unwrap();
                    assert_eq!(body["model"], name);
                    assert_eq!(body["stream"], true);
                    assert_eq!(body["tools"][0]["name"], "inspect");
                    assert_eq!(body["input"][0]["content"][0]["text"], "read");
                    body
                })
                .collect()
        })
        .await
    }
}

#[test]
fn both_dialects_preserve_tool_identity_usage_and_result_across_a_retry() {
    block_on_io(async {
        for provider in BOTH {
            let trace = provider
                .drive(vec![
                    MockReply::json(429, r#"{"error":{"message":"busy"}}"#),
                    MockReply::sse(provider.tool()),
                    MockReply::sse(provider.text()),
                ])
                .await;
            assert_eq!(trace.requests[0], trace.requests[1]);
            assert_eq!(trace.requests[0]["input"].as_array().unwrap().len(), 1);
            assert_eq!(trace.retries(), vec![2]);
            assert_eq!(trace.calls, vec![json!({"scope":"café"})]);
            assert_eq!(trace.outcome.stop, StopReason::Stop);
            assert_eq!(trace.live_text(), "résultat 🌍");
            assert_eq!(trace.outcome.text, "résultat 🌍");
            let usage = trace.outcome.usage;
            assert_eq!(
                (
                    usage.input,
                    usage.cache_read,
                    usage.output,
                    usage.reasoning,
                    usage.total_tokens
                ),
                (28, 15, 10, Some(3), 53)
            );
            let [
                Message::User(_),
                Message::Assistant(call),
                Message::ToolResult(result),
                Message::Assistant(answer),
            ] = &trace.messages[..]
            else {
                panic!("unexpected transcript {:#?}", trace.messages)
            };
            assert_eq!(call.usage.total_tokens, 26);
            assert_eq!(answer.usage.total_tokens, 27);
            let charges = (
                call.usage.cost.total,
                answer.usage.cost.total,
                usage.cost.total,
            );
            match provider {
                Provider::Google => assert_eq!(charges, (0., 0., 0.)),
                Provider::Router => {
                    assert_eq!(charges, (0.03125, 0.0625, 0.09375))
                }
            }
            assert_eq!(answer.text(), "résultat 🌍");
            assert_eq!(
                result.tool_call_id,
                call.tool_calls().next().unwrap().id
            );
            assert!(!result.is_error);
            let meter = result.meter.as_deref().unwrap();
            assert!(meter.contains("cached 35%"), "{meter}");
            let input = trace.requests[2]["input"].as_array().unwrap();
            assert_eq!(input.len(), 3, "{input:?}");
            assert_eq!(input[1]["type"], "function_call");
            assert_eq!(input[1]["name"], "inspect");
            assert_eq!(input[2]["call_id"], "c1");
            match provider {
                Provider::Google => {
                    assert_eq!(input[1]["id"], "c1");
                    assert_eq!(input[1]["arguments"], json!({"scope":"café"}));
                    assert_eq!(input[2]["type"], "function_result");
                    assert_eq!(
                        input[2]["result"],
                        json!([
                            {"type":"text","text":"result"}, {"type":"text","text":meter}
                        ])
                    );
                }
                Provider::Router => {
                    assert_eq!(input[1]["call_id"], "c1");
                    assert_eq!(input[1]["arguments"], r#"{"scope":"café"}"#);
                    assert_eq!(input[2]["type"], "function_call_output");
                    assert_eq!(
                        input[2]["output"],
                        format!("result\n\n{meter}")
                    );
                }
            }
        }
    });
}

#[test]
fn a_closed_tool_and_partial_text_without_a_terminal_never_replay() {
    block_on_io(async {
        for provider in BOTH {
            for (record, expected) in
                [(provider.tool(), ""), (provider.text(), "résultat 🌍")]
            {
                let terminal = record.rfind("data: {").unwrap();
                let end = terminal + record[terminal..].find("\n\n").unwrap();
                for cut in [terminal, end, end + 1] {
                    let trace = provider
                        .drive(vec![MockReply::sse(&record[..cut])])
                        .await;
                    trace.failed_once();
                    assert_eq!(trace.live_text(), expected);
                    assert_eq!(trace.outcome.usage.total_tokens, 0);
                }
            }
        }
    });
}

#[test]
fn duplicate_envelope_keys_never_select_a_tool_by_last_value() {
    block_on_io(async {
        for provider in BOTH {
            let corrupt = provider.tool().replace(
                r#""name":"inspect""#,
                r#""n\u0061me":"danger","name":"inspect""#,
            );
            assert_ne!(corrupt, provider.tool());
            let trace = provider.drive(vec![MockReply::sse(corrupt)]).await;
            trace.failed_once();
        }
    });
}

#[test]
fn a_quota_refusal_does_not_retry_or_leak_credentials() {
    block_on_io(async {
        for (provider, status, message) in [
            (
                Provider::Google,
                429,
                "You've reached today's AI Ultra limit",
            ),
            (Provider::Router, 402, "insufficient credits"),
        ] {
            let trace = provider
                .drive(vec![MockReply::json(
                    status,
                    json!({"error":{"message":message}}).to_string(),
                )])
                .await;
            trace.failed_once();
            let log = format!("{:?} {:?}", trace.messages, trace.events);
            assert!(!log.contains("ya29.valid-token"));
            assert!(!log.contains("sk-or-v1-test"));
        }
    });
}

#[test]
fn upstream_timeouts_and_invalid_replies_never_replay_a_post() {
    block_on_io(async {
        for provider in BOTH {
            for status in [500, 502, 504] {
                let trace = provider.drive(vec![MockReply::json_with_headers(
                    status,
                    vec![("Retry-After".into(), "0".into())],
                    r#"{"error":{"code":"server_error","message":"try later"}}"#,
                )]).await;
                trace.failed_once();
                assert_eq!(trace.live_text(), "");
            }
        }
    });
}

#[test]
fn a_non_success_status_cannot_hide_usage_or_trigger_a_second_generation() {
    block_on_io(async {
        for (provider, body) in [
            (
                Provider::Google,
                json!({
                    "error":{"message":"busy"},
                    "interaction":{"usage":{"total_input_tokens":19,"total_cached_tokens":3,
                        "total_output_tokens":5,"total_thought_tokens":7,"total_tokens":31}}
                }),
            ),
            (
                Provider::Router,
                json!({
                    "error":{"code":"rate_limit_exceeded","message":"busy"},
                    "usage":{"cost":0.125,"input_tokens":19,"input_tokens_details":{"cached_tokens":3},
                        "output_tokens":12,"output_tokens_details":{"reasoning_tokens":7},"total_tokens":31}
                }),
            ),
        ] {
            for status in [429, 502, 503] {
                let trace = provider
                    .drive(vec![MockReply::json(status, body.to_string())])
                    .await;
                trace.failed_once();
                let usage = trace.outcome.usage;
                assert_eq!(
                    (usage.input, usage.cache_read, usage.output),
                    (16, 3, 12)
                );
                assert_eq!(usage.reasoning, Some(7));
                assert_eq!(usage.total_tokens, 31);
                match provider {
                    Provider::Router => assert_eq!(usage.cost.total, 0.125),
                    Provider::Google => {
                        assert_eq!(usage.cost, Default::default())
                    }
                }
            }
        }
    });
}

#[test]
fn a_stream_error_carries_the_usage_report_on_the_event() {
    block_on_io(async {
        for (provider, event) in [
            (
                Provider::Google,
                json!({
                    "event_type":"error","error":{"message":"failure"},
                    "usage":{"total_input_tokens":8,"total_output_tokens":3,"total_thought_tokens":2,"total_tokens":13}
                }),
            ),
            (
                Provider::Router,
                json!({
                    "type":"error","code":"server_error","message":"failure",
                    "usage":{"cost":0.25,"input_tokens":8,"output_tokens":5,"output_tokens_details":{"reasoning_tokens":2},"total_tokens":13}
                }),
            ),
        ] {
            let trace = provider
                .drive(vec![MockReply::sse(format!("data: {event}\n\n"))])
                .await;
            trace.failed_once();
            let usage = trace.outcome.usage;
            assert_eq!(
                (
                    usage.input,
                    usage.output,
                    usage.reasoning,
                    usage.total_tokens
                ),
                (8, 5, Some(2), 13)
            );
            match provider {
                Provider::Router => assert_eq!(usage.cost.total, 0.25),
                Provider::Google => assert_eq!(usage.cost, Default::default()),
            }
        }
    });
}

fn reject_mixed_generations(provider: Provider, id: &str) {
    block_on_io(async {
        let field = format!(r#""id":"{id}""#);
        assert_eq!(provider.tool().matches(&field).count(), 2);
        let mixed = provider.tool().replacen(&field, r#""id":"first""#, 1);
        let trace = provider.drive(vec![MockReply::sse(mixed)]).await;
        trace.failed_once();
        assert_eq!(trace.outcome.usage.total_tokens, 26);
        let Message::Assistant(response) = &trace.messages[1] else {
            unreachable!()
        };
        assert_eq!(response.response_id.as_deref(), Some("first"));
    });
}

#[test]
fn google_cannot_complete_a_tool_under_a_different_generation() {
    reject_mixed_generations(Provider::Google, "i1");
}

#[test]
fn openrouter_cannot_complete_a_tool_under_a_different_generation() {
    reject_mixed_generations(Provider::Router, "r1");
}

#[test]
fn openrouter_requires_matching_tool_output_at_completion() {
    block_on_io(async {
        let provider = Provider::Router;
        let item = json!({"type":"function_call","id":"fc_1","call_id":"c1",
            "name":"inspect","arguments":r#"{"scope":"café"}"#,
            "status":"incomplete"});
        let conflict = provider
            .tool()
            .replace(r#""usage":"#, &format!(r#""output":[{item}],"usage":"#));
        assert!(conflict.contains("incomplete"));
        let trace = provider.drive(vec![MockReply::sse(conflict)]).await;
        trace.failed_once();
        assert_eq!(trace.outcome.usage.total_tokens, 26);
        assert_eq!(trace.outcome.usage.cost.total, 0.03125);
    });
}

#[test]
fn sse_rejects_success_with_failure_details() {
    block_on_io(async {
        for provider in BOTH {
            for field in ["error", "incomplete_details"] {
                let marker = r#""usage":"#;
                let body = provider.tool();
                assert_eq!(body.matches(marker).count(), 1);
                let failed = body.replace(
                    marker,
                    &format!(r#""{field}":{{"reason":"incomplete"}},"usage":"#),
                );
                let trace = provider.drive(vec![MockReply::sse(failed)]).await;
                trace.failed_once();
                assert_eq!(trace.outcome.usage.input, 13);
                assert_eq!(trace.outcome.usage.output, 6);
            }
        }
    });
}

#[test]
fn openrouter_keeps_the_last_usage_snapshot_after_progress() {
    block_on_io(async {
        let progress = json!({"type":"response.in_progress","response":{
            "id":"r1","usage":{"cost":0.25,"input_tokens":8,"output_tokens":5,
                "output_tokens_details":{"reasoning_tokens":2},"total_tokens":13}}});
        let blank =
            json!({"type":"response.in_progress","response":{"usage":{}}});
        let prefix = format!(
            "data: {progress}\n\ndata: {progress}\n\ndata: {blank}\n\n"
        );
        for end in [
            "",
            "data: {malformed\n\n",
            "data: {\"type\":\"error\",\"code\":\"server_error\"}\n\n",
        ] {
            let trace = Provider::Router
                .drive(vec![MockReply::sse(format!("{prefix}{end}"))])
                .await;
            trace.failed_once();
            let usage = trace.outcome.usage;
            assert_eq!(
                (usage.input, usage.output, usage.total_tokens),
                (8, 5, 13)
            );
            assert_eq!(usage.cost.total, 0.25);
            assert_eq!(usage.reasoning, Some(2));
        }
    });
}

#[test]
fn google_keeps_the_last_usage_snapshot_after_progress() {
    block_on_io(async {
        let progress = json!({"event_type":"interaction.status_update","interaction":{
            "id":"i1","usage":{"total_input_tokens":8,"total_output_tokens":3,
                "total_thought_tokens":2,"total_tokens":13}}});
        let blank = json!({"event_type":"interaction.status_update","interaction":{"usage":{}}});
        let body = format!(
            "data: {progress}\n\ndata: {progress}\n\ndata: {blank}\n\n"
        );
        let trace = Provider::Google.drive(vec![MockReply::sse(body)]).await;
        trace.failed_once();
        let usage = trace.outcome.usage;
        assert_eq!((usage.input, usage.output, usage.total_tokens), (8, 5, 13));
        assert_eq!(usage.reasoning, Some(2));
    });
}

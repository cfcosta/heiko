//! Real provider frames through HTTP, WebSockets, agent, tool boundary and
//! SQLite. Expected counts are independent of the client's retry counters.

mod sse;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use heiko_agent::{
    agent::{Agent, Outcome},
    event::{RunEvent, StopReason},
    tool::ToolOutput,
};
use heiko_ai::{
    client::OpenAi,
    llm::Llm,
    message::{Message, StopReason as MessageStop},
    retry::RetryPolicy,
};
use heiko_testing::{
    block_on_io,
    fake_openai::{FakeOpenAi, Received, Reply},
};
use serde_json::{Value, json};

use crate::common::{
    FnTool,
    assert_grammar,
    assert_results_follow_calls,
    drain_run,
    memory_store,
    stored,
};

struct Trace<Request = Received> {
    requests: Vec<Request>,
    calls: Vec<Value>,
    messages: Vec<Message>,
    events: Vec<RunEvent>,
    outcome: Outcome,
}

impl<Request> Trace<Request> {
    fn live_text(&self) -> String {
        self.events
            .iter()
            .filter_map(|event| match event {
                RunEvent::TextDelta { delta, .. } => Some(delta.as_str()),
                _ => None,
            })
            .collect()
    }

    fn retries(&self) -> Vec<u32> {
        self.events
            .iter()
            .filter_map(|event| match event {
                RunEvent::Retry { attempt, .. } => Some(*attempt),
                _ => None,
            })
            .collect()
    }

    fn failed_once(&self) {
        assert_eq!(self.requests.len(), 1);
        assert_eq!(self.messages.len(), 2, "{:?}", self.messages);
        assert!(
            matches!(self.outcome.stop, StopReason::Error(_)),
            "{:?}",
            self.outcome
        );
        assert!(self.retries().is_empty());
        assert!(self.calls.is_empty());
        assert!(!self.events.iter().any(|e| matches!(
            e,
            RunEvent::ToolStart { .. } | RunEvent::ToolEnd { .. }
        )));
        let Message::Assistant(message) = &self.messages[1] else {
            panic!("missing assistant")
        };
        assert_eq!(message.stop_reason, MessageStop::Error);
        assert_eq!(message.usage, self.outcome.usage);
        assert_eq!(self.live_text(), message.text());
        assert!(self.events.iter().any(|event| matches!(event, RunEvent::TurnEnd {usage, ..} if *usage==message.usage)));
    }
}

async fn drive(replies: Vec<Reply>, cap: u32) -> Trace {
    let fake = FakeOpenAi::new(replies);
    let trace = fake
        .with_local(|connector| {
            run_agent(
                OpenAi::with_connector(connector, Default::default()),
                "gpt-5.5",
                cap,
                || fake.received(),
            )
        })
        .await;
    assert!(fake.violations().is_empty());
    trace
}

async fn run_agent<R>(
    model: impl Llm,
    name: &str,
    cap: u32,
    requests: impl FnOnce() -> Vec<R>,
) -> Trace<R> {
    let store = memory_store().await;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let spy = calls.clone();
    let tool = FnTool::sync(
        "inspect",
        json!({
            "type":"object","properties":{"scope":{"type":"string"}},"additionalProperties":false
        }),
        move |args, _| {
            spy.lock().unwrap().push(args);
            Ok(ToolOutput::text("result"))
        },
    );
    let agent = Agent::new(model).model(name).tool(tool).retry(RetryPolicy {
        base: Duration::ZERO,
        max_delay: Duration::ZERO,
        max_attempts: cap,
    });
    let run = drain_run(agent.start("read", &store));
    let (events, outcome) = tokio::time::timeout(Duration::from_secs(15), run)
        .await
        .expect("loopback stalled");
    assert_grammar(&events);
    let messages = stored(&store, &outcome.run.0).await;
    assert_results_follow_calls(&messages);
    let row = store.run(&outcome.run.0).await.unwrap().unwrap();
    let usage = &outcome.usage;
    assert_eq!(
        row.input_tokens,
        (usage.input + usage.cache_read + usage.cache_write) as i64
    );
    assert_eq!(row.output_tokens, usage.output as i64);
    assert_eq!(row.cost_usd, usage.cost.total);
    assert_eq!(
        row.turns as usize,
        events
            .iter()
            .filter(|e| matches!(e, RunEvent::TurnEnd { .. }))
            .count()
    );
    assert!(
        matches!(events.last(),Some(RunEvent::RunEnd{cost,stop,..}) if *cost == row.cost_usd && *stop==outcome.stop)
    );
    let calls = calls.lock().unwrap().clone();
    Trace {
        requests: requests(),
        calls,
        messages,
        events,
        outcome,
    }
}

fn envelope(frames: Vec<Value>) -> Reply {
    Reply::Respond {
        frames,
        response_id: "r".into(),
        output_items: vec![],
    }
}

fn partial() -> Vec<Value> {
    vec![
        json!({"type":"response.created","response":{"id":"r"}}),
        json!({"type":"response.output_item.added","output_index":0,"item":{
            "type":"message","id":"m","role":"assistant","content":[]
        }}),
        json!({"type":"response.output_text.delta","output_index":0,"delta":"café 🌍"}),
    ]
}

fn unexpected() -> Reply {
    Reply::text("unexpected", "duplicate")
}

#[test]
fn billed_failure_after_text_stays_one_generation_across_all_layers() {
    block_on_io(async {
        let mut frames = partial();
        frames.push(json!({"type":"response.failed", "response":{
            "id":"r", "error":{"code":"server_error","message":"overloaded"},
            "usage":{"input_tokens":100,"output_tokens":7,"total_tokens":107,
                "input_tokens_details":{"cached_tokens":20},
                "output_tokens_details":{"reasoning_tokens":2}}
        }}));
        let trace = drive(vec![envelope(frames), unexpected()], 3).await;
        trace.failed_once();
        assert_eq!(trace.live_text(), "café 🌍");
        let usage = trace.outcome.usage;
        assert_eq!((usage.input, usage.output, usage.cache_read), (80, 7, 20));
        assert_eq!(usage.reasoning, Some(2));
        assert_eq!(usage.total_tokens, 107);
        // The fixed model's standard prices per million tokens.
        let expected = (80.0 * 5.0 + 20.0 * 0.5 + 7.0 * 30.0) / 1_000_000.0;
        assert!((usage.cost.total - expected).abs() < 1e-12, "{usage:?}");
    });
}

#[test]
fn every_cut_before_completion_preserves_only_the_visible_prefix() {
    block_on_io(async {
        for after in 0..=3 {
            let trace = drive(
                vec![
                    Reply::DropAfter {
                        frames: partial(),
                        after,
                    },
                    unexpected(),
                ],
                3,
            )
            .await;
            trace.failed_once();
            assert_eq!(
                trace.live_text(),
                if after == 3 { "café 🌍" } else { "" }
            );
            assert_eq!(trace.outcome.usage.total_tokens, 0);
        }
    });
}

#[test]
fn a_socket_recovery_and_a_runner_retry_share_the_exact_send_limit() {
    block_on_io(async {
        for cap in [1, 2, 3] {
            let trace = drive(
                vec![
                    Reply::Error {
                        code: "websocket_connection_limit_reached".into(),
                    },
                    Reply::Error {
                        code: "server_error".into(),
                    },
                    Reply::text("ok", "finished"),
                    unexpected(),
                ],
                cap,
            )
            .await;
            assert_eq!(trace.requests.len(), cap as usize);
            assert!(trace.requests.iter().all(
                |req| req.rebuilt_input == trace.requests[0].rebuilt_input
            ));
            assert_eq!(trace.messages.len(), 2);
            if cap == 3 {
                assert_eq!(trace.retries(), vec![3]);
                assert_eq!(trace.live_text(), "finished");
                assert_eq!(trace.outcome.stop, StopReason::Stop);
            } else {
                assert!(trace.retries().is_empty());
                assert!(matches!(trace.outcome.stop, StopReason::Error(_)));
            }
        }
    });
}

fn call_frames(arguments: Value) -> Vec<Value> {
    vec![
        json!({"type":"response.created","response":{"id":"r"}}),
        json!({"type":"response.output_item.added","output_index":0,"item":{
            "type":"function_call","id":"fc_1","call_id":"c","name":"inspect","arguments":""
        }}),
        json!({"type":"response.function_call_arguments.delta","output_index":0,"delta":"{"}),
        json!({"type":"response.function_call_arguments.delta","output_index":0,"delta":"}"}),
        json!({"type":"response.output_item.done","output_index":0,"item":{
            "type":"function_call","id":"fc_1","call_id":"c","name":"inspect","arguments":arguments
        }}),
        json!({"type":"response.completed","response":{"id":"r","status":"completed",
            "usage":{"input_tokens":4,"output_tokens":3,"total_tokens":7}
        }}),
    ]
}

#[test]
fn a_tool_needs_a_closed_item_and_a_successful_response() {
    block_on_io(async {
        for after in 2..=5 {
            let trace = drive(
                vec![
                    Reply::DropAfter {
                        frames: call_frames(json!("{}")),
                        after,
                    },
                    unexpected(),
                ],
                3,
            )
            .await;
            trace.failed_once();
        }
        for status in ["missing", "open", "failed", "interrupted"] {
            let mut frames = call_frames(json!("{}"));
            match status {
                "missing" => {
                    frames[5]["response"]
                        .as_object_mut()
                        .unwrap()
                        .remove("status");
                }
                "open" => {
                    frames.remove(4);
                }
                "failed" => {
                    frames[5]["type"] = json!("response.failed");
                    frames[5]["response"]["error"] =
                        json!({"code":"server_error"});
                }
                "interrupted" => {
                    frames[5]["type"] = json!("response.incomplete");
                    frames[5]["response"]["status"] = json!("incomplete");
                    frames[5]["response"]["incomplete_details"] =
                        json!({"reason":"interrupted"});
                }
                _ => unreachable!(),
            }
            let trace = drive(vec![envelope(frames), unexpected()], 3).await;
            trace.failed_once();
            assert_eq!(trace.outcome.usage.output, 3);
        }
    });
}

#[test]
fn explicit_empty_arguments_execute_once_and_malformed_fields_never_execute() {
    block_on_io(async {
        for args in [
            json!("{}"),
            json!("{"),
            json!(null),
            json!([]),
            json!("null"),
            json!(r#"{"scope":"a\q"}"#),
            json!("{\"scope\":\"a\nb\"}"),
            json!(r#"{"scope":"a","\u0073cope":"b"}"#),
            json!({}),
        ] {
            let valid = args == "{}";
            let frames = call_frames(args.clone());
            let reply = Reply::Respond {
                frames,
                response_id: "r".into(),
                output_items: vec![
                    json!({"type":"function_call","id":"fc_1","call_id":"c","name":"inspect","arguments":"{}"}),
                ],
            };
            let trace = drive(
                vec![reply, Reply::text("result", "done"), unexpected()],
                3,
            )
            .await;
            assert_eq!(trace.requests.len(), 2, "{args}");
            assert_eq!(trace.outcome.stop, StopReason::Stop, "{args}");
            assert_eq!(trace.outcome.text, "done");
            assert!(trace.retries().is_empty());
            assert_eq!(trace.outcome.usage.output, 4);
            assert_eq!(trace.live_text(), "done");
            let live_arguments: String = trace
                .events
                .iter()
                .filter_map(|event| match event {
                    RunEvent::ToolCallDelta { json_fragment, .. } => {
                        Some(json_fragment.as_str())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(live_arguments, "{}");
            assert_eq!(trace.messages.len(), 4);
            let Message::Assistant(call) = &trace.messages[1] else {
                panic!("missing tool call")
            };
            let Message::ToolResult(result) = &trace.messages[2] else {
                panic!("missing result")
            };
            assert_eq!(
                call.tool_calls().next().unwrap().arguments_error.is_none(),
                valid,
                "{args}"
            );
            assert_eq!(result.is_error, !valid, "{args}");
            assert_eq!(
                trace.calls,
                if valid { vec![json!({})] } else { vec![] },
                "{args}"
            );
            let input = trace.requests[1].rebuilt_input.as_ref().unwrap();
            assert_eq!(
                input
                    .iter()
                    .filter(|item| item["type"] == "function_call_output"
                        && item["call_id"] == "c")
                    .count(),
                1
            );
        }
    });
}

#[test]
fn two_inconsistent_tool_envelopes_cannot_dispatch_one_or_two_actions() {
    block_on_io(async {
        for (field, value) in [
            ("name", json!("another")),
            ("call_id", json!("other")),
            ("id", json!("fc_2")),
            ("status", json!("incomplete")),
            ("name", Value::Null),
            ("call_id", Value::Null),
        ] {
            let mut frames = call_frames(json!("{}"));
            frames[4]["item"][field] = value.clone();
            let trace = drive(vec![envelope(frames), unexpected()], 3).await;
            assert!(
                trace.calls.is_empty(),
                "{field}={value} caused {:?}",
                trace.calls
            );
            trace.failed_once();
        }
        for key in ["call_id", "id", "output_index"] {
            let mut frames = call_frames(json!("{}"));
            let mut duplicate = frames[4].clone();
            duplicate["output_index"] =
                json!(if key == "output_index" { 0 } else { 1 });
            if key != "call_id" {
                duplicate["item"]["call_id"] = json!("other");
            }
            if key != "id" {
                duplicate["item"]["id"] = json!("fc_2");
            }
            frames.insert(5, duplicate);
            let trace = drive(vec![envelope(frames), unexpected()], 3).await;
            assert!(
                trace.calls.is_empty(),
                "{key} reused, ran {:?}",
                trace.calls
            );
            trace.failed_once();
        }
    });
}

#[test]
fn websocket_cannot_complete_a_tool_under_a_different_generation() {
    block_on_io(async {
        let mut frames = call_frames(json!("{}"));
        frames[0]["response"]["id"] = json!("first");
        let trace = drive(vec![envelope(frames), unexpected()], 3).await;
        assert!(
            trace.calls.is_empty(),
            "tool ran for a different generation"
        );
        trace.failed_once();
        assert_eq!(trace.outcome.usage.total_tokens, 7);
        let Message::Assistant(response) = &trace.messages[1] else {
            unreachable!()
        };
        assert_eq!(response.response_id.as_deref(), Some("first"));
    });
}

#[test]
fn websocket_requires_matching_tool_output_at_completion() {
    block_on_io(async {
        for (field, value) in [
            ("status", json!("incomplete")),
            ("arguments", json!(r#"{"scope":"different"}"#)),
            ("call_id", json!("other")),
            ("name", json!("other")),
            ("id", json!("fc_other")),
        ] {
            let mut frames = call_frames(json!("{}"));
            let mut echo = frames[4]["item"].clone();
            echo[field] = value;
            frames[5]["response"]["output"] = json!([echo]);
            let trace = drive(vec![envelope(frames), unexpected()], 3).await;
            assert!(trace.calls.is_empty(), "{field} changed, tool ran");
            trace.failed_once();
            assert_eq!(trace.outcome.usage.total_tokens, 7);
        }
    });
}

#[test]
fn websocket_rejects_success_with_failure_details() {
    block_on_io(async {
        for field in ["error", "incomplete_details"] {
            let mut frames = call_frames(json!("{}"));
            if field == "error" {
                frames[5][field] = json!({"reason":"incomplete"});
            } else {
                frames[5]["response"][field] = json!({"reason":"incomplete"});
            }
            let trace = drive(vec![envelope(frames), unexpected()], 3).await;
            assert!(trace.calls.is_empty(), "{field} allowed a tool call");
            trace.failed_once();
            assert_eq!(trace.outcome.usage.total_tokens, 7);
        }
    });
}

#[test]
fn websocket_keeps_the_last_usage_snapshot_after_progress() {
    block_on_io(async {
        let progress = || {
            json!({
                "type":"response.in_progress","response":{"id":"r",
                    "usage":{"input_tokens":12,"output_tokens":4,
                        "output_tokens_details":{"reasoning_tokens":2},
                        "total_tokens":16}}
            })
        };
        let mut frames = partial();
        frames.extend([progress(), progress()]);
        let mut failed = frames.clone();
        failed.push(json!({"type":"response.failed","response":{
            "id":"r","error":{"code":"server_error"}}}));
        for failure in [
            envelope(failed),
            Reply::DropAfter {
                after: frames.len(),
                frames,
            },
        ] {
            let trace = drive(vec![failure, unexpected()], 3).await;
            trace.failed_once();
            assert_eq!(trace.live_text(), "café 🌍");
            let usage = trace.outcome.usage;
            assert_eq!(
                (usage.input, usage.output, usage.total_tokens),
                (12, 4, 16)
            );
            assert_eq!(usage.reasoning, Some(2));
            assert!(usage.cost.total > 0.0);
        }
    });
}

#[test]
fn a_named_stream_cannot_speak_for_a_default_lane() {
    block_on_io(async {
        for position in [0, 2, 4, 5] {
            let mut frames = call_frames(json!("{}"));
            frames[position]["stream_id"] = json!("other");
            let trace = drive(vec![envelope(frames), unexpected()], 3).await;
            assert!(trace.calls.is_empty(), "frame {position} allowed a tool");
            trace.failed_once();
            assert_eq!(trace.outcome.usage.total_tokens, 0);
        }

        // A valid prefix remains visible. An unrelated error cannot
        // trigger a retry or contribute its own usage to this run.
        let mut frames = partial();
        frames.push(json!({"type":"error","stream_id":"other",
            "code":"server_error","usage":{"total_tokens":23}}));
        let trace = drive(vec![envelope(frames), unexpected()], 3).await;
        trace.failed_once();
        assert_eq!(trace.live_text(), "café 🌍");
        assert_eq!(trace.outcome.usage.total_tokens, 0);
    });
}

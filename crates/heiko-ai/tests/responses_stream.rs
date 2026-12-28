//! `response.*` stream processing (`heiko_ai::responses::stream`).
//!
//! Frame shapes and known cases are pinned from pi's
//! `processResponsesStream` (`packages/ai/src/api/openai-responses-shared.ts`)
//! and its tests, commit `2b0a123`. See `crates/heiko-ai/src/responses/stream.rs`
//! for the full frame-to-event mapping this module checks, and
//! `docs/reference/testing.md`'s `heiko-ai` property inventory and "Known
//! cases" table.

use hegel::{TestCase, generators as gs};
use heiko_ai::{
    event::{Accumulator, AssistantEvent, DoneReason},
    message::{AssistantBlock, StopReason, Usage},
    responses::stream::StreamProcessor,
    retry::Class,
};
use heiko_testing::openai::{
    draw_response_frames,
    interleave_unknown_frames,
    wire_assistant_message,
};
use serde_json::json;

/// Runs `frames` through a fresh processor, checking every event against
/// the [`Accumulator`] grammar as it goes (the "processor output always
/// satisfies the grammar" property), and returns both processor and accumulator.
fn run_with_processor(
    model: &str,
    timestamp: u64,
    frames: &[serde_json::Value],
) -> (StreamProcessor, Accumulator) {
    let mut processor = StreamProcessor::new(model.to_owned(), timestamp);
    let mut acc = Accumulator::new();
    for frame in frames {
        for event in processor.push(frame) {
            acc.push(event)
                .expect("processor output must satisfy the grammar");
        }
    }
    (processor, acc)
}

fn run(
    model: &str,
    timestamp: u64,
    frames: &[serde_json::Value],
) -> Accumulator {
    run_with_processor(model, timestamp, frames).1
}

// =============================================================================
// Round trip and metamorphic properties
// =============================================================================

/// Event processor: rendering a wire-realistic response as `response.*`
/// frames (with arbitrary delta splits, and unknown frames sometimes
/// interleaved) and processing it gives back the response, usage
/// included and cost zero. `docs/reference/testing.md`'s "Event
/// processor" row.
#[hegel::test(test_cases = 500)]
fn round_trip_wire_realistic_message(tc: TestCase) {
    let message = tc.draw(wire_assistant_message());
    let frames = draw_response_frames(&tc, &message);
    let frames = if tc.draw(gs::booleans()) {
        interleave_unknown_frames(&tc, frames)
    } else {
        frames
    };
    let acc = run(&message.model, message.timestamp, &frames);
    assert!(acc.is_finished());
    let result = acc.finish().expect("a full stream always terminates");
    assert_eq!(result, message);
}

/// Every strict prefix of a valid frame stream, closed instead of
/// completed, ends in `Error`, never `Done`, and every event along the
/// way (including the ones `close()` produces) satisfies the
/// [`Accumulator`] grammar. `docs/reference/testing.md`: "Every strict
/// prefix of a valid event stream ends in error, never in done."
///
/// What was streamed is kept as a prefix of the message: every block but
/// the last is the message's own, and the last is the message's or a
/// partial of it. A dispatched stream cannot be replayed on close.
#[hegel::test(test_cases = 500)]
fn strict_prefix_closed_always_ends_in_error(tc: TestCase) {
    let message = tc.draw(wire_assistant_message());
    let frames = draw_response_frames(&tc, &message);
    // A strict prefix never includes the last (terminal) frame.
    let cut = tc.draw(gs::integers::<usize>().max_value(frames.len() - 1));

    let (mut processor, mut acc) =
        run_with_processor(&message.model, message.timestamp, &frames[..cut]);
    assert!(!processor.is_finished());
    let events = processor.close();
    for event in events.iter().cloned() {
        acc.push(event)
            .expect("close() events must satisfy the grammar");
    }
    assert!(processor.is_finished());
    let result = acc.finish().expect("close() always terminates the stream");
    assert_eq!(result.stop_reason, StopReason::Error);

    let content = &result.content;
    assert!(content.len() <= message.content.len(), "{content:?}");
    if let Some((last, closed)) = content.split_last() {
        assert_eq!(closed, &message.content[..closed.len()]);
        let full = &message.content[closed.len()];
        if last != full {
            tc.event("cut inside a block");
            match (last, full) {
                (AssistantBlock::Text(got), AssistantBlock::Text(full)) => {
                    assert!(full.text.starts_with(&got.text), "{got:?}");
                }
                (
                    AssistantBlock::Thinking(got),
                    AssistantBlock::Thinking(full),
                ) => {
                    assert!(full.thinking.starts_with(&got.thinking));
                }
                (
                    AssistantBlock::ToolCall(got),
                    AssistantBlock::ToolCall(full),
                ) => {
                    assert_eq!((&got.id, &got.name), (&full.id, &full.name));
                }
                _ => panic!("block kind changed: {last:?} vs {full:?}"),
            }
        }
    }
    let Some(AssistantEvent::Error { class, .. }) = events.last() else {
        panic!("close() ends in an error");
    };
    assert_eq!(*class, Class::Fatal);
}

// =============================================================================
// Known cases from pi (docs/reference/testing.md, "Known cases", Events row)
// =============================================================================

/// `response.incomplete` with `max_output_tokens` turns a provisional
/// stop into `length`. pi: `openai-responses-terminal-event.test.ts`
/// ("finalizes incomplete terminal events as length stops").
#[test]
fn incomplete_max_output_tokens_maps_to_length() {
    let frames = vec![json!({
        "type": "response.incomplete",
        "response": {
            "id": "resp_incomplete",
            "status": "incomplete",
            "incomplete_details": { "reason": "max_output_tokens" },
            "usage": {
                "input_tokens": 30,
                "output_tokens": 12,
                "total_tokens": 42,
                "input_tokens_details": { "cached_tokens": 5 },
            },
        },
    })];
    let result = run("gpt-5-mini", 0, &frames).finish().unwrap();
    assert_eq!(result.stop_reason, StopReason::Length);
    assert_eq!(result.response_id.as_deref(), Some("resp_incomplete"));
    assert_eq!(
        result.usage,
        Usage {
            input: 25,
            output: 12,
            cache_read: 5,
            cache_write: 0,
            reasoning: None,
            total_tokens: 42,
            cost: Default::default(),
        }
    );
}

/// `response.incomplete` with `content_filter` is a non-retryable error,
/// not a length stop. pi: `openai-responses-terminal-event.test.ts`
/// ("finalizes content-filtered incomplete responses as non-retryable
/// errors").
#[test]
fn incomplete_content_filter_maps_to_error() {
    let frames = vec![json!({
        "type": "response.incomplete",
        "response": {
            "id": "resp_incomplete",
            "status": "incomplete",
            "incomplete_details": { "reason": "content_filter" },
        },
    })];
    let (processor, acc) = run_with_processor("gpt-5-mini", 0, &frames);
    assert_eq!(processor.error_code(), None);
    let result = acc.finish().unwrap();
    assert_eq!(result.stop_reason, StopReason::Error);
    assert_eq!(
        result.error_message.as_deref(),
        Some("Response incomplete: content_filter")
    );
}

/// The internal partial-JSON scratch buffer never reaches the emitted or
/// persisted tool call: only the fully parsed arguments do. pi:
/// `openai-responses-partial-json-cleanup.test.ts` ("removes partialJson
/// from persisted tool-call blocks at output_item.done").
#[test]
fn tool_call_scratch_buffer_never_reaches_the_emitted_call() {
    let frames = vec![
        json!({
            "type": "response.output_item.added",
            "output_index": 0,
            "item": {
                "type": "function_call",
                "id": "fc_test",
                "call_id": "call_test",
                "name": "edit",
                "arguments": "",
            },
        }),
        json!({
            "type": "response.function_call_arguments.delta",
            "output_index": 0,
            "delta": "{\"path\":\"README.md\"",
        }),
        json!({
            "type": "response.function_call_arguments.delta",
            "output_index": 0,
            "delta": ",\"content\":\"updated\"}",
        }),
        json!({
            "type": "response.function_call_arguments.done",
            "output_index": 0,
            "arguments": "{\"path\":\"README.md\",\"content\":\"updated\"}",
        }),
        json!({
            "type": "response.output_item.done",
            "output_index": 0,
            "item": {
                "type": "function_call",
                "id": "fc_test",
                "call_id": "call_test",
                "name": "edit",
                "arguments": "{\"path\":\"README.md\",\"content\":\"updated\"}",
            },
        }),
        json!({
            "type": "response.completed",
            "response": { "id": "resp_test", "status": "completed" },
        }),
    ];
    let result = run("gpt-5-mini", 0, &frames).finish().unwrap();
    assert_eq!(result.content.len(), 1);
    let heiko_ai::message::AssistantBlock::ToolCall(call) = &result.content[0]
    else {
        panic!("expected a tool call block");
    };
    assert_eq!(call.id, "call_test|fc_test");
    assert_eq!(call.name, "edit");
    assert_eq!(
        call.arguments,
        serde_json::json!({ "path": "README.md", "content": "updated" })
            .as_object()
            .unwrap()
            .clone()
    );
    assert_eq!(result.stop_reason, StopReason::ToolUse);
}

/// A model the plan does not run stops the turn once, fatally, and says
/// so in words a person reads. The plan route words it as a `detail`
/// (seen live over HTTP for `gpt-0-nope`); the message and the frame's
/// top level are read too. The same words about another model are kept
/// as they came.
#[test]
fn a_model_off_the_plan_reads_as_unavailable() {
    let words = "The 'gpt-0-nope' model is not supported when using Codex \
                 with a ChatGPT account.";
    let frames = [
        json!({"type": "error", "status": 400, "error": {
            "type": "invalid_request_error", "message": words,
        }}),
        json!({"type": "error", "status": 400, "error": {"detail": words}}),
        json!({"type": "error", "status": 400, "detail": words}),
        json!({"type": "response.failed", "response": {"error": {
            "code": "model_not_found", "message": words,
        }}}),
    ];
    for frame in &frames {
        let mut processor = StreamProcessor::new("gpt-0-nope".to_owned(), 0);
        let events = processor.push(frame);
        let [
            AssistantEvent::Start { .. },
            AssistantEvent::Error { message, class, .. },
        ] = events.as_slice()
        else {
            panic!("one error for {frame}: {events:?}");
        };
        assert_eq!(message, "gpt-0-nope isn't available on your plan");
        assert_eq!(*class, Class::Fatal, "{frame}");
    }
    let mut other = StreamProcessor::new("gpt-6-sol".to_owned(), 0);
    let events = other.push(&frames[0]);
    let [_, AssistantEvent::Error { message, .. }] = events.as_slice() else {
        panic!("one error");
    };
    assert_eq!(message, &format!("Error Code unknown: {words}"));
}

// =============================================================================
// Golden example
// =============================================================================

/// A realistic text response, combining pi's message-item shape
/// (`openai-responses-shared.ts`'s `output_item.added`/`.done` for a
/// `message` item) with the usage numbers from
/// `openai-responses-terminal-event.test.ts`'s `createCompletedEvents`
/// (`input_tokens: 20, output_tokens: 7, cached_tokens: 2,
/// cache_write_tokens: 3, total_tokens: 27`), checked against the exact
/// expected event sequence.
#[test]
fn golden_text_response() {
    let frames = vec![
        json!({ "type": "response.created", "response": { "id": "resp_golden" } }),
        json!({
            "type": "response.output_item.added",
            "output_index": 0,
            "item": {
                "type": "message",
                "id": "msg_golden",
                "role": "assistant",
                "status": "in_progress",
                "content": [],
            },
        }),
        json!({ "type": "response.output_text.delta", "output_index": 0, "delta": "Hello" }),
        json!({ "type": "response.output_text.delta", "output_index": 0, "delta": " world" }),
        json!({
            "type": "response.output_item.done",
            "output_index": 0,
            "item": {
                "type": "message",
                "id": "msg_golden",
                "role": "assistant",
                "status": "completed",
                "content": [{ "type": "output_text", "text": "Hello world", "annotations": [] }],
            },
        }),
        json!({
            "type": "response.completed",
            "response": {
                "id": "resp_golden",
                "status": "completed",
                "usage": {
                    "input_tokens": 20,
                    "output_tokens": 7,
                    "total_tokens": 27,
                    "input_tokens_details": { "cached_tokens": 2, "cache_write_tokens": 3 },
                },
            },
        }),
    ];

    let mut processor = StreamProcessor::new("gpt-5-mini".to_owned(), 1234);
    let mut events = Vec::new();
    for frame in &frames {
        events.extend(processor.push(frame));
    }

    let expected_usage = Usage {
        input: 15,
        output: 7,
        cache_read: 2,
        cache_write: 3,
        reasoning: None,
        total_tokens: 27,
        cost: Default::default(),
    };
    assert_eq!(
        events,
        vec![
            AssistantEvent::Start {
                model: "gpt-5-mini".into(),
                response_id: Some("resp_golden".into()),
                timestamp: 1234,
            },
            AssistantEvent::TextStart { index: 0 },
            AssistantEvent::TextDelta {
                index: 0,
                delta: "Hello".into()
            },
            AssistantEvent::TextDelta {
                index: 0,
                delta: " world".into()
            },
            AssistantEvent::TextEnd {
                index: 0,
                content: heiko_ai::message::TextContent {
                    text: "Hello world".into(),
                    text_signature: Some(
                        heiko_ai::responses::stream::encode_text_signature_v1(
                            "msg_golden",
                            None
                        )
                    ),
                },
            },
            AssistantEvent::Done {
                reason: DoneReason::Stop,
                usage: expected_usage.clone(),
                response_id: Some("resp_golden".into()),
            },
        ]
    );

    let mut acc = Accumulator::new();
    for event in events {
        acc.push(event).unwrap();
    }
    let result = acc.finish().unwrap();
    assert_eq!(result.stop_reason, StopReason::Stop);
    assert_eq!(result.usage, expected_usage);
    assert_eq!(result.response_id.as_deref(), Some("resp_golden"));
    assert_eq!(processor.response_id(), Some("resp_golden"));
}

// =============================================================================
// Exact-event regressions
//
// The round-trip property only checks the *final* accumulated message, so
// it cannot see a spurious or missing intermediate delta event: the
// authoritative block at `*End` overwrites whatever the deltas showed
// along the way. These tests assert on `StreamProcessor::push`'s raw
// output instead, to pin down the streaming behaviour itself.
// =============================================================================

/// Tool-call argument streaming: an item that already carries partial
/// `arguments` at `added` gets an immediate delta for them; each
/// `function_call_arguments.delta` is forwarded; a `.done` only produces
/// a delta for the *unsent suffix* when its full string actually extends
/// what streamed, and produces nothing when it does not (pi:
/// `openai-responses-shared.ts`'s `function_call_arguments.done` handler,
/// `if (event.arguments.startsWith(previousPartialJson))`).
#[test]
fn tool_call_argument_deltas_are_exact() {
    let mut processor = StreamProcessor::new("gpt-5-mini".to_owned(), 0);

    let added = processor.push(&json!({
        "type": "response.output_item.added",
        "output_index": 0,
        "item": {
            "type": "function_call",
            "id": "fc_a",
            "call_id": "call_a",
            "name": "search",
            "arguments": "partial",
        },
    }));
    assert_eq!(
        added,
        vec![
            AssistantEvent::Start {
                model: "gpt-5-mini".into(),
                response_id: None,
                timestamp: 0,
            },
            AssistantEvent::ToolCallStart {
                index: 0,
                id: "call_a|fc_a".into(),
                name: "search".into(),
            },
            AssistantEvent::ToolCallDelta {
                index: 0,
                delta: "partial".into()
            },
        ]
    );

    let delta = processor.push(&json!({
        "type": "response.function_call_arguments.delta",
        "output_index": 0,
        "delta": "-more",
    }));
    assert_eq!(
        delta,
        vec![AssistantEvent::ToolCallDelta {
            index: 0,
            delta: "-more".into()
        }]
    );

    // The full string extends "partial-more" by "-x": only that suffix is
    // sent.
    let done_extends = processor.push(&json!({
        "type": "response.function_call_arguments.done",
        "output_index": 0,
        "arguments": "partial-more-x",
    }));
    assert_eq!(
        done_extends,
        vec![AssistantEvent::ToolCallDelta {
            index: 0,
            delta: "-x".into()
        }]
    );

    // A second `.done` with the exact same string extends nothing: no
    // delta event, even though the frame type is handled.
    let done_repeats = processor.push(&json!({
        "type": "response.function_call_arguments.done",
        "output_index": 0,
        "arguments": "partial-more-x",
    }));
    assert_eq!(done_repeats, Vec::<AssistantEvent>::new());
}

/// A function call whose `added` item already carries some `arguments`
/// streams them at once, as one delta; one whose `arguments` are empty
/// streams nothing yet (only the empty case comes from real server data,
/// but no delta may be made up for it).
#[hegel::test(test_cases = 100)]
fn an_added_call_streams_the_arguments_it_carries(tc: TestCase) {
    let arguments = tc.draw(gs::text().max_size(12));
    let mut processor = StreamProcessor::new("gpt-5-mini".to_owned(), 0);
    let added = processor.push(&json!({
        "type": "response.output_item.added",
        "output_index": 0,
        "item": {
            "type": "function_call",
            "id": "fc_a",
            "call_id": "call_a",
            "name": "search",
            "arguments": arguments,
        },
    }));
    let mut expected = vec![
        AssistantEvent::Start {
            model: "gpt-5-mini".into(),
            response_id: None,
            timestamp: 0,
        },
        AssistantEvent::ToolCallStart {
            index: 0,
            id: "call_a|fc_a".into(),
            name: "search".into(),
        },
    ];
    if !arguments.is_empty() {
        expected.push(AssistantEvent::ToolCallDelta {
            index: 0,
            delta: arguments,
        });
    }
    assert_eq!(added, expected);
}

/// `response.reasoning_summary_part.done` inserts a `"\n\n"` separator
/// into the streamed thinking text, both as a delta event and in the
/// final block (whose `summary` is empty here, so it falls back to the
/// accumulated text). pi: `openai-responses-shared.ts`'s
/// `response.reasoning_summary_part.done` handler.
#[test]
fn reasoning_summary_part_done_inserts_a_separator() {
    let mut processor = StreamProcessor::new("gpt-5-mini".to_owned(), 0);
    let mut events = Vec::new();
    events.extend(processor.push(&json!({
        "type": "response.output_item.added",
        "output_index": 0,
        "item": { "type": "reasoning", "id": "rs_x", "summary": [] },
    })));
    events.extend(processor.push(&json!({
        "type": "response.reasoning_summary_text.delta",
        "output_index": 0,
        "delta": "hello",
    })));
    let part_done = processor.push(&json!({
        "type": "response.reasoning_summary_part.done",
        "output_index": 0,
    }));
    assert_eq!(
        part_done,
        vec![AssistantEvent::ThinkingDelta {
            index: 0,
            delta: "\n\n".into()
        }]
    );
    events.extend(part_done);
    events.extend(processor.push(&json!({
        "type": "response.reasoning_summary_text.delta",
        "output_index": 0,
        "delta": "world",
    })));
    events.extend(processor.push(&json!({
        "type": "response.output_item.done",
        "output_index": 0,
        "item": { "type": "reasoning", "id": "rs_x", "summary": [] },
    })));

    let mut acc = Accumulator::new();
    for event in events {
        acc.push(event).unwrap();
    }
    let partial = acc.partial().unwrap();
    let heiko_ai::message::AssistantBlock::Thinking(thinking) =
        &partial.content[0]
    else {
        panic!("expected a thinking block");
    };
    assert_eq!(thinking.thinking, "hello\n\nworld");
}

/// A reasoning item's `summary` array, when present, is what the final
/// block's text comes from — not the streamed delta text — joined with
/// `"\n\n"` between parts. pi: `item.summary?.map((s) => s.text).join("\n\n")`
/// (`openai-responses-shared.ts`'s `output_item.done` reasoning handler).
#[test]
fn reasoning_summary_array_wins_over_streamed_text() {
    let frames = vec![
        json!({
            "type": "response.output_item.added",
            "output_index": 0,
            "item": { "type": "reasoning", "id": "rs_y", "summary": [] },
        }),
        json!({
            "type": "response.reasoning_summary_text.delta",
            "output_index": 0,
            "delta": "ignored, superseded by the summary array below",
        }),
        json!({
            "type": "response.output_item.done",
            "output_index": 0,
            "item": {
                "type": "reasoning",
                "id": "rs_y",
                "summary": [
                    { "type": "summary_text", "text": "Part A" },
                    { "type": "summary_text", "text": "Part B" },
                ],
            },
        }),
    ];
    let acc = run("gpt-5-mini", 0, &frames);
    let partial = acc.partial().unwrap();
    let heiko_ai::message::AssistantBlock::Thinking(thinking) =
        &partial.content[0]
    else {
        panic!("expected a thinking block");
    };
    assert_eq!(thinking.thinking, "Part A\n\nPart B");
}

/// The `output_index` a frame carries is read from the frame itself, not
/// assumed: blocks whose real `output_index` values are neither 0 nor 1
/// get content indices in the order they open, and a delta goes to the
/// block its `output_index` names.
#[test]
fn output_index_identifies_independent_slots() {
    let mut processor = StreamProcessor::new("gpt-5-mini".to_owned(), 0);
    let first = processor.push(&json!({
        "type": "response.output_item.added",
        "output_index": 7,
        "item": { "type": "message", "id": "msg_a", "content": [] },
    }));
    assert!(matches!(
        first.last(),
        Some(AssistantEvent::TextStart { index: 0 })
    ));
    // A delta for an index with no open block goes nowhere.
    let stray = processor.push(&json!({
        "type": "response.output_text.delta",
        "output_index": 3,
        "delta": "no",
    }));
    assert_eq!(stray, Vec::new());
    let text_delta = processor.push(&json!({
        "type": "response.output_text.delta",
        "output_index": 7,
        "delta": "hi",
    }));
    assert_eq!(
        text_delta,
        vec![AssistantEvent::TextDelta {
            index: 0,
            delta: "hi".into()
        }]
    );
    processor.push(&json!({
        "type": "response.output_item.done",
        "output_index": 7,
        "item": { "type": "message", "id": "msg_a",
                  "content": [{ "type": "output_text", "text": "hi" }] },
    }));
    let second = processor.push(&json!({
        "type": "response.output_item.added",
        "output_index": 3,
        "item": { "type": "reasoning", "id": "rs_b", "summary": [] },
    }));
    assert_eq!(second, vec![AssistantEvent::ThinkingStart { index: 1 }]);
    let thinking_delta = processor.push(&json!({
        "type": "response.reasoning_text.delta",
        "output_index": 3,
        "delta": "hmm",
    }));
    assert_eq!(
        thinking_delta,
        vec![AssistantEvent::ThinkingDelta {
            index: 1,
            delta: "hmm".into()
        }]
    );
}

/// An item opened while another is still open ends the response with an
/// error, where its start broke the event grammar: the stream model's
/// first case.
#[test]
fn an_item_opened_over_an_open_one_ends_the_response() {
    let mut processor = StreamProcessor::new("gpt-5-mini".to_owned(), 0);
    let events = [
        json!({
            "type": "response.output_item.added",
            "output_index": 0,
            "item": { "type": "message", "id": "msg_a", "content": [] },
        }),
        json!({
            "type": "response.output_item.added",
            "output_index": 1,
            "item": { "type": "message", "id": "msg_b", "content": [] },
        }),
        json!({ "type": "response.output_text.delta", "output_index": 1, "delta": "x" }),
    ]
    .iter()
    .flat_map(|frame| processor.push(frame))
    .collect::<Vec<_>>();
    let mut accumulator = Accumulator::new();
    for event in &events {
        accumulator.push(event.clone()).unwrap();
    }
    assert!(
        matches!(
            events.last(),
            Some(AssistantEvent::Error { message, class: Class::Fatal, .. })
                if message.contains("while another was still open")
        ),
        "{events:?}"
    );
    assert!(processor.is_finished());
}

/// `response.completed`/`response.incomplete` with no `status` field
/// defensively maps to `Stop` (pi: `if (!status) return { stopReason:
/// "stop" }`), the same as an explicit `"completed"` — but a `status`
/// that is neither `"completed"` nor `"incomplete"` is a protocol error,
/// not silently a success.
#[test]
fn terminal_status_absent_is_stop_but_unexpected_status_is_error() {
    let absent_status = StreamProcessor::new("gpt-5-mini".to_owned(), 0).push(
        &json!({ "type": "response.completed", "response": { "id": "r1" } }),
    );
    assert!(matches!(
        absent_status.last(),
        Some(AssistantEvent::Done {
            reason: DoneReason::Stop,
            ..
        })
    ));

    let unexpected_status = StreamProcessor::new("gpt-5-mini".to_owned(), 0)
        .push(&json!({
            "type": "response.completed",
            "response": { "id": "r2", "status": "some_future_status" },
        }));
    match unexpected_status.last() {
        Some(AssistantEvent::Error { message, .. }) => {
            assert_eq!(
                message,
                "Unexpected response status: some_future_status"
            );
        }
        other => panic!("expected an Error event, got {other:?}"),
    }

    // A cancelled response is final: resending would not change it.
    let cancelled = StreamProcessor::new("gpt-5-mini".to_owned(), 0).push(
        &json!({"type": "response.completed", "response": {"status": "cancelled"}}),
    );
    assert!(
        matches!(
            cancelled.last(),
            Some(AssistantEvent::Error {
                class: Class::Fatal,
                ..
            })
        ),
        "{cancelled:?}"
    );
}

/// A processor fed frames in any order, against what its events must
/// say: the frames a server sends, unknown ones among them, in orders
/// a well-behaved server never sends (deltas before their item, a
/// second terminal, frames after it, a close at any point).
struct Phases {
    processor: StreamProcessor,
    accumulator: Accumulator,
    events: Vec<AssistantEvent>,
    /// The terminal event, once one went out.
    ended: Option<AssistantEvent>,
    /// Whether a function call was opened.
    called: bool,
}

/// One frame of the drawn vocabulary, at an output index below 3.
fn phase_frame(tc: &TestCase) -> serde_json::Value {
    let index = tc.draw(gs::integers::<u64>().max_value(2));
    match tc.draw(gs::integers::<u8>().max_value(9)) {
        0 => json!({ "type": "codex.response.metadata", "x": 1 }),
        1 => {
            json!({ "type": "response.created", "response": { "id": "resp_1" } })
        }
        2 => json!({
            "type": "response.output_item.added",
            "output_index": index,
            "item": { "type": "message", "id": format!("msg_{index}"), "content": [] },
        }),
        3 => json!({
            "type": "response.output_item.added",
            "output_index": index,
            "item": {
                "type": "function_call", "id": format!("fc_{index}"),
                "call_id": format!("call_{index}"), "name": "f", "arguments": "",
            },
        }),
        4 => {
            json!({ "type": "response.output_text.delta", "output_index": index, "delta": "a" })
        }
        5 => json!({
            "type": "response.function_call_arguments.delta",
            "output_index": index, "delta": "{}",
        }),
        6 => json!({
            "type": "response.output_item.done",
            "output_index": index,
            "item": { "type": "message", "id": format!("msg_{index}"),
                      "content": [{ "type": "output_text", "text": "a" }] },
        }),
        7 => json!({
            "type": "response.completed",
            "response": { "id": "resp_1", "status": tc.draw(gs::sampled_from(vec![
                "completed", "incomplete", "weird",
            ])) },
        }),
        8 => {
            json!({ "type": "response.failed", "response": { "error": { "code": "server_error", "message": "x" } } })
        }
        _ => {
            json!({ "type": "error", "error": { "code": "rate_limit_exceeded", "message": "x" } })
        }
    }
}

impl Phases {
    fn take(&mut self, events: Vec<AssistantEvent>) {
        for event in events {
            assert!(self.ended.is_none(), "{event:?} after the terminal event");
            if matches!(event, AssistantEvent::ToolCallStart { .. }) {
                self.called = true;
            }
            self.accumulator
                .push(event.clone())
                .unwrap_or_else(|error| {
                    panic!("{event:?} broke the grammar: {error:?}")
                });
            if matches!(
                event,
                AssistantEvent::Done { .. } | AssistantEvent::Error { .. }
            ) {
                self.ended = Some(event.clone());
            }
            self.events.push(event);
        }
    }
}

#[hegel::state_machine]
impl Phases {
    #[rule(weight = 8)]
    fn frame(&mut self, tc: TestCase) {
        let frame = phase_frame(&tc);
        let known = frame["type"] != "codex.response.metadata";
        let before = self.events.len();
        let events = self.processor.push(&frame);
        if !known || self.ended.is_some() {
            assert!(events.is_empty(), "{frame} gave {events:?}");
        }
        self.take(events);
        if known && before == 0 && self.ended.is_none() {
            assert!(
                !self.events.is_empty(),
                "{frame} did not start the stream"
            );
        }
    }

    #[rule]
    fn close(&mut self, _tc: TestCase) {
        let events = self.processor.close();
        let ended = self.ended.is_some();
        self.take(events);
        if !ended {
            assert!(
                matches!(self.ended, Some(AssistantEvent::Error { .. })),
                "a close ends with an error"
            );
        }
    }

    #[invariant]
    fn the_events_tell_the_phase(&mut self, _tc: TestCase) {
        let starts = self
            .events
            .iter()
            .filter(|event| matches!(event, AssistantEvent::Start { .. }))
            .count();
        assert!(starts <= 1, "{starts} starts");
        if let Some(first) = self.events.first() {
            assert!(
                matches!(first, AssistantEvent::Start { .. }),
                "{first:?} first"
            );
        }
        assert_eq!(self.processor.is_finished(), self.ended.is_some());
        if let Some(AssistantEvent::Done { reason, .. }) = &self.ended {
            assert_eq!(
                *reason == DoneReason::ToolUse,
                self.called,
                "a stop is ToolUse exactly when a call was opened"
            );
        }
    }
}

/// The phase as a state machine: see [`Phases`].
#[hegel::test(test_cases = 300)]
fn the_stream_phase_follows_any_frames(tc: TestCase) {
    hegel::stateful::machine(Phases {
        processor: StreamProcessor::new("gpt-5.5".to_owned(), 0),
        accumulator: Accumulator::new(),
        events: Vec::new(),
        ended: None,
        called: false,
    })
    .steps(20)
    .run(tc);
}

/// Property (#91): fragmented, truncated, empty, malformed, and non-object
/// final tool arguments under arbitrary delta boundaries always produce
/// `arguments_error: Some(_)` (never masquerading as a valid empty `{}`),
/// while explicit `{}` and complete valid JSON objects succeed cleanly both
/// when `output_item.done` supplies `arguments` and when it omits `arguments`.
#[hegel::test(test_cases = 200)]
fn final_tool_arguments_distinguish_valid_empty_from_malformed_under_any_deltas(
    tc: TestCase,
) {
    let kind = tc.draw(gs::integers::<u8>().min_value(0).max_value(5));
    let omit_done_args = tc.draw(gs::booleans());
    let (raw_text, expect_valid, expected_scope) = match kind {
        // Explicit valid empty object control
        0 => ("{}".to_owned(), true, None),
        // Complete valid JSON object
        1 => (r#"{"scope":"project"}"#.to_owned(), true, Some("project")),
        // Truncated JSON object (issue #91 witness)
        2 => (r#"{"scope":"project""#.to_owned(), false, None),
        // Missing / empty arguments text
        3 => (String::new(), false, None),
        // Non-object JSON values
        4 => {
            let v = tc.draw(gs::sampled_from(vec![
                "[]",
                "[1, 2]",
                "42",
                "\"project\"",
                "true",
                "null",
            ]));
            (v.to_owned(), false, None)
        }
        // Syntax error inside object
        _ => {
            let v = tc.draw(gs::sampled_from(vec![
                "{scope:\"project\"}",
                "{\"scope\":\"two\nlines\"}",
                r#"{"scope":"\q"}"#,
                r#"{"scope":"\udfff"}"#,
                r#"{"scope":"a","\u0073cope":"b"}"#,
                r#"{"scopes":[{"a":1,"a":2}]}"#,
                "{\"scope\":}",
                "{\"scope\":\"project\",}",
                "{",
            ]));
            (v.to_owned(), false, None)
        }
    };

    // Split `raw_text` into arbitrary delta boundaries.
    let mut chunks = Vec::new();
    let mut pos = 0usize;
    while pos < raw_text.len() {
        let remaining = raw_text.len() - pos;
        let step =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(remaining));
        let mut end = pos + step;
        while !raw_text.is_char_boundary(end) {
            end += 1;
        }
        chunks.push(&raw_text[pos..end]);
        pos = end;
    }

    let mut processor = StreamProcessor::new("gpt-5.5".to_owned(), 0);
    processor.push(&json!({
        "type": "response.output_item.added",
        "output_index": 0,
        "item": {
            "type": "function_call",
            "id": "fc_1",
            "call_id": "call_1",
            "name": "scoped",
            "arguments": ""
        }
    }));

    let mut preview = String::new();
    for chunk in chunks {
        let evs = processor.push(&json!({
            "type": "response.function_call_arguments.delta",
            "output_index": 0,
            "delta": chunk
        }));
        for ev in evs {
            if let AssistantEvent::ToolCallDelta { delta, .. } = ev {
                preview.push_str(&delta);
            }
        }
    }
    assert_eq!(
        preview, raw_text,
        "streaming preview deltas must be preserved"
    );

    let done_item = if omit_done_args {
        json!({
            "type": "function_call",
            "id": "fc_1",
            "call_id": "call_1",
            "name": "scoped"
        })
    } else {
        json!({
            "type": "function_call",
            "id": "fc_1",
            "call_id": "call_1",
            "name": "scoped",
            "arguments": raw_text
        })
    };
    let end_events = processor.push(&json!({
        "type": "response.output_item.done",
        "output_index": 0,
        "item": done_item
    }));
    let tool_call = end_events
        .into_iter()
        .find_map(|ev| match ev {
            AssistantEvent::ToolCallEnd { tool_call, .. } => Some(tool_call),
            _ => None,
        })
        .expect("ToolCallEnd emitted");

    if expect_valid {
        assert_eq!(tool_call.arguments_error, None);
        assert_eq!(
            tool_call
                .arguments
                .get("scope")
                .and_then(serde_json::Value::as_str),
            expected_scope
        );
    } else {
        assert!(
            tool_call.arguments_error.is_some(),
            "malformed final args `{raw_text}` (omit_done={omit_done_args}) must set arguments_error"
        );
    }
}

#[test]
fn incomplete_or_conflicting_terminal_never_authorizes_a_tool() {
    for (kind, status) in [
        ("response.incomplete", None),
        ("response.incomplete", Some("completed")),
        ("response.completed", None),
        ("response.completed", Some("incomplete")),
    ] {
        let mut terminal = json!({"type":kind,"response":{"id":"r"}});
        if let Some(status) = status {
            terminal["response"]["status"] = json!(status);
        }
        let msg=run("m",0,&[json!({"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","name":"optional","call_id":"a","arguments":"{}"}}),terminal]).finish().unwrap();
        assert_eq!(msg.stop_reason, StopReason::Error);
    }
}

#[test]
fn failed_response_preserves_billed_usage() {
    for marker in [
        json!({"id":"resp_accepted"}),
        json!({"usage":{"input_tokens":16}}),
    ] {
        let mut response = marker;
        response["error"] = json!({"code":"server_error"});
        let mut processor = StreamProcessor::new("m".into(), 0);
        let events = processor
            .push(&json!({"type":"response.failed", "response":response}));
        assert!(matches!(
            events.last(),
            Some(AssistantEvent::Error {
                class: Class::Fatal,
                ..
            })
        ));
    }
    let msg = run(
        "m",
        0,
        &[json!({"type":"response.failed","response":{
            "usage":{"input_tokens":16,"output_tokens":3,"total_tokens":19},
            "error":{"code":"server_error"}
        }})],
    )
    .finish()
    .unwrap();
    assert_eq!(msg.stop_reason, StopReason::Error);
    assert_eq!(
        (msg.usage.input, msg.usage.output, msg.usage.total_tokens),
        (16, 3, 19)
    );
}

#[test]
fn server_errors_after_acceptance_or_content_never_restart_the_turn() {
    for prefix in [
        json!({"type":"response.created","response":{"id":"r"}}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message"}}),
    ] {
        for failure in [
            json!({"type":"error","code":"server_error"}),
            json!({"type":"response.failed","response":{"error":{"code":"server_error"}}}),
        ] {
            let mut processor = StreamProcessor::new("m".into(), 0);
            processor.push(&prefix);
            assert!(matches!(
                processor.push(&failure).last(),
                Some(AssistantEvent::Error {
                    class: Class::Fatal,
                    ..
                })
            ));
        }
    }
}

#[test]
fn function_fragments_require_the_open_call_and_its_identity() {
    let item = json!({"type":"function_call","call_id":"c","id":"fc","name":"read","arguments":""});
    let start = json!({"type":"response.output_item.added","output_index":1,"item":item});
    let fragment = json!({"type":"response.function_call_arguments.delta","output_index":1,"item_id":"fc","delta":"{}"});
    let end = json!({"type":"response.output_item.done","output_index":1,"item":{"arguments":"{}","name":"read","type":"function_call","id":"fc","call_id":"c"}});
    let terminal = json!({"type":"response.completed","response":{"id":"r","status":"completed"}});
    for (field, value) in [
        ("item_id", json!("elsewhere")),
        ("call_id", json!("other")),
        ("delta", json!(null)),
        ("name", json!(false)),
        ("output_index", json!(2)),
        ("item_id", serde_json::Value::Null),
    ] {
        let mut corrupt = fragment.clone();
        corrupt[field] = value;
        let message = run(
            "m",
            0,
            &[start.clone(), corrupt, end.clone(), terminal.clone()],
        )
        .finish()
        .unwrap();
        assert_eq!(message.stop_reason, StopReason::Error, "{field}");
    }
    for (field, value) in [
        ("id", serde_json::Value::Null),
        ("call_id", json!("c|fc")),
        ("call_id", json!("")),
        ("name", json!(" ")),
        ("status", json!("in_progress")),
    ] {
        let mut corrupt = end.clone();
        corrupt["item"][field] = value;
        let message =
            run("m", 0, &[corrupt, terminal.clone()]).finish().unwrap();
        assert_eq!(message.stop_reason, StopReason::Error, "{field}");
    }
    let message = run("m", 0, &[start, fragment, end, terminal])
        .finish()
        .unwrap();
    assert_eq!(message.stop_reason, StopReason::ToolUse);
    assert_eq!(message.tool_calls().count(), 1);
}

/// A progress update can supply a late response id. Output-item and
/// per-event ids never substitute for it. Closing a different generation
/// is fatal even if the provider reports success or a transient error.
#[test]
fn progress_and_terminal_frames_agree_on_one_generation() {
    let started = json!({"type":"response.created","response":{}});
    let progress =
        json!({"type":"response.in_progress","response":{"id":"first"}});
    let done =
        json!({"type":"response.completed","response":{"status":"completed"}});
    for frames in [
        vec![started.clone(), progress.clone(), done.clone()],
        vec![
            started.clone(),
            json!({"type":"response.completed","response":{"status":"completed","id":"first"}}),
        ],
        vec![
            progress.clone(),
            started.clone(),
            progress.clone(),
            done.clone(),
        ],
    ] {
        let message = run("m", 1, &frames).finish().unwrap();
        assert_eq!(message.stop_reason, StopReason::Stop);
        assert_eq!(message.response_id.as_deref(), Some("first"));
    }
    for conflict in [
        json!({"type":"response.queued","response":{"id":"second"}}),
        json!({"type":"response.created","response":{"id":"second"}}),
        json!({"type":"response.output_text.delta","response_id":"second","delta":"other","output_index":0}),
        json!({"type":"response.failed","response":{"id":"second","error":{"code":"server_error"}}}),
        json!({"type":"response.completed","response":{"status":"completed","id":"first"},"response_id":"second"}),
        json!({"type":"response.completed","response":{"status":"completed","id":true}}),
        json!({"type":"response.completed","response":{"status":"completed","id":"  "}}),
    ] {
        let mut processor = StreamProcessor::new("m".into(), 1);
        assert!(processor.push(&progress).is_empty());
        let events = processor.push(&conflict);
        assert!(
            matches!(
                events.as_slice(),
                [AssistantEvent::Start {response_id:Some(id), ..}, AssistantEvent::Error {class:Class::Fatal,..}] if id=="first"
            ),
            "{events:?}"
        );
        assert!(processor.push(&done).is_empty());
        assert_eq!(processor.response_id(), Some("first"));
    }
}

/// Some compatible providers omit the terminal output array. When a
/// snapshot is present every completed function must agree with it.
#[test]
fn completed_snapshot_needs_matching_tool_output_at_completion() {
    let first = json!({"type":"function_call","name":"read","call_id":"call1","id":"fc1",
        "status":"completed","arguments":r#"{"path":"one","range":[1,2]}"#});
    let second = json!({"type":"function_call","name":"list","call_id":"call2","arguments":"{}"});
    let events = [
        json!({"type":"response.output_item.done","output_index":1,"item":first}),
        json!({"type":"response.output_item.done","output_index":2,"item":second}),
    ];
    let finish = |events: &[serde_json::Value], response: serde_json::Value| {
        let mut frames = events.to_vec();
        frames.push(json!({"type":"response.completed","response":response}));
        run("m", 0, &frames).finish().unwrap()
    };
    let other = json!({"type":"reasoning"});
    let mut echo = first.clone();
    echo["arguments"] = json!(r#"{ "range": [1, 2], "path": "\u006fne" }"#);
    let complete = json!({"status":"completed","output":[other,echo,second],
        "usage":{"total_tokens":19},"error":null,"incomplete_details":null});
    for valid in [complete.clone(), json!({"status":"completed"})] {
        let message = finish(&events, valid);
        assert_eq!(message.stop_reason, StopReason::ToolUse);
        assert_eq!(message.tool_calls().count(), 2);
        assert_eq!(
            message.tool_calls().next().unwrap().arguments["path"],
            "one"
        );
    }
    let rejected = |value| {
        let message = finish(&events, value);
        assert_eq!(message.stop_reason, StopReason::Error);
        assert_eq!(message.usage.total_tokens, 19);
    };
    for (field, value) in [
        ("arguments", json!(r#"{"path":"two","range":[1,2]}"#)),
        (
            "arguments",
            json!(r#"{"path":"two","path":"one","range":[1,2]}"#),
        ),
        ("arguments", json!({})),
        ("status", json!("incomplete")),
        ("name", json!("write")),
        ("id", json!("fc2")),
        ("call_id", json!("call2")),
        ("type", json!("message")),
    ] {
        let mut conflicting = complete.clone();
        conflicting["output"][1][field] = value;
        rejected(conflicting);
    }
    for output in [
        json!([]),
        json!(null),
        json!({}),
        json!([other, first]),
        json!([first, second, other]),
        json!([other, second, first]),
        json!([other, first, second, first]),
    ] {
        let mut conflicting = complete.clone();
        conflicting["output"] = output;
        rejected(conflicting);
    }
    // A snapshot alone cannot fabricate a streamed call.
    assert_eq!(finish(&[], complete).stop_reason, StopReason::Error);
}

#[test]
fn last_usage_snapshot_after_progress_is_counted_once() {
    let earlier = json!({"type":"response.in_progress","response":{"usage":{"total_tokens":9}}});
    let recent = json!({"type":"response.usage","usage":{"total_tokens":13}});
    for (raw, expected) in [
        (json!(null), 13),
        (json!({}), 13),
        (json!({"total_tokens":15}), 15),
    ] {
        let end = json!({"type":"response.completed","response":{"status":"completed","usage":raw}});
        let message = run(
            "m",
            0,
            &[earlier.clone(), recent.clone(), recent.clone(), end],
        )
        .finish()
        .unwrap();
        assert_eq!(message.stop_reason, StopReason::Stop);
        assert_eq!(message.usage.total_tokens, expected);
    }
}

/// A batched SSE read and individual socket frames must give the same
/// validated fragments. Wire indices need not be local block numbers.
#[hegel::test(test_cases = 180)]
fn sparse_wire_indices_survive_both_transports(tc: TestCase) {
    use heiko_ai::openrouter::SseResponsesParser;
    let message = tc.draw(wire_assistant_message());
    let mut frames = draw_response_frames(&tc, &message);
    let offset = tc.draw(gs::integers::<u64>().min_value(1).max_value(500));
    for frame in &mut frames {
        if let Some(i) = frame["output_index"].as_u64() {
            frame["output_index"] = json!(offset + i * 2);
        }
    }
    let mut processor =
        StreamProcessor::new(message.model.clone(), message.timestamp);
    let individual: Vec<_> = frames
        .iter()
        .flat_map(|frame| processor.push(frame))
        .collect();
    let mut sse =
        SseResponsesParser::new(message.model.clone(), message.timestamp);
    let body: String = frames
        .iter()
        .map(|frame| format!("data: {frame}\n\n"))
        .collect();
    let cut = tc.draw(gs::integers::<usize>().max_value(body.len()));
    let mut batched = sse.push(&body.as_bytes()[..cut]);
    batched.extend(sse.push(&body.as_bytes()[cut..]));
    batched.extend(sse.finish());
    assert_eq!(batched, individual);
    let mut answer = Accumulator::new();
    for event in individual {
        answer.push(event).unwrap();
    }
    assert_eq!(answer.finish().unwrap(), message);
}

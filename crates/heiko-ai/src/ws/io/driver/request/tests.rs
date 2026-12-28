use serde_json::json;

use super::{AssistantEvent, Attempt, StreamProcessor};
use crate::{
    event::{Accumulator, DoneReason},
    message::{AssistantBlock, ToolCall, Usage},
    responses::input::{completed_items, response_items},
};

#[test]
fn continuation_validates_deltas_and_keeps_only_the_final_call() {
    use AssistantEvent::{
        Done,
        Start,
        TextDelta,
        ToolCallDelta,
        ToolCallEnd,
        ToolCallStart,
    };

    let mut driver = Attempt {
        processor: StreamProcessor::new("test".into(), 0),
        grammar: Default::default(),
        blocks: Vec::new(),
    };
    let mut caller = Accumulator::new();
    for event in [
        Start {
            model: "test".into(),
            timestamp: 0,
            response_id: Some("r".into()),
        },
        ToolCallStart {
            index: 0,
            id: "c".into(),
            name: "search".into(),
        },
        ToolCallDelta {
            index: 0,
            delta: "{\"q\":".into(),
        },
    ] {
        driver.record(&event).unwrap();
        caller.push(event).unwrap();
    }
    assert_eq!(caller.partial_arguments(), Some("{\"q\":"));
    assert!(driver.blocks.is_empty(), "no preview held for replay");

    // A bad kind or index must fail at the very same position.
    for invalid in [
        TextDelta {
            index: 0,
            delta: "x".into(),
        },
        ToolCallDelta {
            index: 1,
            delta: "x".into(),
        },
    ] {
        assert_eq!(
            driver.record(&invalid).unwrap_err(),
            caller.push(invalid).unwrap_err()
        );
    }

    let call = ToolCall {
        id: "c".into(),
        name: "search".into(),
        arguments: serde_json::from_value(json!({"q":"café"})).unwrap(),
        arguments_error: None,
    };
    for event in [
        ToolCallEnd {
            index: 0,
            tool_call: call.clone(),
        },
        Done {
            reason: DoneReason::ToolUse,
            usage: Usage::default(),
            response_id: Some("r".into()),
        },
    ] {
        driver.record(&event).unwrap();
        caller.push(event).unwrap();
    }
    let message = caller.finish().unwrap();
    assert_eq!(driver.blocks, [AssistantBlock::ToolCall(call)]);
    assert_eq!(
        completed_items(Some("r"), &driver.blocks),
        response_items(&message)
    );
}

/// Every prefix has exactly the completed blocks, and only the terminal
/// supplies the ID used for unsigned text. Corrected fragments cannot affect
/// the next request.
#[hegel::test(test_cases = 250)]
fn successful_continuations_agree_with_a_full_conversion(tc: hegel::TestCase) {
    use heiko_testing::openai::{draw_response_frames, wire_assistant_message};
    let message = tc.draw(wire_assistant_message());
    let mut driver = Attempt {
        processor: StreamProcessor::new(
            message.model.clone(),
            message.timestamp,
        ),
        grammar: Default::default(),
        blocks: Vec::new(),
    };
    let mut caller = Accumulator::new();
    let mut completed = 0;
    for frame in draw_response_frames(&tc, &message) {
        for event in driver.processor.push(&frame) {
            driver.record(&event).unwrap();
            if matches!(
                event,
                AssistantEvent::TextEnd { .. }
                    | AssistantEvent::ThinkingEnd { .. }
                    | AssistantEvent::ToolCallEnd { .. }
            ) {
                completed += 1;
            }
            assert_eq!(driver.blocks, message.content[..completed]);
            if let AssistantEvent::Done {
                ref response_id, ..
            } = event
            {
                assert_eq!(
                    completed_items(response_id.as_deref(), &driver.blocks),
                    response_items(&message)
                );
            }
            caller.push(event).unwrap();
        }
    }
    assert_eq!(caller.finish().unwrap(), message);
}

/// The three content events occupy exactly three credits even if the
/// controls arrive in the same read. A rejected batch keeps its bill.
#[test]
fn batching_preserves_order_and_terminal_usage_at_the_queue_bound() {
    use statig::blocking::IntoStateMachineExt as _;

    use super::{Effects, Input, Request};
    use crate::{
        retry::{
            AttemptBudget,
            Class,
            Delivery,
            TransportKind,
            activity::Activity,
        },
        ws::io::driver::queue::{QueueLimits, Queues, Ticket},
    };

    let frames = [
        json!({"type":"response.output_item.added","output_index":0,
            "item":{"type":"message","id":"m"}}),
        json!({"type":"response.output_text.delta","output_index":0,
            "content_index":0,"delta":"preview"}),
        json!({"type":"response.output_item.done","output_index":0,
            "item":{"type":"message","id":"m","content":[{"type":"output_text","text":"final"}]}}),
        json!({"type":"response.completed","response":{"id":"r","status":"completed",
            "usage":{"input_tokens":11,"output_tokens":7,"total_tokens":18}}}),
    ].map(|v| (v, 1));
    heiko_testing::block_on(async {
        for (credits, batch) in [(3, 1), (3, 2), (3, 4), (2, 4)] {
            let queues = Queues::new(QueueLimits {
                events_per_response: credits,
                ..QueueLimits::default()
            });
            let (events, mut inbox) = queues.channel(&Ticket::default());
            let budget = AttemptBudget::default();
            let activity = Activity::claim(
                budget.clone(),
                TransportKind::WebSocket,
                &queues.quota,
            )
            .unwrap();
            let mut request =
                Request::new(events, "m".into(), 0, false, activity)
                    .state_machine();
            request
                .handle_with_context(&Input::Sent(1), &mut Effects::default());
            for chunk in frames.chunks(batch) {
                request.handle_with_context(
                    &Input::Frames(chunk),
                    &mut Effects::default(),
                );
            }
            drop(request);
            budget.wait_for_idle().await;
            let mut answer = Accumulator::new();
            let mut seen = Vec::new();
            while let Some(event) = inbox.recv().await {
                answer.push(event.clone()).unwrap();
                seen.push(event);
            }
            let message = answer.finish().unwrap();
            assert_eq!((message.usage.input, message.usage.output), (11, 7));
            let record = &budget.history()[0];
            assert_eq!(record.response_bytes, 4);
            if credits == 3 {
                assert_eq!(record.delivery, Delivery::Completed);
                assert_eq!(seen.len(), 5);
                assert!(
                    matches!(&seen[2], AssistantEvent::TextDelta { delta, .. } if delta == "preview")
                );
                assert_eq!(message.text(), "final");
            } else {
                assert_eq!(record.delivery, Delivery::Accepted);
                assert_eq!(seen.len(), 2);
                assert!(
                    matches!(&seen[1], AssistantEvent::Error { class: Class::Fatal, message, .. } if message.contains("queue limit"))
                );
            }
            assert_eq!(budget.retry(Class::Retryable, 0.), None);
        }
    });
}

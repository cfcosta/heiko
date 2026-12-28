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

use serde_json::json;

use super::{Accumulator, AssistantEvent, Attempt, StreamProcessor};
use crate::{
    event::DoneReason,
    message::{AssistantBlock, ToolCall, Usage},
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
        accumulator: Accumulator::new(),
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
    assert_eq!(driver.accumulator.partial_arguments(), Some(""));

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
    let continuation = driver.accumulator.finish().unwrap();
    assert_eq!(continuation.content, [AssistantBlock::ToolCall(call)]);
    assert_eq!(continuation, caller.finish().unwrap());
}

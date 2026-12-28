use super::*;
use crate::{
    history::Transcript,
    message::{
        AssistantMessage,
        StopReason,
        ToolCall,
        ToolResultMessage,
        UserMessage,
    },
};

#[test]
fn incremental_input_skips_interrupted_pairs_across_appends_and_revisions() {
    let request = Settings::default();
    let mut steps = Steps::default();
    let mut history = Transcript::default();
    let call = |stop_reason| {
        Message::Assistant(AssistantMessage {
            content: vec![AssistantBlock::ToolCall(ToolCall {
                id: "call".into(),
                name: "read".into(),
                arguments: Map::new(),
                arguments_error: None,
            })],
            model: "m".into(),
            response_id: None,
            usage: Default::default(),
            stop_reason,
            error_message: None,
            timestamp: 0,
        })
    };
    let result = Message::ToolResult(ToolResultMessage {
        tool_call_id: "call".into(),
        tool_name: "read".into(),
        content: vec![InputBlock::text("output")],
        details: None,
        meter: None,
        is_error: false,
        timestamp: 0,
    });
    let user = Message::User(UserMessage {
        content: UserContent::Text("go".into()),
        timestamp: 0,
    });
    for reason in [StopReason::Error, StopReason::Aborted] {
        history.replace(vec![user.clone()]);
        for (row, expected) in [
            (call(reason), 1),
            (result.clone(), 1),
            (call(StopReason::ToolUse), 2),
            (result.clone(), 3),
        ] {
            history.push(row);
            let incremental =
                steps.payload(&request, Source::History(&history));
            assert_eq!(incremental.input.len(), expected);
            assert_eq!(
                serde_json::to_value(incremental).unwrap(),
                build_request_body(&request, &history)
            );
        }
    }
}

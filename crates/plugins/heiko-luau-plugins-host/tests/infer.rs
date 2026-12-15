//! What `infer` takes of an answer in a run hook (ADR 0050): only a
//! whole one. An answer that stopped with an error, was cut off at the
//! model's limit or called a tool is refused, in that order, with why,
//! as pi's compaction refuses a summary (`docs/reference/compaction.md`,
//! "Rejected summaries").

use heiko_ai::message::{AssistantBlock, StopReason};
use heiko_luau_plugins_host::infer::{Refused, answer_text};

#[test]
fn aborted_answer_without_error_message_is_refused() {
    use heiko_ai::message::{AssistantMessage, TextContent, Usage};
    let answer = AssistantMessage {
        content: vec![AssistantBlock::Text(TextContent {
            text: "partial".into(),
            text_signature: None,
        })],
        model: "gpt-5.5".into(),
        response_id: None,
        usage: Usage::default(),
        stop_reason: StopReason::Aborted,
        error_message: None,
        timestamp: 0,
    };
    assert_eq!(
        answer_text(&answer),
        Err(Refused {
            error: "Aborted".into(),
            reason: Some("error"),
        })
    );
}

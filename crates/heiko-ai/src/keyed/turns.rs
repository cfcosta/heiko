//! A transcript as the turns a provider accepts: every call with exactly
//! one result, right after the answer that made it.
//!
//! The same rules as [`crate::responses::input`]: an interrupted answer is
//! left out with its results, a call nobody answered is left out, and so is
//! a result nobody asked for.

use std::collections::{HashMap, HashSet};

use heiko_ai_types::providers::seller;

use crate::message::{AssistantBlock, Message, ToolResultMessage, UserContent};

pub(super) enum Turn<'a> {
    User(&'a UserContent),
    Answer {
        /// The answer without the calls that have no result.
        blocks: Vec<&'a AssistantBlock>,
        /// Written by a model of the provider that will read it.
        own: bool,
    },
    /// In the order of the calls.
    Results(Vec<&'a ToolResultMessage>),
}

pub(super) fn turns<'a>(model: &str, messages: &'a [Message]) -> Vec<Turn<'a>> {
    let mut out = Vec::with_capacity(messages.len());
    let mut rest = messages;
    while let Some((first, tail)) = rest.split_first() {
        rest = tail;
        let answer = match first {
            Message::User(user) => {
                out.push(Turn::User(&user.content));
                continue;
            }
            // Its answer was left out, or took another result.
            Message::ToolResult(_) => continue,
            Message::Assistant(answer) if answer.interrupted() => continue,
            Message::Assistant(answer) => answer,
        };
        // What the person said while the tools ran can lie between the
        // results. It goes after them: providers want the results first.
        let mut results = HashMap::new();
        for message in rest
            .iter()
            .take_while(|m| !matches!(m, Message::Assistant(_)))
        {
            if let Message::ToolResult(result) = message {
                results
                    .entry(result.tool_call_id.as_str())
                    .or_insert(result);
            }
        }
        let mut answered = Vec::new();
        let mut seen = HashSet::new();
        let blocks: Vec<_> = answer
            .content
            .iter()
            .filter(|block| match block {
                AssistantBlock::ToolCall(call) => {
                    let result = seen
                        .insert(call.id.as_str())
                        .then(|| results.get(call.id.as_str()))
                        .flatten();
                    answered.extend(result);
                    result.is_some()
                }
                _ => true,
            })
            .collect();
        out.push(Turn::Answer {
            blocks,
            own: seller(model) == seller(&answer.model),
        });
        if !answered.is_empty() {
            out.push(Turn::Results(answered));
        }
    }
    out
}

/// The text of a tool result, with what it cost when that is known.
pub(super) fn meter(result: &ToolResultMessage) -> Option<&str> {
    result.meter.as_deref().filter(|meter| !meter.is_empty())
}

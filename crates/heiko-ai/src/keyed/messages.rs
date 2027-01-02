//! Anthropic's Messages (`POST /messages`), which MiniMax answers too.

mod parser;

use heiko_ai_types::{ReasoningEffort, providers::SoldModel};
pub(super) use parser::MessagesParser;
use serde_json::{Map, Value, json};

use super::{
    Connection,
    turns::{Turn, meter, turns},
};
use crate::{
    message::{
        AssistantBlock,
        InputBlock,
        Message,
        ToolResultMessage,
        UserContent,
    },
    responses::request::Settings,
};

pub(super) const VERSION: &str = "2026-10-21";

/// heiko shortens old tool results to save context. Anthropic ties a
/// model's thinking to the exact conversation before it, and would refuse
/// the request. With this it leaves out the thinking that no longer fits.
pub(super) const BETA: &str = "thinking-binding-controls-2026-08-01";

/// The field is required. Answers are streamed, so a high limit costs
/// nothing until it is used.
const OUTPUT: u64 = 64_000;

/// Anthropic's own service, and not one that speaks the same format.
pub(super) fn native(connection: &Connection) -> bool {
    connection.provider == "anthropic"
}

pub(super) fn fields(
    connection: &Connection,
    settings: &Settings,
    model: &SoldModel,
) -> Map<String, Value> {
    let native = native(connection);
    let mut body = Map::new();
    let limit = settings
        .max_output_tokens
        .map_or(OUTPUT.min(model.output), u64::from);
    body.insert("model".into(), json!(model.id));
    body.insert("max_tokens".into(), json!(limit));
    body.insert("stream".into(), json!(true));
    if let Some(text) = super::instructions(settings, model) {
        body.insert("system".into(), json!(text));
    }
    if !settings.tools.is_empty() {
        let tools: Vec<Value> = settings
            .tools
            .iter()
            .map(|tool| {
                let mut value = json!({
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.parameters,
                });
                if native {
                    value["eager_input_streaming"] = json!(true);
                }
                value
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }
    let mut output = Map::new();
    if let Some(effort) = settings.reasoning.and_then(|e| model.effort(e)) {
        output.insert("effort".into(), json!(effort.as_str()));
    }
    if model.schema
        && let Some(format) = &settings.text_format
    {
        output.insert(
            "format".into(),
            json!({ "type": "json_schema", "schema": format["schema"] }),
        );
    }
    if !output.is_empty() {
        body.insert("output_config".into(), Value::Object(output));
    }
    if native {
        // Marks the end of the conversation, so the next turn reads all of
        // it from the cache.
        body.insert("cache_control".into(), json!({ "type": "ephemeral" }));
        if let Some(thinking) = thinking(settings, model, limit) {
            body.insert("thinking".into(), thinking);
        }
    }
    body
}

fn thinking(
    settings: &Settings,
    model: &SoldModel,
    limit: u64,
) -> Option<Value> {
    if !model.efforts.is_empty() {
        return Some(json!({
            "type": "adaptive",
            "display": "summarized",
            "block_binding": { "prefix_mismatch_behavior": "drop_block" },
        }));
    }
    // Models from before effort think in a number of tokens, or not at all.
    let budget = match settings.reasoning.filter(|_| model.budget)? {
        ReasoningEffort::None | ReasoningEffort::Minimal => return None,
        ReasoningEffort::Low => 2_048,
        ReasoningEffort::Medium => 8_192,
        ReasoningEffort::High => 16_384,
        ReasoningEffort::Xhigh | ReasoningEffort::Max => 32_768,
    }
    .min(limit / 2);
    (budget >= 1_024)
        .then(|| json!({ "type": "enabled", "budget_tokens": budget }))
}

pub(super) fn messages(
    settings: &Settings,
    model: &SoldModel,
    transcript: &[Message],
) -> Vec<Value> {
    let mut out: Vec<(&str, Vec<Value>)> = Vec::new();
    for turn in turns(&settings.model, transcript) {
        let (role, content) = match turn {
            Turn::User(content) => ("user", user(content, model)),
            Turn::Answer { blocks, own } => ("assistant", answer(&blocks, own)),
            Turn::Results(results) => {
                ("user", results.iter().map(|r| result(r, model)).collect())
            }
        };
        if content.is_empty() {
            continue;
        }
        // The roles alternate, and the results of a turn share a message.
        match out.last_mut() {
            Some((last, blocks)) if *last == role => blocks.extend(content),
            _ => out.push((role, content)),
        }
    }
    out.into_iter()
        .map(|(role, content)| json!({ "role": role, "content": content }))
        .collect()
}

/// Empty text is refused.
fn text(text: &str) -> Option<Value> {
    (!text.trim().is_empty()).then(|| json!({ "type": "text", "text": text }))
}

fn block(block: &InputBlock, model: &SoldModel) -> Option<Value> {
    match block {
        InputBlock::Text(part) => text(&part.text),
        InputBlock::Image(image) if model.images => Some(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": image.mime_type,
                "data": image.data,
            },
        })),
        InputBlock::Image(_) => text(super::UNSEEN_IMAGE),
    }
}

fn user(content: &UserContent, model: &SoldModel) -> Vec<Value> {
    match content {
        UserContent::Text(part) => text(part).into_iter().collect(),
        UserContent::Blocks(blocks) => {
            blocks.iter().filter_map(|b| block(b, model)).collect()
        }
    }
}

fn result(result: &ToolResultMessage, model: &SoldModel) -> Value {
    let content: Vec<Value> = result
        .content
        .iter()
        .filter_map(|b| block(b, model))
        .chain(meter(result).and_then(text))
        .collect();
    let mut value = json!({
        "type": "tool_result",
        "tool_use_id": call_id(&result.tool_call_id),
        "content": content,
    });
    if result.is_error {
        value["is_error"] = json!(true);
    }
    value
}

fn answer(blocks: &[&AssistantBlock], own: bool) -> Vec<Value> {
    blocks
        .iter()
        .filter_map(|block| match block {
            AssistantBlock::Text(part) => text(&part.text),
            // Only the one who wrote a thought can read its signature.
            AssistantBlock::Thinking(part) => {
                let signature =
                    part.thinking_signature.as_ref().filter(|_| own)?;
                Some(if part.redacted == Some(true) {
                    json!({ "type": "redacted_thinking", "data": signature })
                } else {
                    json!({
                        "type": "thinking",
                        "thinking": part.thinking,
                        "signature": signature,
                    })
                })
            }
            AssistantBlock::ToolCall(call) => Some(json!({
                "type": "tool_use",
                "id": call_id(&call.id),
                "name": call.name,
                "input": Value::Object(call.arguments.clone()),
            })),
        })
        .collect()
}

/// Ids hold only letters, digits, `_` and `-`.
fn call_id(id: &str) -> String {
    if super::plain_id(id, 64) {
        id.to_owned()
    } else {
        super::hashed_id(id, 64)
    }
}

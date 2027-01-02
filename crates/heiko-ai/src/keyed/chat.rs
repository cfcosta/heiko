//! Chat completions (`POST /chat/completions`), as the many providers that
//! answer it differ.

mod parser;

use std::collections::HashMap;

use heiko_ai_types::providers::SoldModel;
pub(super) use parser::ChatParser;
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

/// Google refuses a call that came without its thought signature, such as
/// one another provider's model made. This value, which it documents, tells
/// it not to check.
const NO_SIGNATURE: &str = "skip_thought_signature_validator";

/// Used when the run sets no limit. A server with none of its own often cuts
/// an answer at a few hundred tokens.
const OUTPUT: u64 = 32_000;

/// What providers do differently from each other.
#[derive(Clone, Copy)]
struct Habits {
    /// It refuses `stream_options`, and always reports usage.
    bare_stream: bool,
    /// It takes only call ids of nine letters and digits.
    short_ids: bool,
    /// It wants each call's `extra_content` back.
    signed_calls: bool,
}

impl Habits {
    fn of(provider: &str) -> Self {
        Self {
            bare_stream: provider == "mistral",
            short_ids: provider == "mistral",
            signed_calls: provider == "google",
        }
    }
}

pub(super) fn fields(
    connection: &Connection,
    settings: &Settings,
    model: &SoldModel,
) -> Map<String, Value> {
    let habits = Habits::of(&connection.provider);
    let mut body = Map::new();
    body.insert("model".into(), json!(model.id));
    body.insert("stream".into(), json!(true));
    if !habits.bare_stream {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    let limit = settings.max_output_tokens.map_or_else(
        || OUTPUT.min(model.output).min(model.context / 4),
        u64::from,
    );
    body.insert("max_tokens".into(), json!(limit));
    if !settings.tools.is_empty() {
        let tools: Vec<Value> = settings
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters,
                    },
                })
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }
    if let Some(effort) = settings.reasoning.and_then(|e| model.effort(e)) {
        body.insert("reasoning_effort".into(), json!(effort.as_str()));
    }
    if model.schema
        && let Some(format) = &settings.text_format
    {
        let mut schema = format.clone();
        if let Some(schema) = schema.as_object_mut() {
            schema.remove("type");
        }
        body.insert(
            "response_format".into(),
            json!({ "type": "json_schema", "json_schema": schema }),
        );
    }
    body
}

pub(super) fn messages(
    connection: &Connection,
    settings: &Settings,
    model: &SoldModel,
    transcript: &[Message],
) -> Vec<Value> {
    let habits = Habits::of(&connection.provider);
    let mut out = Vec::new();
    if let Some(text) = super::instructions(settings, model) {
        out.push(json!({ "role": "system", "content": text }));
    }
    let mut ids = HashMap::new();
    for turn in turns(&settings.model, transcript) {
        match turn {
            Turn::User(content) => out.push(json!({
                "role": "user",
                "content": user_content(content, model),
            })),
            Turn::Answer { blocks, own } => {
                ids.clear();
                out.extend(answer(&blocks, own, habits, model, &mut ids));
            }
            Turn::Results(results) => {
                for result in &results {
                    out.push(json!({
                        "role": "tool",
                        "tool_call_id": ids
                            .get(result.tool_call_id.as_str())
                            .unwrap_or(&result.tool_call_id),
                        "content": result_text(result, model),
                    }));
                }
                let images: Vec<Value> = results
                    .iter()
                    .flat_map(|result| &result.content)
                    .filter(|block| {
                        model.images && matches!(block, InputBlock::Image(_))
                    })
                    .map(|block| part(block, model))
                    .collect();
                // A tool message holds only text.
                if !images.is_empty() {
                    let mut content = vec![json!({
                        "type": "text",
                        "text": "The images the tools returned:",
                    })];
                    content.extend(images);
                    out.push(json!({ "role": "user", "content": content }));
                }
            }
        }
    }
    out
}

fn part(block: &InputBlock, model: &SoldModel) -> Value {
    match block {
        InputBlock::Text(text) => json!({ "type": "text", "text": text.text }),
        InputBlock::Image(image) if model.images => json!({
            "type": "image_url",
            "image_url": {
                "url": format!("data:{};base64,{}", image.mime_type, image.data),
            },
        }),
        InputBlock::Image(_) => {
            json!({ "type": "text", "text": super::UNSEEN_IMAGE })
        }
    }
}

fn user_content(content: &UserContent, model: &SoldModel) -> Value {
    match content {
        UserContent::Text(text) => json!(text),
        // Plain text is what every server takes.
        UserContent::Blocks(blocks)
            if !model.images
                || blocks.iter().all(|b| b.as_text().is_some()) =>
        {
            json!(plain(blocks, model))
        }
        UserContent::Blocks(blocks) => {
            blocks.iter().map(|block| part(block, model)).collect()
        }
    }
}

fn plain(blocks: &[InputBlock], model: &SoldModel) -> String {
    let lines: Vec<&str> = blocks
        .iter()
        .filter_map(|block| match block {
            InputBlock::Text(text) => Some(text.text.as_str()),
            InputBlock::Image(_) => {
                (!model.images).then_some(super::UNSEEN_IMAGE)
            }
        })
        .collect();
    lines.join("\n")
}

fn result_text(result: &ToolResultMessage, model: &SoldModel) -> String {
    let mut text = plain(&result.content, model);
    if let Some(meter) = meter(result) {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(meter);
    }
    if text.is_empty() {
        // Some servers refuse an empty result.
        "(no output)".clone_into(&mut text);
    }
    text
}

fn answer<'a>(
    blocks: &[&'a AssistantBlock],
    own: bool,
    habits: Habits,
    model: &SoldModel,
    ids: &mut HashMap<&'a str, String>,
) -> Option<Value> {
    let mut text = String::new();
    let mut thinking = String::new();
    let mut calls = Vec::new();
    // What the block before a call says belongs to it.
    let mut extra = None;
    for block in blocks {
        match block {
            AssistantBlock::Text(part) => text.push_str(&part.text),
            AssistantBlock::Thinking(part) if own => {
                thinking.push_str(&part.thinking);
                extra = part
                    .thinking_signature
                    .as_deref()
                    .and_then(parser::extra_content);
            }
            AssistantBlock::Thinking(_) => {}
            AssistantBlock::ToolCall(call) => {
                let id = call_id(&call.id, own, habits);
                let mut value = json!({
                    "id": id,
                    "type": "function",
                    "function": {
                        "name": call.name,
                        "arguments": Value::Object(call.arguments.clone())
                            .to_string(),
                    },
                });
                ids.insert(&call.id, id);
                if habits.signed_calls {
                    value["extra_content"] = extra.take().unwrap_or_else(
                        || json!({ "google": { "thought_signature": NO_SIGNATURE } }),
                    );
                }
                calls.push(value);
            }
        }
    }
    if text.is_empty() && calls.is_empty() {
        return None;
    }
    let mut out = json!({ "role": "assistant", "content": text });
    if let Some(field) = &model.thinking_field
        // These models refuse a call whose thinking is missing, and take
        // an empty one.
        && (!thinking.is_empty() || !calls.is_empty())
    {
        out[field] = json!(thinking);
    }
    if !calls.is_empty() {
        if text.is_empty() {
            out["content"] = Value::Null;
        }
        out["tool_calls"] = Value::Array(calls);
    }
    Some(out)
}

/// A provider's own ids go back as they came. Others can be of any shape.
fn call_id(id: &str, own: bool, habits: Habits) -> String {
    let (id, max) = if habits.short_ids {
        (id, 9)
    } else if own {
        return id.to_owned();
    } else {
        (id.split('|').next().unwrap_or(id), 40)
    };
    let fits = if habits.short_ids {
        id.len() == max && id.bytes().all(|b| b.is_ascii_alphanumeric())
    } else {
        super::plain_id(id, max)
    };
    if fits {
        id.to_owned()
    } else {
        super::hashed_id(id, max)
    }
}

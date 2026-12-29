//! A Luau plugin's context rewrite (ADR 0045): the transcript is offered
//! as a summary of its messages, and the plugin answers which to keep
//! and what to put between them. The rewrite is built here, so what the
//! loop checks of one holds: the last message stays, and every tool call
//! stays with its result.

use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::{
    context::estimate_message_tokens,
    plugin::{Rewrite, Slot},
};
use heiko_ai::message::{
    AssistantBlock,
    InputBlock,
    InputSource,
    Message,
    Timestamp,
    UserContent,
    UserMessage,
    text_of,
};
use serde::Deserialize;
use serde_json::{Value, json};

/// `transcript` as `rewrite_context` reads it: each message by its place
/// (from 1), its role, its whole text (ADR 0050, gap B: a transcript too
/// large for the VM is one no plugin can rewrite), its size in bytes,
/// the loop's estimate of its tokens, and, when it has images, how many
/// and its `parts`, its blocks in order.
/// An answer has its thinking, when it has any, and its calls, each with
/// its arguments, `order`, their names in the order the model gave them
/// (a Luau table keeps none), and `json`, the arguments as the model
/// wrote them; a result has its call, name and whether it went well.
pub fn summary(transcript: &[Message]) -> Value {
    transcript_slice(transcript, None, None)
}

/// `transcript` whole, as `ctx.transcript()` gives it: as
/// `rewrite_context` reads it ([`summary`]).
pub fn transcript(transcript: &[Message]) -> Value {
    transcript_slice(transcript, None, None)
}

/// A slice of `transcript` starting at 1-based `from` (default 1) and
/// taking at most `limit` messages, preserving each message's 1-based
/// `index` in the full transcript.
pub fn transcript_slice(
    transcript: &[Message],
    from: Option<usize>,
    limit: Option<usize>,
) -> Value {
    let start = from.unwrap_or(1).saturating_sub(1).min(transcript.len());
    let end = match limit {
        Some(n) => start.saturating_add(n).min(transcript.len()),
        None => transcript.len(),
    };
    let messages: Vec<Value> = transcript[start..end]
        .iter()
        .enumerate()
        .map(|(offset, message)| summarize_message(start + offset, message))
        .collect();
    Value::Array(messages)
}

fn summarize_message(at: usize, message: &Message) -> Value {
    let (mut out, images) = match message {
        Message::User(user) => (
            json!({ "text": user.content.text(), "source": match &user.source {
                InputSource::Person => "person",
                InputSource::Heiko => "heiko",
                InputSource::ContextArchive => "context_archive",
                InputSource::Background => "background",
                InputSource::Continuation(_) => "continuation",
                InputSource::Events(_) => "events",
            } }),
            match &user.content {
                UserContent::Text(_) => 0,
                UserContent::Blocks(blocks) => images(blocks),
            },
        ),
        Message::Assistant(assistant) => {
            let mut out = json!({
                "text": assistant.text(),
                "calls": assistant
                    .tool_calls()
                    .map(|call| json!({
                        "id": call.id,
                        "name": call.name,
                        "args": call.arguments,
                        "order": call.arguments.keys().collect::<Vec<_>>(),
                        "json": Value::Object(call.arguments.clone()).to_string(),
                    }))
                    .collect::<Vec<_>>(),
            });
            let thinking: Vec<&str> = assistant
                .content
                .iter()
                .filter_map(|block| match block {
                    AssistantBlock::Thinking(thinking) => {
                        Some(thinking.thinking.as_str())
                    }
                    _ => None,
                })
                .collect();
            if !thinking.is_empty() {
                out["thinking"] = json!(thinking.join("\n"));
                // Where the thinking sits among the text.
                out["parts"] = json!(
                    assistant
                        .content
                        .iter()
                        .filter_map(|block| match block {
                            AssistantBlock::Text(text) => {
                                Some(json!({ "text": text.text }))
                            }
                            AssistantBlock::Thinking(thinking) =>
                                Some(json!({ "thinking": thinking.thinking }),),
                            AssistantBlock::ToolCall(_) => None,
                        })
                        .collect::<Vec<_>>()
                );
            }
            (out, 0)
        }
        Message::ToolResult(result) => (
            json!({
                "text": text_of(&result.content),
                "call": result.tool_call_id,
                "name": result.tool_name,
                "ok": !result.is_error,
            }),
            images(&result.content),
        ),
    };
    let size = out["text"].as_str().map_or(0, str::len);
    // The host appends the input after plugin context, before images.
    // Preserve the complete text for compaction while allowing consumers
    // to isolate the speaker's words with Luau string.sub.
    if let Message::User(user) = message
        && let UserContent::Blocks(blocks) = &user.content
        && let Some(input) = blocks.iter().rev().find_map(InputBlock::as_text)
        && input.len() < size
    {
        out["input_start"] = json!(size - input.len() + 1);
    }
    out["index"] = json!(at + 1);
    out["role"] = json!(message.role());
    out["size"] = json!(size);
    out["tokens"] = json!(estimate_message_tokens(message));
    if images > 0 {
        out["images"] = json!(images);
        out["parts"] = json!(parts(message));
    }
    out
}

/// A message's blocks in order, `{ text }` or `{ image = true }`: where
/// its images sit among its text.
fn parts(message: &Message) -> Vec<Value> {
    let blocks = match message {
        Message::User(user) => match &user.content {
            UserContent::Text(text) => return vec![json!({ "text": text })],
            UserContent::Blocks(blocks) => blocks,
        },
        Message::ToolResult(result) => &result.content,
        Message::Assistant(_) => return Vec::new(),
    };
    blocks
        .iter()
        .map(|block| match block {
            InputBlock::Text(text) => json!({ "text": text.text }),
            InputBlock::Image(_) => json!({ "image": true }),
        })
        .collect()
}

/// How many of `blocks` are images.
fn images(blocks: &[InputBlock]) -> usize {
    blocks
        .iter()
        .filter(|block| matches!(block, InputBlock::Image(_)))
        .count()
}

/// The rewrite `answer` asks of `transcript`: `{ keep, insert,
/// drop_calls, texts, drops_conversation, details, says }`, as
/// `heiko.rewrite` makes it. `None` when it keeps everything and changes
/// nothing. Its details keep the plugin's name, its own details and what
/// it says it did.
///
/// `drop_calls` names calls that go with their results: an answer left
/// with neither text nor a call goes too. `texts`, each `{ index, text }`,
/// replaces the text of a person's message or a result, its images gone.
/// Neither touches the last message, nor the call it answers: the loop
/// takes no rewrite that does.
pub fn rebuild(
    transcript: &heiko_store::Transcript,
    answer: &Value,
    plugin: &str,
    now: Timestamp,
) -> Result<Option<Rewrite>, String> {
    if transcript.is_empty() {
        return Ok(None);
    }
    let proposal =
        Proposal::deserialize(answer).map_err(|error| error.to_string())?;
    let last = transcript.len() - 1;
    let index = |n: usize| {
        n.checked_sub(1)
            .filter(|&i| i <= last)
            .ok_or_else(|| format!("{n} is not a message"))
    };
    let mut keep: BTreeSet<usize> = proposal
        .keep
        .into_iter()
        .map(index)
        .collect::<Result<_, _>>()?;
    keep.insert(last);

    let mut inserts = BTreeMap::<usize, Vec<Slot>>::new();
    for Insert { before, text } in proposal.insert {
        // Inserting before any result means before its entire exchange.
        let at = transcript
            .exchange_at(index(before)?)
            .expect("in-range message")
            .rows()
            .start;
        inserts
            .entry(at)
            .or_default()
            .push(Slot::insert(Message::User(UserMessage::heiko(
                UserContent::Text(text),
                now,
            ))));
    }
    let mut replacements = BTreeMap::new();
    for Replacement { index: n, text } in proposal.texts.into_iter().flatten() {
        let at = index(n)?;
        if at == last {
            continue;
        }
        let mut message = transcript[at].clone();
        match &mut message {
            Message::User(user) => {
                user.content = UserContent::Text(text);
                user.source = InputSource::Heiko;
            }
            Message::ToolResult(result) => {
                result.content = vec![InputBlock::text(text)]
            }
            Message::Assistant(_) => {
                return Err(format!(
                    "message {n} is an answer. `texts` can replace only a person's message or a result"
                ));
            }
        }
        replacements.insert(at, Slot::insert(message));
    }
    let drop_calls = proposal.drop_calls.unwrap_or_default();
    let mut slots = Vec::new();
    for exchange in transcript.exchanges() {
        let group = exchange.rows();
        if let Some(notes) = inserts.remove(&group.start) {
            slots.extend(notes);
        }
        // Protect the final pair in its own exchange. An earlier turn
        // can legitimately have used the same provider ID.
        let protected = match &transcript[last] {
            Message::ToolResult(result) if group.contains(&last) => {
                Some(result.tool_call_id.as_str())
            }
            _ => None,
        };
        let drops = |id: &str| protected != Some(id) && drop_calls.contains(id);
        let mut remaining = group.clone().filter(|&i| {
            !matches!(&transcript[i], Message::ToolResult(result)
                if drops(&result.tool_call_id))
        });
        if !remaining.clone().any(|i| keep.contains(&i)) {
            continue;
        }
        if let Message::Assistant(assistant) = exchange.head()
            && exchange.calls().any(|pair| drops(&pair.call().id))
        {
            remaining.next();
            let mut answer = assistant.clone();
            answer.content.retain(|block| {
                !matches!(block, AssistantBlock::ToolCall(call)
                    if drops(&call.id))
            });
            if answer.content.iter().any(|block| {
                matches!(
                    block,
                    AssistantBlock::Text(_) | AssistantBlock::ToolCall(_)
                )
            }) {
                slots.push(Slot::insert(Message::Assistant(answer)));
            }
        }
        slots.extend(
            remaining.map(|i| replacements.remove(&i).unwrap_or(Slot::Keep(i))),
        );
    }
    if slots.len() == transcript.len()
        && slots.iter().all(|s| matches!(s, Slot::Keep(_)))
    {
        return Ok(None);
    }
    Ok(Some(Rewrite {
        slots,
        drops_conversation: proposal.drops_conversation,
        details: json!({"plugin":plugin,"details":proposal.details,"says":proposal.says,"body":proposal.body}),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    keep: Vec<usize>,
    #[serde(default)]
    insert: Vec<Insert>,
    texts: Option<Vec<Replacement>>,
    drop_calls: Option<BTreeSet<String>>,
    #[serde(default)]
    drops_conversation: bool,
    #[serde(default)]
    details: Value,
    says: Option<String>,
    #[serde(default)]
    body: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Insert {
    before: usize,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replacement {
    index: usize,
    text: String,
}

//! Bind streamed arguments to one unambiguous function call. A repeated
//! closing item must never produce a second invocation.

use std::{collections::HashSet, fmt};

use serde_json::Value;

use super::{Slot, StreamProcessor, output_index};
use crate::{
    event::AssistantEvent,
    message::ToolCall,
    responses::input::split_tool_call_id,
    wire_json,
};

/// Keep the original argument buffer until the terminal so the common
/// identical echo needs no second JSON parse or deep clone.
#[derive(Default)]
pub(super) struct Calls {
    seen: HashSet<Key>,
    closed: Vec<Closed>,
}

struct Closed {
    index: u64,
    id: String,
    name: String,
    arguments: String,
}

impl fmt::Debug for Calls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Calls")
            .field("closed", &self.closed.len())
            .finish_non_exhaustive()
    }
}

impl Calls {
    pub(super) fn has_calls(&self) -> bool {
        !self.closed.is_empty()
    }

    pub(super) fn record(
        &mut self,
        index: u64,
        call: &ToolCall,
        mut arguments: String,
        item: &Value,
    ) {
        // The item may have corrected a live preview.
        if let Some(actual) = item["arguments"].as_str()
            && actual != arguments
        {
            arguments.clear();
            arguments.push_str(actual);
        }
        self.closed.push(Closed {
            index,
            id: call.id.clone(),
            name: call.name.clone(),
            arguments,
        });
    }

    /// Compatible providers may omit output. If supplied, it must
    /// describe exactly the streamed functions at their wire positions.
    pub(super) fn matches_output(&self, output: Option<&Value>) -> bool {
        let Some(output) = output else { return true };
        let Some(items) = output.as_array() else {
            return self.closed.is_empty() && output.is_null();
        };
        let calls = items.iter().filter(|v| v["type"] == "function_call");
        calls.count() == self.closed.len()
            && self.closed.iter().all(|call| {
                usize::try_from(call.index)
                    .ok()
                    .and_then(|index| items.get(index))
                    .is_some_and(|item| call.matches(item))
            })
    }
}

impl Closed {
    fn matches(&self, item: &Value) -> bool {
        let (call_id, item_id) = split_tool_call_id(&self.id);
        item["type"] == "function_call"
            && item["name"] == self.name
            && item["call_id"] == call_id
            && match item_id {
                Some(id) => item["id"] == id,
                None => item.get("id").is_none(),
            }
            && item.get("status").is_none_or(|s| s == "completed")
            && item["arguments"].as_str().is_some_and(|actual| {
                actual == self.arguments
                    || matches!(
                        (wire_json::parse(actual), wire_json::parse(&self.arguments)),
                        (Ok(Value::Object(left)), Ok(Value::Object(right))) if left == right
                    )
            })
    }
}

#[derive(Debug, Hash, PartialEq, Eq)]
enum Key {
    Output(u64),
    Call(String),
    Item(String),
}

impl StreamProcessor {
    pub(super) fn validate_call(
        &mut self,
        frame: &Value,
        closing: bool,
    ) -> Result<(), &'static str> {
        let item = &frame["item"];
        let index = output_index(frame).ok_or("Missing tool output index")?;
        let call = id(&item["call_id"])?;
        let item_id = item.get("id").map(id).transpose()?;
        let name = item["name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
            .ok_or("Missing tool name")?;
        if closing {
            if item
                .get("status")
                .is_some_and(|status| status != "completed")
            {
                return Err("The function call was not completed");
            }
        } else if item.get("arguments").is_some_and(|args| !args.is_string()) {
            return Err("Invalid initial function arguments");
        }

        if let Some((wire, slot)) = &self.active
            && *wire == index
        {
            let Slot::ToolCall {
                id, name: opened, ..
            } = slot
            else {
                return Err("Tool output index already in use");
            };
            if !closing
                || opened != name
                || split_tool_call_id(id) != (call, item_id)
            {
                return Err("The function call changed identity");
            }
            return Ok(());
        }

        // Some compatible providers send only output_item.done. Reserve
        // identity on the first item, regardless of which envelope it uses.
        let seen = &mut self.calls.seen;
        if !seen.insert(Key::Output(index))
            || !seen.insert(Key::Call(call.to_owned()))
            || item_id.is_some_and(|id| !seen.insert(Key::Item(id.to_owned())))
        {
            return Err("Repeated function call identifier or output index");
        }
        Ok(())
    }

    /// A final argument string can replace the preview. Only an unsent
    /// suffix is a new delta, so live previews never repeat a prefix.
    pub(super) fn arguments(
        &mut self,
        frame: &Value,
        closing: bool,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<(), &'static str> {
        let Some((
            wire,
            Slot::ToolCall {
                id,
                name,
                index,
                raw_args,
            },
        )) = &mut self.active
        else {
            return Err("Function arguments without a matching call");
        };
        if output_index(frame) != Some(*wire) {
            return Err("Function arguments without a matching call");
        }
        let field = if closing { "arguments" } else { "delta" };
        let text = frame[field]
            .as_str()
            .ok_or("Invalid or misdirected function arguments")?;
        let (call, item) = split_tool_call_id(id);
        if frame.get("call_id").is_some_and(|value| value != call)
            || frame
                .get("name")
                .is_some_and(|value| value != name.as_str())
            || frame.get("item_id").is_some_and(|value| {
                !value.is_string() || value.as_str() != item
            })
        {
            return Err("Invalid or misdirected function arguments");
        }
        let fragment = if closing {
            let Some(suffix) = text.strip_prefix(raw_args.as_str()) else {
                text.clone_into(raw_args);
                return Ok(());
            };
            if suffix.is_empty() {
                return Ok(());
            }
            suffix
        } else {
            text
        };
        raw_args.push_str(fragment);
        out.push(AssistantEvent::ToolCallDelta {
            index: *index,
            delta: fragment.to_owned(),
        });
        Ok(())
    }
}

fn id(value: &Value) -> Result<&str, &'static str> {
    value
        .as_str()
        .filter(|id| !id.trim().is_empty() && !id.contains('|'))
        .ok_or("Missing or ambiguous function call identifier")
}

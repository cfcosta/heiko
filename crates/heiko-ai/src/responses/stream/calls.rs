//! Bind streamed arguments to one unambiguous function call. A repeated
//! closing item must never produce a second invocation.

use serde_json::Value;

use super::{Slot, StreamProcessor, output_index};
use crate::responses::input::split_tool_call_id;

#[derive(Debug, Hash, PartialEq, Eq)]
pub(super) enum Key {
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

        if let Some(slot) = self.slots.get(&index) {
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
        let seen = &mut self.calls;
        if !seen.insert(Key::Output(index))
            || !seen.insert(Key::Call(call.to_owned()))
            || item_id.is_some_and(|id| !seen.insert(Key::Item(id.to_owned())))
        {
            return Err("Repeated function call identifier or output index");
        }
        Ok(())
    }

    pub(super) fn validate_fragment(
        &self,
        frame: &Value,
        field: &str,
    ) -> Result<(), &'static str> {
        let Some(Slot::ToolCall { id, name, .. }) =
            output_index(frame).and_then(|index| self.slots.get(&index))
        else {
            return Err("Function arguments without a matching call");
        };
        let (call, item) = split_tool_call_id(id);
        if !frame[field].is_string()
            || frame.get("call_id").is_some_and(|value| value != call)
            || frame.get("name").is_some_and(|value| value != name)
            || frame.get("item_id").is_some_and(|value| {
                !value.is_string() || value.as_str() != item
            })
        {
            return Err("Invalid or misdirected function arguments");
        }
        Ok(())
    }
}

fn id(value: &Value) -> Result<&str, &'static str> {
    value
        .as_str()
        .filter(|id| !id.trim().is_empty() && !id.contains('|'))
        .ok_or("Missing or ambiguous function call identifier")
}

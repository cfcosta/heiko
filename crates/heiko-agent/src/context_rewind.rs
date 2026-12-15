//! Cache-preserving CLM context rewind plugin (`tools.context_rewind`).
//!
//! When the model hits a dead end after several turns, it can call
//! `context_rewind({ keep_turns, notes })` to rewind the live transcript back
//! to turn `keep_turns` (preserving the prompt-cache prefix byte-for-byte),
//! archive all rewound turns losslessly into `heiko-artifacts` (via the
//! runner's `apply_rewrite` archival hook), and append a single CLM
//! `role=notes` turn carrying the verified lessons learned.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::{
    context_mirror::rewind_to_turn,
    error::{PluginError, ToolError},
    plugin::{ContextView, Plugin, PluginCtx, PluginRun, Rewrite, RunPlan},
    tool::{AgentTool, Exposure, ToolCtx, ToolOutput},
};

/// Plugin name recorded on `ContextRewritten` events emitted by
/// [`ContextRewindPlugin`].
pub const PLUGIN_NAME: &str = "heiko-context-rewind";

/// Tool name exposed to the model / `codemode`.
pub const TOOL_NAME: &str = "context_rewind";

#[derive(Debug, Clone)]
struct PendingRewind {
    keep_turns: usize,
    notes: String,
}

/// Plugin that registers `context_rewind` and applies queued rewinds at the
/// next turn seam (`rewrite_context`).
#[derive(Debug, Clone, Default)]
pub struct ContextRewindPlugin;

impl ContextRewindPlugin {
    pub fn new() -> Self {
        Self
    }
}

struct ContextRewindRun {
    pending: Arc<Mutex<Option<PendingRewind>>>,
}

#[async_trait]
impl Plugin for ContextRewindPlugin {
    fn name(&self) -> &str {
        PLUGIN_NAME
    }

    async fn start(
        &self,
        plan: &mut RunPlan,
        _ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        let pending = Arc::new(Mutex::new(None));
        plan.add_tool(Arc::new(ContextRewindTool {
            pending: pending.clone(),
            parameters: context_rewind_parameters(),
        }));
        Ok(Box::new(ContextRewindRun { pending }))
    }
}

#[async_trait]
impl PluginRun for ContextRewindRun {
    async fn rewrite_context(
        &mut self,
        view: &ContextView<'_>,
        ctx: &PluginCtx,
    ) -> Result<Option<Rewrite>, PluginError> {
        let Some(req) = self.pending.lock().expect("not poisoned").take()
        else {
            return Ok(None);
        };
        let outcome = match rewind_to_turn(
            view.transcript,
            req.keep_turns,
            &req.notes,
            ctx.now(),
        ) {
            Ok(outcome) => outcome,
            Err(_) => return Ok(None),
        };
        Ok(Some(Rewrite {
            messages: outcome.messages,
            details: json!({
                "kind": "context_rewind",
                "kept_turns": outcome.kept_turns,
                "dropped_turns": outcome.dropped_indices.len(),
            }),
            drops_conversation: true,
        }))
    }
}

fn context_rewind_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "keep_turns": {
                "type": "integer",
                "minimum": 1,
                "description": "Number of leading turns (1-based) to keep untouched so the prompt cache prefix is preserved."
            },
            "notes": {
                "type": "string",
                "description": "Concise verified lessons/facts learned from the rewound turns, appended as a CLM role=notes turn."
            }
        },
        "required": ["keep_turns", "notes"],
        "additionalProperties": false
    })
}

struct ContextRewindTool {
    pending: Arc<Mutex<Option<PendingRewind>>>,
    parameters: Value,
}

#[async_trait]
impl AgentTool for ContextRewindTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn description(&self) -> &str {
        "Rewind the working transcript back to `keep_turns` at the end of this \
         turn (preserving the prompt cache prefix byte-for-byte), archive the \
         rewound turns losslessly into a searchable `art:<id>` artifact, and \
         append `notes` as a single CLM `role=notes` turn. Use after a dead-end \
         branch to drop noise without losing verified findings."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn exposure(&self) -> Exposure {
        Exposure::Direct
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let Some(keep_turns) = args["keep_turns"]
            .as_u64()
            .filter(|&n| n >= 1)
            .map(|n| n as usize)
        else {
            return Err("keep_turns must be a positive integer (>= 1)".into());
        };
        let Some(notes) = args["notes"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err("notes must be a non-empty string".into());
        };
        *self.pending.lock().expect("not poisoned") = Some(PendingRewind {
            keep_turns,
            notes: notes.to_owned(),
        });
        let body = json!({
            "scheduled": true,
            "keep_turns": keep_turns,
        });
        Ok(ToolOutput {
            structured: Some(body),
            ..ToolOutput::text(format!(
                "Scheduled cache-preserving context rewind to turn {keep_turns} \
                 with distilled notes (takes effect before the next turn)."
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use heiko_ai::message::{
        AssistantBlock,
        AssistantMessage,
        InputBlock,
        Message,
        StopReason,
        ToolCall,
        ToolResultMessage,
        Usage,
        UserContent,
        UserMessage,
    };

    use super::*;

    fn user(text: &str) -> Message {
        Message::User(UserMessage {
            content: UserContent::Text(text.to_owned()),
            timestamp: 1,
        })
    }

    fn assistant_call(id: &str) -> Message {
        Message::Assistant(AssistantMessage {
            content: vec![AssistantBlock::ToolCall(ToolCall {
                id: id.to_owned(),
                name: "read".to_owned(),
                arguments: serde_json::Map::new(),
                arguments_error: None,
            })],
            model: "test".into(),
            response_id: None,
            usage: Usage::default(),
            stop_reason: StopReason::ToolUse,
            error_message: None,
            timestamp: 2,
        })
    }

    fn tool_res(id: &str) -> Message {
        Message::ToolResult(ToolResultMessage {
            tool_call_id: id.to_owned(),
            tool_name: "read".to_owned(),
            content: vec![InputBlock::text("ok")],
            details: None,
            meter: None,
            is_error: false,
            timestamp: 3,
        })
    }

    #[test]
    fn rewind_snaps_past_tool_pair_and_preserves_prefix_byte_for_byte() {
        let msgs = vec![
            user("turn 1"),
            assistant_call("c1"),
            tool_res("c1"),
            assistant_call("c2"),
            tool_res("c2"),
        ];
        // Requesting keep_turns = 2 lands right on tool_res("c1"), so it must
        // snap back to 1, drop [1, 2], insert the notes turn, and keep the
        // trailing active exchange [3, 4].
        let out = rewind_to_turn(&msgs, 2, "learned X", 99).unwrap();
        assert_eq!(out.kept_turns, 1);
        assert_eq!(out.dropped_indices, vec![1, 2]);
        assert_eq!(out.messages.len(), 4);
        assert_eq!(out.messages[0], msgs[0]);
        assert_eq!(out.messages[2], msgs[3]);
        assert_eq!(out.messages[3], msgs[4]);
        let rendered = crate::context_mirror::render_transcript(&out.messages);
        assert!(rendered.contains("role=notes"), "{rendered}");
        assert!(rendered.contains("learned X"), "{rendered}");
    }
}

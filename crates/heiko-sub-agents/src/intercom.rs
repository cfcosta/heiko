//! Parallel sub-agent intercom: lightweight, in-memory coordination scoped per
//! parent [`RunId`] so sibling sub-agents can inspect each other's status and
//! exchange short messages without stepping on each other.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use heiko_agent::{
    error::ToolError,
    tool::{AgentTool, ExecutionMode, Exposure, RunId, ToolCtx, ToolOutput},
};
use serde_json::{Value, json};

use crate::{SiblingInfo, SubAgents};

/// Tool name for sibling sub-agent coordination.
pub const INTERCOM: &str = "intercom";

/// Maximum messages retained per parent run's intercom bus.
pub const MAX_INTERCOM_MESSAGES: usize = 64;

/// Maximum UTF-8 byte length of a single intercom message body.
pub const MAX_INTERCOM_MESSAGE_BYTES: usize = 2048;

/// Maximum parent-run buses kept in memory before evicting the stalest bus.
const MAX_PARENT_BUSES: usize = 64;

/// Maximum characters shown for a sibling's `task` summary in `list`.
const MAX_TASK_SUMMARY_CHARS: usize = 160;

/// Broadcast target sentinel for `send`.
const ALL_RECIPIENT: &str = "all";

const ONLY_SUBAGENTS_INTERCOM: &str = "intercom is only for sibling sub-agents spawned under a parent run; use \
     poll_subagents, steer_subagent, or stop_subagent from the parent run.";

/// Target of an intercom message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recipient {
    /// Broadcast to every sibling under the same parent run (excluding sender).
    All,
    /// Targeted to one sibling sub-agent under the same parent run.
    Sibling(RunId),
}

impl Recipient {
    pub fn as_str(&self) -> &str {
        match self {
            Self::All => ALL_RECIPIENT,
            Self::Sibling(run) => run.0.as_ref(),
        }
    }
}

/// One message posted on a parent run's intercom bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntercomMessage {
    pub seq: u64,
    pub from: RunId,
    pub to: Recipient,
    pub message: String,
}

impl IntercomMessage {
    /// Whether `reader` should receive this message.
    ///
    /// Senders do not receive their own broadcasts, and targeted messages are
    /// visible only to their intended recipient.
    pub fn is_visible_to(&self, reader: &RunId) -> bool {
        if self.from == *reader {
            return false;
        }
        match &self.to {
            Recipient::All => true,
            Recipient::Sibling(target) => target == reader,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "seq": self.seq,
            "from": self.from.0.as_ref(),
            "to": self.to.as_str(),
            "message": self.message,
        })
    }
}

struct ParentBus {
    next_seq: u64,
    messages: VecDeque<IntercomMessage>,
    cursors: HashMap<RunId, u64>,
    last_touch: u64,
}

impl ParentBus {
    fn new(touch: u64) -> Self {
        Self {
            next_seq: 1,
            messages: VecDeque::new(),
            cursors: HashMap::new(),
            last_touch: touch,
        }
    }
}

#[derive(Default)]
struct IntercomState {
    touch_clock: u64,
    buses: HashMap<RunId, ParentBus>,
}

impl IntercomState {
    fn tick(&mut self) -> u64 {
        self.touch_clock = self.touch_clock.saturating_add(1);
        self.touch_clock
    }

    fn bus_mut(&mut self, parent: &RunId) -> &mut ParentBus {
        let touch = self.tick();
        if !self.buses.contains_key(parent)
            && self.buses.len() >= MAX_PARENT_BUSES
            && let Some(oldest) = self
                .buses
                .iter()
                .min_by_key(|(_, bus)| bus.last_touch)
                .map(|(id, _)| id.clone())
        {
            self.buses.remove(&oldest);
        }
        let bus = self
            .buses
            .entry(parent.clone())
            .or_insert_with(|| ParentBus::new(touch));
        bus.last_touch = touch;
        bus
    }
}

/// Parent-scoped in-memory coordination bus shared across sibling sub-agents.
/// Clones share the same underlying state.
#[derive(Clone, Default)]
pub struct Intercom(Arc<Mutex<IntercomState>>);

impl Intercom {
    pub fn new() -> Self {
        Self::default()
    }

    /// Posts `message` from `from` to `to` on `parent`'s bus, retaining at most
    /// [`MAX_INTERCOM_MESSAGES`] recent messages.
    pub fn send(
        &self,
        parent: &RunId,
        from: &RunId,
        to: Recipient,
        message: String,
    ) -> IntercomMessage {
        let mut state = self.0.lock().expect("not poisoned");
        let bus = state.bus_mut(parent);
        let seq = bus.next_seq;
        bus.next_seq = bus.next_seq.saturating_add(1);
        let entry = IntercomMessage {
            seq,
            from: from.clone(),
            to,
            message,
        };
        bus.messages.push_back(entry.clone());
        while bus.messages.len() > MAX_INTERCOM_MESSAGES {
            bus.messages.pop_front();
        }
        entry
    }

    /// Reads messages visible to `reader` on `parent`'s bus with `seq > after`,
    /// where `after` is `since_seq` if given or `reader`'s stored cursor
    /// otherwise. Advances `reader`'s cursor monotonically and returns
    /// `(cursor, messages)`.
    pub fn read(
        &self,
        parent: &RunId,
        reader: &RunId,
        since_seq: Option<u64>,
    ) -> (u64, Vec<IntercomMessage>) {
        let mut state = self.0.lock().expect("not poisoned");
        let Some(bus) = state.buses.get_mut(parent) else {
            return (0, Vec::new());
        };
        let prev_cursor = bus.cursors.get(reader).copied().unwrap_or(0);
        let after = since_seq.unwrap_or(prev_cursor);
        let messages: Vec<IntercomMessage> = bus
            .messages
            .iter()
            .filter(|msg| msg.seq > after && msg.is_visible_to(reader))
            .cloned()
            .collect();
        let next_cursor = messages
            .last()
            .map(|msg| prev_cursor.max(msg.seq))
            .unwrap_or(prev_cursor);
        bus.cursors.insert(reader.clone(), next_cursor);
        (next_cursor, messages)
    }

    /// Number of unread messages visible to `reader` on `parent`'s bus.
    pub fn unread_count(&self, parent: &RunId, reader: &RunId) -> usize {
        let state = self.0.lock().expect("not poisoned");
        let Some(bus) = state.buses.get(parent) else {
            return 0;
        };
        let cursor = bus.cursors.get(reader).copied().unwrap_or(0);
        bus.messages
            .iter()
            .filter(|msg| msg.seq > cursor && msg.is_visible_to(reader))
            .count()
    }
}

fn intercom_description() -> &'static str {
    "Coordinate with sibling sub-agents spawned under the same parent run. \
     Use `action: \"list\"` to inspect siblings (`run_id`, `title`, `task`, \
     `status`, `unread_count`), `action: \"send\"` to post a short message to \
     a sibling `run_id` or `\"all\"`, and `action: \"read\"` to read messages \
     addressed to this run (or `\"all\"`) since `since_seq` (or the last read)."
}

fn intercom_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": ["list", "send", "read"],
                "description": "Operation: `list` siblings, `send` a message, or `read` incoming messages."
            },
            "to": {
                "type": "string",
                "description": "For `send`: target sibling `run_id` or `\"all\"` to broadcast."
            },
            "message": {
                "type": "string",
                "description": "For `send`: short coordination message (truncated if over 2048 bytes)."
            },
            "since_seq": {
                "type": "integer",
                "minimum": 0,
                "description": "For `read`: return messages with `seq > since_seq`; omit to read since this run's cursor."
            }
        },
        "required": ["action"],
        "additionalProperties": false
    })
}

/// Truncates `text` to at most `max_bytes` on a UTF-8 character boundary.
fn truncate_utf8(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

/// Collapses whitespace into a compact single-line summary for `list`.
fn summarize_task(task: &str) -> String {
    let single_line: String =
        task.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let head: String = chars.by_ref().take(MAX_TASK_SUMMARY_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn format_sibling_line(sibling: &SiblingInfo, unread: usize) -> String {
    let label = match &sibling.title {
        Some(title) => format!("{} ({title})", sibling.run.0),
        None => sibling.run.0.to_string(),
    };
    let task = summarize_task(&sibling.task);
    format!("- {label} [{}] ({unread} unread) — {task}", sibling.status)
}

/// Sibling sub-agent intercom tool (`Exposure::Direct`, callable from both the
/// model and Luau `codemode`).
pub struct IntercomTool {
    agents: SubAgents,
    intercom: Intercom,
    parameters: Value,
}

impl IntercomTool {
    pub fn new(agents: SubAgents, intercom: Intercom) -> Self {
        Self {
            agents,
            intercom,
            parameters: intercom_parameters(),
        }
    }

    fn handle_list(&self, parent: &RunId, caller: &RunId) -> ToolOutput {
        let siblings = self.agents.siblings_of(parent, caller);
        let self_unread = self.intercom.unread_count(parent, caller);
        let mut sibling_rows = Vec::with_capacity(siblings.len());
        let mut lines = Vec::with_capacity(siblings.len() + 1);
        for sibling in &siblings {
            let unread = self.intercom.unread_count(parent, &sibling.run);
            sibling_rows.push(json!({
                "run_id": sibling.run.0.as_ref(),
                "title": sibling.title,
                "task": summarize_task(&sibling.task),
                "status": sibling.status,
                "unread_count": unread,
            }));
            lines.push(format_sibling_line(sibling, unread));
        }
        let text = if lines.is_empty() {
            format!(
                "No sibling sub-agents under this parent run ({self_unread} unread for you)."
            )
        } else {
            format!(
                "Siblings ({}, {self_unread} unread for you):\n{}",
                lines.len(),
                lines.join("\n")
            )
        };
        ToolOutput {
            structured: Some(json!({
                "action": "list",
                "self_run_id": caller.0.as_ref(),
                "unread_count": self_unread,
                "siblings": sibling_rows,
            })),
            ..ToolOutput::text(text)
        }
    }

    fn handle_send(
        &self,
        parent: &RunId,
        caller: &RunId,
        args: &Value,
    ) -> Result<ToolOutput, ToolError> {
        let to_raw = args["to"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ToolError::from(
                    "`to` must be a non-empty sibling run_id or \"all\"",
                )
            })?;
        let message_raw = args["message"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ToolError::from("`message` must be a non-empty string")
            })?;
        let recipient = if to_raw == ALL_RECIPIENT {
            Recipient::All
        } else {
            let target = RunId(to_raw.into());
            if target == *caller {
                return Err(
                    "cannot send an intercom message to yourself".into()
                );
            }
            if !self.agents.has_sibling(parent, &target) {
                return Err(format!(
                    "unknown sibling run_id `{to_raw}` under this parent run"
                )
                .into());
            }
            Recipient::Sibling(target)
        };
        let (message, truncated) =
            truncate_utf8(message_raw, MAX_INTERCOM_MESSAGE_BYTES);
        let posted = self.intercom.send(parent, caller, recipient, message);
        let text = format!(
            "Sent intercom message #{} to {}.",
            posted.seq,
            posted.to.as_str()
        );
        Ok(ToolOutput {
            structured: Some(json!({
                "action": "send",
                "seq": posted.seq,
                "from": posted.from.0.as_ref(),
                "to": posted.to.as_str(),
                "truncated": truncated,
            })),
            ..ToolOutput::text(text)
        })
    }

    fn handle_read(
        &self,
        parent: &RunId,
        caller: &RunId,
        args: &Value,
    ) -> Result<ToolOutput, ToolError> {
        let since_seq = match args.get("since_seq") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_u64().ok_or_else(|| {
                ToolError::from("`since_seq` must be a non-negative integer")
            })?),
        };
        let (cursor, messages) = self.intercom.read(parent, caller, since_seq);
        let rows: Vec<Value> =
            messages.iter().map(IntercomMessage::to_json).collect();
        let text = if messages.is_empty() {
            "No new intercom messages.".to_owned()
        } else {
            messages
                .iter()
                .map(|msg| {
                    format!(
                        "#{} [{} -> {}]: {}",
                        msg.seq,
                        msg.from.0,
                        msg.to.as_str(),
                        msg.message
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        Ok(ToolOutput {
            structured: Some(json!({
                "action": "read",
                "cursor": cursor,
                "messages": rows,
            })),
            ..ToolOutput::text(text)
        })
    }
}

#[async_trait]
impl AgentTool for IntercomTool {
    fn name(&self) -> &str {
        INTERCOM
    }

    fn description(&self) -> &str {
        intercom_description()
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Parallel
    }

    fn exposure(&self) -> Exposure {
        Exposure::Direct
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let Some(parent) = self.agents.parent_of(&ctx.run) else {
            return Err(ONLY_SUBAGENTS_INTERCOM.into());
        };
        let action = args["action"].as_str().unwrap_or_default();
        match action {
            "list" => Ok(self.handle_list(&parent, &ctx.run)),
            "send" => self.handle_send(&parent, &ctx.run, &args),
            "read" => self.handle_read(&parent, &ctx.run, &args),
            _ => Err("`action` must be one of \"list\", \"send\", or \"read\""
                .into()),
        }
    }
}

/// Refusing counterpart of [`IntercomTool`] registered on parent/main runs so
/// main and sub-agent tool catalogs stay byte-identical for prompt caching
/// (ADR 0022).
pub struct RefusingIntercom {
    parameters: Value,
}

impl Default for RefusingIntercom {
    fn default() -> Self {
        Self::new()
    }
}

impl RefusingIntercom {
    pub fn new() -> Self {
        Self {
            parameters: intercom_parameters(),
        }
    }
}

#[async_trait]
impl AgentTool for RefusingIntercom {
    fn name(&self) -> &str {
        INTERCOM
    }

    fn description(&self) -> &str {
        intercom_description()
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Parallel
    }

    fn exposure(&self) -> Exposure {
        Exposure::Direct
    }

    async fn call(
        &self,
        _args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Err(ONLY_SUBAGENTS_INTERCOM.into())
    }
}

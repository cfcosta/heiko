//! Transcript types.
//!
//! The serde shape mirrors pi's JSON (`packages/ai/src/types.ts`):
//! messages are tagged by `role`, content blocks by `type`, and field
//! names are camelCase. Only the OpenAI Responses subset is kept.

pub mod history;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

/// Milliseconds since the Unix epoch.
pub type Timestamp = u64;

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "role", rename_all = "camelCase")]
pub enum Message {
    #[n(0)]
    User(#[n(0)] UserMessage),
    #[n(1)]
    Assistant(#[n(0)] AssistantMessage),
    #[n(2)]
    ToolResult(#[n(0)] ToolResultMessage),
}

impl Message {
    /// The value of the `role` tag.
    pub fn role(&self) -> &'static str {
        match self {
            Self::User(_) => "user",
            Self::Assistant(_) => "assistant",
            Self::ToolResult(_) => "toolResult",
        }
    }
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct UserMessage {
    #[n(0)]
    pub content: UserContent,
    #[n(1)]
    pub timestamp: Timestamp,
    /// Who supplied this input. The inference role is always `user`.
    #[serde(default, skip_serializing_if = "InputSource::is_person")]
    #[n(2)]
    pub source: InputSource,
}

/// Presentation of a committed input, independent of its wording.
/// Provider inputs without host metadata are ordinary user messages.
#[derive(
    Debug,
    Clone,
    Default,
    Eq,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "camelCase")]
pub enum InputSource {
    #[default]
    #[n(0)]
    Person,
    #[n(1)]
    Heiko,
    /// The caller already displays the outcome on the tool card.
    #[n(2)]
    Background,
    /// A plugin asked the model to continue after a reply.
    #[n(3)]
    Continuation(#[n(0)] String),
    /// The host delivered a batch to a named agent's inbox session.
    #[n(4)]
    Events(#[n(0)] Box<EventCard>),
    /// The runner recorded where to recover material removed by a context edit.
    #[n(5)]
    ContextArchive,
}

/// The model reads the payload. The archive and phone receive a bounded
/// delivery receipt with enough information to identify the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventInput {
    pub text: String,
    pub card: EventCard,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct EventCard {
    #[n(0)]
    pub span: String,
    #[n(1)]
    pub events: Vec<EventPreview>,
    #[n(2)]
    pub omitted: usize,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct EventPreview {
    #[n(0)]
    pub kind: EventKind,
    #[n(1)]
    pub trigger: String,
    #[n(2)]
    pub id: String,
    #[n(3)]
    pub time: String,
}

/// Public event provenance excludes the hop count used when delegating.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum EventKind {
    #[n(0)]
    Schedule,
    #[n(1)]
    Command,
    #[n(2)]
    Poll,
    #[n(3)]
    Mcp,
    #[n(4)]
    Message,
    #[n(5)]
    Answer,
    #[n(6)]
    Scheduled,
    #[n(7)]
    Change,
    /// What was said in the chat of an app.
    #[n(8)]
    App,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Schedule => "schedule",
            Self::Command => "command",
            Self::Poll => "poll",
            Self::Mcp => "mcp",
            Self::Message => "message",
            Self::Answer => "answer",
            Self::Scheduled => "scheduled",
            Self::Change => "change",
            Self::App => "app",
        }
    }
}

impl EventCard {
    pub fn count(&self) -> usize {
        self.events.len().saturating_add(self.omitted)
    }
}

impl InputSource {
    fn is_person(&self) -> bool {
        matches!(self, Self::Person)
    }
}

impl UserMessage {
    /// Generated input in the provider's user role.
    pub fn heiko(content: UserContent, timestamp: Timestamp) -> Self {
        Self {
            content,
            timestamp,
            source: InputSource::Heiko,
        }
    }

    pub fn new(content: UserContent, timestamp: Timestamp) -> Self {
        Self {
            content,
            timestamp,
            source: InputSource::Person,
        }
    }
}

/// A user message's content: a plain string or a list of blocks.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(untagged)]
pub enum UserContent {
    #[n(0)]
    Text(#[n(0)] String),
    #[n(1)]
    Blocks(#[n(0)] Vec<InputBlock>),
}

impl UserContent {
    /// The content's text, one block a line; images leave nothing.
    pub fn text(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Blocks(blocks) => text_of(blocks),
        }
    }
}

/// A block a user message or a tool result can hold.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum InputBlock {
    #[n(0)]
    Text(#[n(0)] TextContent),
    #[n(1)]
    Image(#[n(0)] ImageContent),
}

impl InputBlock {
    /// A plain text block without provider replay signature metadata.
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(TextContent {
            text: text.into(),
            text_signature: None,
        })
    }

    /// The block's text, if it is text.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(&text.text),
            Self::Image(_) => None,
        }
    }
}

/// The text of `blocks`, one block a line; images leave nothing.
pub fn text_of(blocks: &[InputBlock]) -> String {
    blocks
        .iter()
        .filter_map(InputBlock::as_text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// A block an assistant message can hold.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AssistantBlock {
    #[n(0)]
    Text(#[n(0)] TextContent),
    #[n(1)]
    Thinking(#[n(0)] ThinkingContent),
    #[n(2)]
    ToolCall(#[n(0)] ToolCall),
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "camelCase")]
pub struct TextContent {
    #[n(0)]
    pub text: String,
    /// Responses message metadata, replayed on full resends.
    #[n(1)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_signature: Option<String>,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "camelCase")]
pub struct ThinkingContent {
    #[n(0)]
    pub thinking: String,
    /// The serialized reasoning item, including `encrypted_content`.
    #[n(1)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_signature: Option<String>,
    #[n(2)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redacted: Option<bool>,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "camelCase")]
pub struct ImageContent {
    /// Base64-encoded image bytes.
    #[n(0)]
    pub data: String,
    #[n(1)]
    pub mime_type: String,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ToolCall {
    /// `call_id|item_id`, as pi writes it for the Responses API.
    #[n(0)]
    pub id: String,
    #[n(1)]
    pub name: String,
    #[cbor(n(2), with = "heiko_cbor_json::map")]
    pub arguments: Map<String, Value>,
    /// Present when the provider's final arguments payload was missing,
    /// truncated, malformed JSON, or not a JSON object. Preserved through
    /// tool dispatch so invalid calls fail with a specific diagnostic instead
    /// of invoking tools with a synthetic `{}` fallback.
    #[n(3)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments_error: Option<String>,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "camelCase")]
pub struct AssistantMessage {
    #[n(0)]
    pub content: Vec<AssistantBlock>,
    #[n(1)]
    pub model: String,
    #[n(2)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_id: Option<String>,
    #[n(3)]
    pub usage: Usage,
    #[n(4)]
    pub stop_reason: StopReason,
    #[n(5)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[n(6)]
    pub timestamp: Timestamp,
}

impl AssistantMessage {
    /// An interrupted response and its tool results stay in the log but
    /// are not replayed as steps in a new provider request.
    pub fn interrupted(&self) -> bool {
        matches!(self.stop_reason, StopReason::Error | StopReason::Aborted)
    }

    /// What the model said, one text block a line.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::Text(text) => Some(text.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The tool calls the model made, in order.
    pub fn tool_calls(&self) -> impl Iterator<Item = &ToolCall> {
        self.content.iter().filter_map(|block| match block {
            AssistantBlock::ToolCall(call) => Some(call),
            _ => None,
        })
    }
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "camelCase")]
pub struct ToolResultMessage {
    #[n(0)]
    pub tool_call_id: String,
    #[n(1)]
    pub tool_name: String,
    #[n(2)]
    pub content: Vec<InputBlock>,
    /// Tool-specific details. `Some(Value::Null)` is an explicit `null`,
    /// which pi keeps apart from an absent field.
    #[cbor(n(3), with = "heiko_cbor_json::option")]
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub details: Option<Value>,
    /// Optional 1-line resource meter appended when serializing to the model,
    /// kept separate from `content` so UI cards display pure tool output.
    #[n(4)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter: Option<String>,
    #[n(5)]
    pub is_error: bool,
    #[n(6)]
    pub timestamp: Timestamp,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "camelCase")]
pub enum StopReason {
    #[n(0)]
    Stop,
    #[n(1)]
    Length,
    #[n(2)]
    ToolUse,
    #[n(3)]
    Error,
    #[n(4)]
    Aborted,
}

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    #[n(0)]
    pub input: u64,
    #[n(1)]
    pub output: u64,
    #[n(2)]
    pub cache_read: u64,
    #[n(3)]
    pub cache_write: u64,
    /// Reasoning tokens, a subset of `output`, when the server reports them.
    #[n(4)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    #[n(5)]
    pub total_tokens: u64,
    #[n(6)]
    pub cost: UsageCost,
}

impl Usage {
    fn wide_input(&self) -> u128 {
        u128::from(self.input)
            + u128::from(self.cache_read)
            + u128::from(self.cache_write)
    }

    /// All prompt tokens, including cache reads and writes. Provider
    /// counters and repeated additions can exceed a single u64.
    pub fn input_tokens(&self) -> u64 {
        self.wide_input().try_into().unwrap_or(u64::MAX)
    }

    /// Sum of the reported components, even if the provider omitted its
    /// total. Output already includes reasoning.
    pub fn counted_tokens(&self) -> u64 {
        self.input_tokens().saturating_add(self.output)
    }

    /// Rounded portion of this input read from the cache.
    pub fn cache_read_percent(&self) -> Option<u64> {
        let input = self.wide_input();
        let rounded = u128::from(self.cache_read) * 100 + input / 2;
        rounded.checked_div(input).map(|percent| {
            u64::try_from(percent).expect("a percentage no greater than 100")
        })
    }
}

/// Sum optional reasoning only when every response with output reported
/// it. Empty usage (including the initial accumulator) is neutral.
/// Reasoning is already part of output and never increases the bill.
impl std::ops::AddAssign<&Usage> for Usage {
    fn add_assign(&mut self, other: &Usage) {
        self.reasoning = match (self.reasoning, other.reasoning) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (None, known) if self.output == 0 => known,
            (known, None) if other.output == 0 => known,
            _ => None,
        };
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.total_tokens =
            self.total_tokens.saturating_add(other.total_tokens);
        self.cost += &other.cost;
    }
}

/// Cost in US dollars. A provider may report just the customer total.
/// Unreported components stay zero, even when that total is nonzero.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "camelCase")]
pub struct UsageCost {
    #[n(0)]
    pub input: f64,
    #[n(1)]
    pub output: f64,
    #[n(2)]
    pub cache_read: f64,
    #[n(3)]
    pub cache_write: f64,
    #[n(4)]
    pub total: f64,
}

/// Deserializes a field that is present, even when it is `null`, as
/// `Some`. Absent fields fall back to `None` through `#[serde(default)]`.
fn present<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

impl std::ops::AddAssign<&UsageCost> for UsageCost {
    fn add_assign(&mut self, other: &Self) {
        // Finite costs reported by a provider can still overflow when
        // summed. Keep the aggregate representable in a JSON transcript.
        let add = |a: f64, b: f64| (a + b).clamp(f64::MIN, f64::MAX);
        self.input = add(self.input, other.input);
        self.output = add(self.output, other.output);
        self.cache_read = add(self.cache_read, other.cache_read);
        self.cache_write = add(self.cache_write, other.cache_write);
        self.total = add(self.total, other.total);
    }
}

//! Provider-agnostic request value types: reasoning effort, speed tier,
//! tool definitions, and prompt-cache conversation lineage.

use serde_json::Value;

/// How fast the server serves the request (OpenAI `service_tier`).
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "lowercase")]
pub enum Speed {
    #[default]
    #[n(0)]
    Standard,
    #[n(1)]
    Fast,
    #[n(2)]
    Ultrafast,
}

impl Speed {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Fast, Self::Ultrafast];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Fast => "Fast",
            Self::Ultrafast => "Ultrafast",
        }
    }

    pub const fn is_standard(&self) -> bool {
        matches!(self, Self::Standard)
    }

    /// Match Codex's request behavior: Standard omits the field.
    pub const fn request_value(self) -> Option<&'static str> {
        match self {
            Self::Standard => None,
            Self::Fast => Some("priority"),
            Self::Ultrafast => Some("ultrafast"),
        }
    }

    pub fn from_catalog(id: &str) -> Option<Self> {
        match id {
            "priority" => Some(Self::Fast),
            "ultrafast" => Some(Self::Ultrafast),
            _ => None,
        }
    }
}

/// A function tool offered to the model.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    /// The JSON schema of the arguments, already in the form to send.
    pub parameters: Value,
    pub strict: bool,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    #[n(0)]
    None,
    #[n(1)]
    Minimal,
    #[n(2)]
    Low,
    #[n(3)]
    Medium,
    #[n(4)]
    High,
    #[n(5)]
    Xhigh,
    #[n(6)]
    Max,
}

impl ReasoningEffort {
    /// Every effort, lowest first.
    pub const ALL: [Self; 7] = [
        Self::None,
        Self::Minimal,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::Xhigh,
        Self::Max,
    ];

    /// The effort named `name`, as [`Self::as_str`] spells it.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|effort| effort.as_str() == name)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

/// The conversation a run belongs to, for the prompt cache
/// (`docs/reference/openai-websocket.md`, "Prompt cache").
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lineage {
    /// The run's path of work: its `prompt_cache_key`, and the
    /// conversation its connection serves. In heiko, the id of the run
    /// whose conversation it is.
    pub path: String,
    /// The path the run forked from, for a fork that has not answered
    /// yet: its first request may take that path's connection, which
    /// holds the prefix it inherited.
    pub parent: Option<String>,
}

/// Everything about a request except its input, as any provider takes
/// it (ADR 0045): what the run asks for. Fixed for a run, save the
/// effort.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Settings {
    pub model: String,
    pub instructions: Option<String>,
    pub tools: Vec<ToolDefinition>,
    /// The effort to ask for. `None` leaves it to the server.
    pub reasoning: Option<ReasoningEffort>,
    pub speed: Speed,
    /// The `text.format` of a typed run.
    pub text_format: Option<Value>,
    /// Optional provider output ceiling. The provider decides how to enforce it.
    pub max_output_tokens: Option<u32>,
    /// The run's conversation: sent as `prompt_cache_key`, and the
    /// connection the run's requests go on.
    pub lineage: Option<Lineage>,
}

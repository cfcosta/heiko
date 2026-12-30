//! Unified plugin view tree backed by [`heiko_ui_client::plan::Node`] (ADR 0045).
//!
//! A plugin tree is either a [`Node::Plan`] (a bounded client plan node plus
//! its action bindings and input metadata) or a [`Node::Fetched`] placeholder
//! resolved asynchronously by the host.

mod lower;
mod lower_components;
mod rebase;
mod wire;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use heiko_ui_client::plan::{
    BindingRef,
    ButtonVariant,
    GraphTone,
    Node as PlanNode,
    NodeKey,
    Style,
    Surface,
    TextHierarchy,
};
use heiko_ui_data::theme;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use self::{
    lower::PieceLowerer,
    rebase::{merge_children, styled_text},
};
use crate::Link;

/// How deep a tree may nest, and how many pieces a list or a row may
/// hold, before the rest is left out.
pub const MAX_DEPTH: usize = 12;
pub const MAX_CHILDREN: usize = 200;

/// How a piece reads, by name on the wire.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    #[n(0)]
    Neutral,
    #[n(1)]
    Good,
    #[n(2)]
    Warn,
    #[n(3)]
    Bad,
    #[n(4)]
    Info,
}

impl From<Tone> for theme::Tone {
    fn from(tone: Tone) -> Self {
        match tone {
            Tone::Neutral => theme::Tone::Quiet,
            Tone::Good => theme::Tone::Good,
            Tone::Warn => theme::Tone::Warn,
            Tone::Bad => theme::Tone::Danger,
            Tone::Info => theme::Tone::Info,
        }
    }
}

impl From<Tone> for GraphTone {
    fn from(tone: Tone) -> Self {
        match tone {
            Tone::Neutral => GraphTone::Neutral,
            Tone::Good => GraphTone::Good,
            Tone::Warn => GraphTone::Warn,
            Tone::Bad => GraphTone::Bad,
            Tone::Info => GraphTone::Info,
        }
    }
}

/// The state a status mark shows as its icon, by name on the wire.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[n(0)]
    Working,
    #[n(1)]
    Done,
    #[n(2)]
    Met,
    #[n(3)]
    Stopped,
    #[n(4)]
    Ask,
    #[n(5)]
    Ready,
    #[n(6)]
    Flagged,
    #[n(7)]
    Held,
    #[n(8)]
    Goal,
    #[default]
    #[n(9)]
    Idle,
}

/// How a step stands, by name on the wire.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    #[default]
    #[n(0)]
    Done,
    #[n(1)]
    Running,
    #[n(2)]
    Failed,
    #[n(3)]
    Waits,
    #[n(4)]
    Stopped,
}

/// A key-value row in a step record body.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct KeyValue {
    #[n(0)]
    pub key: String,
    #[n(1)]
    pub value: String,
}

/// The UI state key under which a section's `id` keeps whether it is open.
pub fn open_key(id: &str) -> String {
    format!("{id}.open")
}

/// The UI state key under which tabs' `id` keeps the chosen tab.
pub fn tab_key(id: &str) -> String {
    format!("{id}.tab")
}

/// The UI state key under which an input's `id` keeps its draft.
pub fn draft_key(id: &str) -> String {
    format!("{id}.draft")
}

/// What a bound control in a plugin tree triggers.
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
#[serde(tag = "act", rename_all = "snake_case")]
pub enum Act {
    /// An app credential edited on this host. Its value never enters the tree.
    #[n(4)]
    SaveKey(#[n(0)] crate::credentials::PluginKey),
    /// The plugin's own action, with its arguments.
    #[n(0)]
    Plugin {
        #[n(0)]
        action: String,
        #[cbor(n(1), with = "heiko_cbor_json")]
        args: Value,
    },
    /// Opens a page.
    #[n(1)]
    Navigate(#[n(0)] Link),
    /// Sets a key of the plugin's UI state, or clears it when `None`.
    #[n(2)]
    Ui {
        #[n(0)]
        key: String,
        #[cbor(n(1), with = "cbor_json_serde")]
        value: Option<Value>,
    },
    /// Submits an input field's current text under `action` with `{ "text": ... }`.
    #[n(3)]
    Submit {
        #[n(0)]
        field: String,
        #[n(1)]
        action: String,
        #[n(2)]
        keep: bool,
    },
    /// Toggles a boolean key in the plugin's local UI state (defaulting to `default`).
    #[n(5)]
    UiToggle {
        #[n(0)]
        key: String,
        #[n(1)]
        default: bool,
    },
}

/// CBOR codec bridging serde-only types (such as [`PlanNode`]) over `minicbor`.
mod cbor_json_serde {
    use minicbor::{
        Decoder,
        Encoder,
        decode::Error as DecodeError,
        encode::{Error as EncodeError, Write},
    };
    use serde::{Serialize, de::DeserializeOwned};

    pub fn encode<T: Serialize, C, W: Write>(
        value: &T,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), EncodeError<W::Error>> {
        let bytes = serde_json::to_vec(value)
            .map_err(|err| EncodeError::message(err.to_string()))?;
        e.bytes(&bytes)?;
        Ok(())
    }

    pub fn decode<'b, T: DeserializeOwned, C>(
        d: &mut Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<T, DecodeError> {
        let bytes = d.bytes()?;
        serde_json::from_slice(bytes)
            .map_err(|err| DecodeError::message(err.to_string()))
    }
}

/// Async fetched subtree specification mounted inside a [`Node::Plan`].
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct FetchSpec {
    #[n(0)]
    pub key: String,
    #[cbor(n(1), with = "heiko_cbor_json")]
    pub fetch: Value,
}

/// Serde codec for `BTreeMap<u64, T>` that works inside internally-tagged
/// enums (`#[serde(tag = "tree")]`), where serde's `Content` buffer stores map
/// keys as strings.
mod u64_map_serde {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<T: Serialize, S: Serializer>(
        map: &BTreeMap<u64, T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let string_map: BTreeMap<String, &T> =
            map.iter().map(|(k, v)| (k.to_string(), v)).collect();
        string_map.serialize(serializer)
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<u64, T>, D::Error> {
        let string_map = BTreeMap::<String, T>::deserialize(deserializer)?;
        let mut out = BTreeMap::new();
        for (k, v) in string_map {
            let id = k.parse::<u64>().map_err(serde::de::Error::custom)?;
            out.insert(id, v);
        }
        Ok(out)
    }
}

/// A plugin UI tree: either a unified [`PlanNode`] tree with action bindings,
/// input metadata, and nested async fetch mounts, or a top-level
/// [`Node::Fetched`] placeholder.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "tree", rename_all = "snake_case")]
pub enum Node {
    #[n(0)]
    Plan {
        #[cbor(n(0), with = "cbor_json_serde")]
        root: PlanNode,
        #[n(1)]
        #[serde(
            default,
            skip_serializing_if = "BTreeMap::is_empty",
            with = "u64_map_serde"
        )]
        bindings: BTreeMap<u64, Act>,
        #[n(3)]
        #[serde(
            default,
            skip_serializing_if = "BTreeMap::is_empty",
            with = "u64_map_serde"
        )]
        fetches: BTreeMap<u64, FetchSpec>,
    },
    #[n(1)]
    Fetched {
        #[n(0)]
        key: String,
        #[cbor(n(1), with = "heiko_cbor_json")]
        fetch: Value,
    },
}

impl Default for Node {
    fn default() -> Self {
        Self::empty()
    }
}

impl Node {
    /// An empty tree.
    pub fn empty() -> Self {
        Self::from_plan(PlanNode::Text {
            key: None,
            text: String::new(),
        })
    }

    /// Wraps a pure [`PlanNode`] with no bindings or fetches.
    pub fn from_plan(root: PlanNode) -> Self {
        Self::Plan {
            root,
            bindings: BTreeMap::new(),
            fetches: BTreeMap::new(),
        }
    }

    pub fn plan_parts(&self) -> Option<(&PlanNode, &BTreeMap<u64, Act>)> {
        match self {
            Self::Plan { root, bindings, .. } => Some((root, bindings)),
            Self::Fetched { .. } => None,
        }
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self::from_plan(PlanNode::Text {
            key: None,
            text: text.into(),
        })
    }

    /// Monospace text.
    pub fn mono(text: impl Into<String>) -> Self {
        Self::from_plan(styled_text(
            text.into(),
            Some(TextHierarchy::Mono),
            None,
        ))
    }

    /// Toned text, optionally monospace.
    pub fn toned(text: impl Into<String>, tone: Tone, mono: bool) -> Self {
        Self::from_plan(styled_text(
            text.into(),
            mono.then_some(TextHierarchy::Mono),
            Some(tone.into()),
        ))
    }

    /// Heading text.
    pub fn heading(text: impl Into<String>) -> Self {
        Self::from_plan(styled_text(
            text.into(),
            Some(TextHierarchy::Heading),
            None,
        ))
    }

    /// Markdown prose.
    pub fn prose(markdown: impl Into<String>) -> Self {
        Self::from_plan(PlanNode::Prose {
            key: None,
            markdown: markdown.into(),
        })
    }

    /// Code block.
    pub fn code(lang: Option<String>, text: impl Into<String>) -> Self {
        Self::from_plan(PlanNode::Code {
            key: None,
            lang,
            text: text.into(),
        })
    }

    /// Horizontal rule.
    pub fn rule() -> Self {
        Self::from_plan(PlanNode::Rule { key: None })
    }

    /// Badge.
    pub fn badge(text: impl Into<String>, hot: bool) -> Self {
        Self::from_plan(PlanNode::Badge {
            key: None,
            text: text.into(),
            hot,
        })
    }

    /// Vertical stack of children, rebasing binding refs and keys cleanly.
    pub fn stack(children: impl IntoIterator<Item = Self>) -> Self {
        let (nodes, bindings, fetches) = merge_children(children);
        Self::Plan {
            root: PlanNode::Stack {
                key: None,
                children: nodes,
            },
            bindings,
            fetches,
        }
    }

    /// Horizontal row of children, rebasing binding refs and keys cleanly.
    pub fn row(children: impl IntoIterator<Item = Self>) -> Self {
        let (nodes, bindings, fetches) = merge_children(children);
        Self::Plan {
            root: PlanNode::Row {
                key: None,
                children: nodes,
            },
            bindings,
            fetches,
        }
    }

    /// Card container wrapping a vertical stack of children.
    pub fn card(children: impl IntoIterator<Item = Self>) -> Self {
        let (nodes, bindings, fetches) = merge_children(children);
        Self::Plan {
            root: PlanNode::Styled {
                style: Style {
                    surface: Some(Surface::Card),
                    ..Default::default()
                },
                content: Box::new(PlanNode::Stack {
                    key: None,
                    children: nodes,
                }),
            },
            bindings,
            fetches,
        }
    }

    /// Action button.
    pub fn button(
        label: impl Into<String>,
        variant: ButtonVariant,
        action: impl Into<String>,
        args: Value,
    ) -> Self {
        let key = NodeKey("btn-1".into());
        let binding = BindingRef(1);
        let mut bindings = BTreeMap::new();
        bindings.insert(
            binding.0,
            Act::Plugin {
                action: action.into(),
                args,
            },
        );
        Self::Plan {
            root: PlanNode::Styled {
                style: Style {
                    variant: Some(variant),
                    ..Default::default()
                },
                content: Box::new(PlanNode::Button {
                    key,
                    label: label.into(),
                    binding,
                }),
            },
            bindings,
            fetches: BTreeMap::new(),
        }
    }

    /// Switch button with optional detail caption.
    pub fn switch(
        label: impl Into<String>,
        detail: Option<String>,
        on: bool,
        action: impl Into<String>,
        args: Value,
    ) -> Self {
        let key = NodeKey("switch-1".into());
        let binding = BindingRef(1);
        let mut bindings = BTreeMap::new();
        bindings.insert(
            binding.0,
            Act::Plugin {
                action: action.into(),
                args,
            },
        );
        let switch = PlanNode::Styled {
            style: Style {
                variant: Some(ButtonVariant::Switch),
                selected: Some(on),
                ..Default::default()
            },
            content: Box::new(PlanNode::Button {
                key,
                label: label.into(),
                binding,
            }),
        };
        let root = match detail.filter(|d| !d.is_empty()) {
            Some(detail) => PlanNode::Stack {
                key: None,
                children: vec![
                    switch,
                    styled_text(detail, Some(TextHierarchy::Caption), None),
                ],
            },
            None => switch,
        };
        Self::Plan {
            root,
            bindings,
            fetches: BTreeMap::new(),
        }
    }

    /// Navigation link button.
    pub fn link(label: impl Into<String>, to: Link) -> Self {
        let key = NodeKey("link-1".into());
        let binding = BindingRef(1);
        let mut bindings = BTreeMap::new();
        bindings.insert(binding.0, Act::Navigate(to));
        Self::Plan {
            root: PlanNode::Styled {
                style: Style {
                    variant: Some(ButtonVariant::Ghost),
                    ..Default::default()
                },
                content: Box::new(PlanNode::Button {
                    key,
                    label: label.into(),
                    binding,
                }),
            },
            bindings,
            fetches: BTreeMap::new(),
        }
    }

    pub fn secret(
        key: crate::credentials::PluginKey,
        placeholder: Option<String>,
    ) -> Self {
        Self::build(None, |lower| lower.secret(key, placeholder))
    }

    /// A native field submitted with Enter. Multiline fields belong to Luau forms.
    pub fn input(
        id: impl Into<String>,
        placeholder: impl Into<String>,
        action: impl Into<String>,
        keep: bool,
    ) -> Self {
        Self::build(None, |lower| {
            lower.text_input(
                id.into(),
                Some(placeholder.into()),
                false,
                Some(action.into()),
                keep,
            )
        })
    }

    /// Serializes this tree to JSON.
    pub fn value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Lowers a raw widget without interpreting it as a host plan.
    pub fn piece(value: &Value) -> Self {
        Self::lower(value, None)
    }

    pub fn lower(value: &Value, source: Option<&PieceSource<'_>>) -> Self {
        Self::build(source, |lower| lower.lower(value, 0))
    }

    fn build(
        source: Option<&PieceSource<'_>>,
        make: impl FnOnce(&mut PieceLowerer<'_>) -> PlanNode,
    ) -> Self {
        let mut lowerer = PieceLowerer::new(source);
        let root = make(&mut lowerer);
        Self::Plan {
            root,
            bindings: lowerer.bindings,
            fetches: BTreeMap::new(),
        }
    }
}

/// A package owns its control IDs and actions as a unit.
pub struct PieceSource<'a> {
    pub plugin: &'a str,
    pub action_prefix: &'a str,
    pub map_link: Option<&'a dyn Fn(Link) -> Option<Link>>,
    pub app_credentials: bool,
    pub submit_action: Option<&'a str>,
}

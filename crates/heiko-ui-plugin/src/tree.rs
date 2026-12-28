//! Unified plugin view tree backed by [`heiko_ui_client::plan::Node`] (ADR 0045).
//!
//! A plugin tree is either a [`Node::Plan`] (a bounded client plan node plus
//! its action bindings and input metadata) or a [`Node::Fetched`] placeholder
//! resolved asynchronously by the host.

use std::collections::BTreeMap;

use heiko_ui_client::plan::{
    Alignment,
    BindingRef,
    ButtonVariant,
    Coordinate,
    GraphHeight,
    GraphNode as PlanGraphNode,
    GraphTone,
    MountToken,
    Node as PlanNode,
    NodeKey,
    Spacing,
    Style,
    Surface,
    TextHierarchy,
};
use heiko_ui_data::theme;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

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

/// Extra behavior flags for a [`PlanNode::Input`] inside a plugin tree.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct InputMeta {
    #[n(0)]
    #[serde(default)]
    pub multiline: bool,
    #[n(1)]
    #[serde(default)]
    pub keep: bool,
    #[n(2)]
    #[serde(default)]
    pub local: bool,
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
        #[n(3)]
        secret: bool,
        #[n(4)]
        local: bool,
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
        #[n(2)]
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        inputs: BTreeMap<String, InputMeta>,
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

    /// Wraps a pure [`PlanNode`] with no bindings, inputs, or fetches.
    pub fn from_plan(root: PlanNode) -> Self {
        Self::Plan {
            root,
            bindings: BTreeMap::new(),
            inputs: BTreeMap::new(),
            fetches: BTreeMap::new(),
        }
    }

    /// Returns `(root, bindings, inputs)` if this is a [`Node::Plan`].
    #[allow(clippy::type_complexity)]
    pub fn plan_parts(
        &self,
    ) -> Option<(&PlanNode, &BTreeMap<u64, Act>, &BTreeMap<String, InputMeta>)>
    {
        match self {
            Self::Plan {
                root,
                bindings,
                inputs,
                ..
            } => Some((root, bindings, inputs)),
            Self::Fetched { .. } => None,
        }
    }

    /// Plain body text.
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
        let (nodes, bindings, inputs, fetches) = merge_children(children);
        Self::Plan {
            root: PlanNode::Stack {
                key: None,
                children: nodes,
            },
            bindings,
            inputs,
            fetches,
        }
    }

    /// Horizontal row of children, rebasing binding refs and keys cleanly.
    pub fn row(children: impl IntoIterator<Item = Self>) -> Self {
        let (nodes, bindings, inputs, fetches) = merge_children(children);
        Self::Plan {
            root: PlanNode::Row {
                key: None,
                children: nodes,
            },
            bindings,
            inputs,
            fetches,
        }
    }

    /// Card container wrapping a vertical stack of children.
    pub fn card(children: impl IntoIterator<Item = Self>) -> Self {
        let (nodes, bindings, inputs, fetches) = merge_children(children);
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
            inputs,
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
            inputs: BTreeMap::new(),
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
            inputs: BTreeMap::new(),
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
            inputs: BTreeMap::new(),
            fetches: BTreeMap::new(),
        }
    }

    pub fn secret(
        key: crate::credentials::PluginKey,
        placeholder: Option<String>,
    ) -> Self {
        let field = key.field();
        Self::Plan {
            root: PlanNode::Input {
                key: NodeKey(format!("input-{field}")),
                label: placeholder.clone().unwrap_or_else(|| field.clone()),
                field,
                secret: true,
                placeholder,
                submit: Some(BindingRef(1)),
            },
            bindings: BTreeMap::from([(1, Act::SaveKey(key))]),
            inputs: BTreeMap::new(),
            fetches: BTreeMap::new(),
        }
    }

    /// Text input field.
    #[allow(clippy::too_many_arguments)]
    pub fn input(
        id: impl Into<String>,
        placeholder: Option<String>,
        multiline: bool,
        submit: Option<String>,
        keep: bool,
        secret: bool,
        local: bool,
    ) -> Self {
        let field = id.into();
        let key = NodeKey(format!("input-{field}"));
        let mut bindings = BTreeMap::new();
        let submit_ref = submit.map(|action| {
            let b = BindingRef(1);
            bindings.insert(
                b.0,
                Act::Submit {
                    field: field.clone(),
                    action,
                    keep,
                    secret,
                    local,
                },
            );
            b
        });
        let mut inputs = BTreeMap::new();
        inputs.insert(
            field.clone(),
            InputMeta {
                multiline,
                keep,
                local,
            },
        );
        Self::Plan {
            root: PlanNode::Input {
                key,
                label: placeholder.clone().unwrap_or_else(|| field.clone()),
                field,
                secret,
                placeholder,
                submit: submit_ref,
            },
            bindings,
            inputs,
            fetches: BTreeMap::new(),
        }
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
        let mut lowerer = PieceLowerer::new(source);
        let root = lowerer.lower(value, 0);
        Self::Plan {
            root,
            bindings: lowerer.bindings,
            inputs: lowerer.inputs,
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

struct PieceLowerer<'a> {
    source: Option<&'a PieceSource<'a>>,
    next_id: u64,
    bindings: BTreeMap<u64, Act>,
    inputs: BTreeMap<String, InputMeta>,
}

impl<'a> PieceLowerer<'a> {
    fn new(source: Option<&'a PieceSource<'a>>) -> Self {
        Self {
            source,
            next_id: 1,
            bindings: BTreeMap::new(),
            inputs: BTreeMap::new(),
        }
    }

    fn alloc_key(&mut self, prefix: &str) -> NodeKey {
        let id = self.next_id;
        self.next_id += 1;
        NodeKey(format!("{prefix}-{id}"))
    }

    fn bind(&mut self, act: Act) -> BindingRef {
        let id = self.next_id;
        self.next_id += 1;
        self.bindings.insert(id, act);
        BindingRef(id)
    }

    fn own_id(&self, id: &str) -> String {
        match self.source {
            Some(source) => format!("{}/{id}", source.plugin),
            None => id.to_owned(),
        }
    }

    fn qualify_action(&self, action: &str) -> String {
        match self.source {
            Some(source) => {
                format!("{}{}/{action}", source.action_prefix, source.plugin)
            }
            None => action.to_owned(),
        }
    }

    fn qualify_link(&self, to: &Value) -> Option<Link> {
        let link = match to {
            Value::String(page) => Link::page(page),
            _ => serde_json::from_value::<Link>(to.clone()).ok()?,
        };
        if link.page.trim().is_empty()
            || link.plugin.as_ref().is_some_and(|p| p.trim().is_empty())
        {
            return None;
        }
        match self.source.and_then(|source| source.map_link) {
            Some(map) => map(link),
            None => Some(link),
        }
    }

    fn lower_list(&mut self, value: &Value, depth: usize) -> Vec<PlanNode> {
        value
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .take(MAX_CHILDREN)
                    .map(|item| self.lower(item, depth))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn lower(&mut self, value: &Value, depth: usize) -> PlanNode {
        if depth > MAX_DEPTH {
            return text_node(String::new());
        }
        let Some(obj) = value.as_object() else {
            return match value {
                Value::String(s) => text_node(s.clone()),
                _ => text_node(String::new()),
            };
        };
        let piece =
            obj.get("piece").and_then(Value::as_str).unwrap_or_default();
        let next = depth + 1;
        match piece {
            "stack" | "scroll" | "modal" => {
                let mut children = Vec::new();
                if piece == "modal" {
                    let title = str_field(obj, "title");
                    if !title.is_empty() {
                        children.push(styled_text(
                            title,
                            Some(TextHierarchy::Heading),
                            None,
                        ));
                    }
                }
                children.extend(self.lower_list(
                    obj.get("children").unwrap_or(&Value::Null),
                    next,
                ));
                if piece == "modal"
                    && let Some(dismiss) =
                        obj.get("dismiss").and_then(Value::as_str)
                {
                    let key = self.alloc_key("dismiss");
                    let binding = self.bind(Act::Plugin {
                        action: self.qualify_action(dismiss),
                        args: Value::Null,
                    });
                    children.push(PlanNode::Styled {
                        style: Style {
                            variant: Some(ButtonVariant::Ghost),
                            ..Default::default()
                        },
                        content: Box::new(PlanNode::Button {
                            key,
                            label: "Close".into(),
                            binding,
                        }),
                    });
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            "list" => PlanNode::Stack {
                key: None,
                children: self
                    .lower_list(obj.get("items").unwrap_or(&Value::Null), next),
            },
            "card" => PlanNode::Styled {
                style: Style {
                    surface: Some(Surface::Card),
                    ..Default::default()
                },
                content: Box::new(PlanNode::Stack {
                    key: None,
                    children: self.lower_list(
                        obj.get("children").unwrap_or(&Value::Null),
                        next,
                    ),
                }),
            },
            "ask" => {
                let mut children = Vec::new();
                let text = str_field(obj, "text");
                if !text.is_empty() {
                    children.push(text_node(text));
                }
                let answers = self.lower_list(
                    obj.get("answers").unwrap_or(&Value::Null),
                    next,
                );
                if !answers.is_empty() {
                    children.push(PlanNode::Stack {
                        key: None,
                        children: answers,
                    });
                }
                children.extend(self.lower_list(
                    obj.get("children").unwrap_or(&Value::Null),
                    next,
                ));
                PlanNode::Styled {
                    style: Style {
                        surface: Some(Surface::Card),
                        ..Default::default()
                    },
                    content: Box::new(PlanNode::Stack {
                        key: None,
                        children,
                    }),
                }
            }
            "row" | "line" => {
                let children = self.lower_list(
                    obj.get("children").unwrap_or(&Value::Null),
                    next,
                );
                PlanNode::Row {
                    key: None,
                    children,
                }
            }
            "text" | "say" | "empty" | "marked" => {
                text_node(str_field(obj, "text"))
            }
            "rich" => PlanNode::Prose {
                key: None,
                markdown: str_field(obj, "text"),
            },
            "mono" => styled_text(
                str_field(obj, "text"),
                Some(TextHierarchy::Mono),
                None,
            ),
            "num" => PlanNode::Badge {
                key: None,
                text: str_field(obj, "text"),
                hot: false,
            },
            "heading" => styled_text(
                str_field(obj, "text"),
                Some(TextHierarchy::Heading),
                None,
            ),
            "title" => {
                let mut children = vec![styled_text(
                    str_field(obj, "text"),
                    Some(TextHierarchy::Title),
                    None,
                )];
                if let Some(sub) = obj
                    .get("sub")
                    .or_else(|| obj.get("subtitle"))
                    .and_then(Value::as_str)
                    && !sub.is_empty()
                {
                    children.push(styled_text(
                        sub.to_owned(),
                        Some(TextHierarchy::Caption),
                        None,
                    ));
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            "toned" => styled_text(
                str_field(obj, "text"),
                obj.get("mono")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    .then_some(TextHierarchy::Mono),
                parse_tone(obj.get("tone").and_then(Value::as_str)),
            ),
            "figure" => styled_text(
                str_field(obj, "text"),
                Some(TextHierarchy::Heading),
                None,
            ),
            "pill" | "badge" => PlanNode::Badge {
                key: None,
                text: str_field(obj, "text"),
                hot: obj.get("hot").and_then(Value::as_bool).unwrap_or(false),
            },
            "markdown" | "prose" => PlanNode::Prose {
                key: None,
                markdown: obj
                    .get("markdown")
                    .or_else(|| obj.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            },
            "code" | "diff" => PlanNode::Code {
                key: None,
                lang: obj
                    .get("lang")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                text: str_field(obj, "text"),
            },
            "rule" => PlanNode::Rule { key: None },
            "button" => {
                let raw_label = str_field(obj, "label");
                let label = if raw_label.trim().is_empty() {
                    "Action".to_owned()
                } else {
                    raw_label
                };
                let action = obj
                    .get("action")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let args = obj.get("args").cloned().unwrap_or(json!({}));
                let key = self.alloc_key("btn");
                let binding = self.bind(Act::Plugin {
                    action: self.qualify_action(action),
                    args,
                });
                let variant = match obj.get("kind").and_then(Value::as_str) {
                    Some("primary") => Some(ButtonVariant::Primary),
                    Some("danger") => Some(ButtonVariant::Danger),
                    Some("plain" | "ghost") => Some(ButtonVariant::Ghost),
                    _ => Some(ButtonVariant::Secondary),
                };
                let disabled = obj.get("disabled").and_then(Value::as_bool);
                let icon = obj
                    .get("icon")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                PlanNode::Styled {
                    style: Style {
                        variant,
                        disabled,
                        icon,
                        ..Default::default()
                    },
                    content: Box::new(PlanNode::Button {
                        key,
                        label,
                        binding,
                    }),
                }
            }
            "link" => {
                let label = str_field(obj, "label");
                let to = obj.get("to").unwrap_or(&Value::Null);
                let Some(link) = self.qualify_link(to) else {
                    return text_node(label);
                };
                let key = self.alloc_key("link");
                let binding = self.bind(Act::Navigate(link));
                PlanNode::Styled {
                    style: Style {
                        variant: Some(ButtonVariant::Ghost),
                        ..Default::default()
                    },
                    content: Box::new(PlanNode::Button {
                        key,
                        label,
                        binding,
                    }),
                }
            }
            "toggle" => {
                let label = obj
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("Toggle")
                    .to_owned();
                let ui_key = str_field(obj, "key");
                let key = self.alloc_key("toggle");
                let binding = self.bind(Act::Ui {
                    key: ui_key,
                    value: Some(json!(true)),
                });
                PlanNode::Button {
                    key,
                    label,
                    binding,
                }
            }
            "switch" => {
                let label = str_field(obj, "label");
                let action = str_field(obj, "action");
                let args = obj.get("args").cloned().unwrap_or(json!({}));
                let on =
                    obj.get("on").and_then(Value::as_bool).unwrap_or(false);
                let key = self.alloc_key("switch");
                let binding = self.bind(Act::Plugin {
                    action: self.qualify_action(&action),
                    args,
                });
                let switch = PlanNode::Styled {
                    style: Style {
                        variant: Some(ButtonVariant::Switch),
                        selected: Some(on),
                        ..Default::default()
                    },
                    content: Box::new(PlanNode::Button {
                        key,
                        label,
                        binding,
                    }),
                };
                if let Some(detail) = obj
                    .get("detail")
                    .and_then(Value::as_str)
                    .filter(|d| !d.is_empty())
                {
                    PlanNode::Stack {
                        key: None,
                        children: vec![
                            switch,
                            styled_text(
                                detail.to_owned(),
                                Some(TextHierarchy::Caption),
                                None,
                            ),
                        ],
                    }
                } else {
                    switch
                }
            }
            "segments" => {
                let action = str_field(obj, "action");
                let args = obj.get("args").cloned().unwrap_or(json!({}));
                let picked = obj.get("picked");
                let choices = obj
                    .get("choices")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let children = choices
                    .into_iter()
                    .map(|choice| {
                        let label = choice
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        let val =
                            choice.get("value").cloned().unwrap_or(Value::Null);
                        let is_selected = picked.is_some_and(|p| p == &val);
                        let mut call_args = args.clone();
                        if let Some(map) = call_args.as_object_mut() {
                            map.insert("value".into(), val);
                        }
                        let key = self.alloc_key("seg");
                        let binding = self.bind(Act::Plugin {
                            action: self.qualify_action(&action),
                            args: call_args,
                        });
                        PlanNode::Styled {
                            style: Style {
                                variant: Some(ButtonVariant::Segment),
                                selected: is_selected.then_some(true),
                                ..Default::default()
                            },
                            content: Box::new(PlanNode::Button {
                                key,
                                label,
                                binding,
                            }),
                        }
                    })
                    .collect();
                PlanNode::Row {
                    key: None,
                    children,
                }
            }
            "section" => {
                let mut children = Vec::new();
                let open =
                    obj.get("open").and_then(Value::as_bool).unwrap_or(true);
                let chevron = if open { "down" } else { "chevron" };
                let mut lead_children = vec![PlanNode::Styled {
                    style: Style {
                        icon: Some(chevron.to_owned()),
                        ..Default::default()
                    },
                    content: Box::new(text_node(String::new())),
                }];
                let title = str_field(obj, "title");
                if !title.is_empty() {
                    lead_children.push(styled_text(
                        title,
                        Some(TextHierarchy::Heading),
                        None,
                    ));
                }
                if let Some(lead) = obj.get("lead") {
                    lead_children.extend(self.lower_list(lead, next));
                }
                children.push(PlanNode::Styled {
                    style: Style {
                        align: Some(Alignment::Center),
                        spacing: Some(Spacing::Small),
                        ..Default::default()
                    },
                    content: Box::new(PlanNode::Row {
                        key: None,
                        children: lead_children,
                    }),
                });
                if let Some(body) = obj.get("children") {
                    let body_nodes = self.lower_list(body, next);
                    if !body_nodes.is_empty() {
                        children.push(PlanNode::Rule { key: None });
                        children.extend(body_nodes);
                    }
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            "setting" | "field" => {
                let mut children = Vec::new();
                let label = str_field(obj, "label");
                if !label.is_empty() {
                    children.push(styled_text(
                        label,
                        Some(TextHierarchy::Caption),
                        None,
                    ));
                }
                if let Some(body) = obj.get("children") {
                    children.extend(self.lower_list(body, next));
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            "header" => {
                let mut children = Vec::new();
                if let Some(title) = obj.get("title").and_then(Value::as_str)
                    && !title.is_empty()
                {
                    children.push(styled_text(
                        title.to_owned(),
                        Some(TextHierarchy::Title),
                        None,
                    ));
                }
                if let Some(meta) = obj.get("meta") {
                    children.extend(self.lower_list(meta, next));
                }
                if let Some(right) =
                    obj.get("right").or_else(|| obj.get("actions"))
                {
                    let actions = self.lower_list(right, next);
                    if !actions.is_empty() {
                        children.push(spacer_node());
                        children.extend(actions);
                    }
                }
                PlanNode::Styled {
                    style: Style {
                        align: Some(Alignment::Center),
                        spacing: Some(Spacing::Small),
                        ..Default::default()
                    },
                    content: Box::new(PlanNode::Row {
                        key: None,
                        children,
                    }),
                }
            }
            "table" => {
                let widths: Option<Vec<f64>> = obj
                    .get("widths")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .map(|v| v.as_f64().unwrap_or(1.0).max(0.1))
                            .collect()
                    })
                    .filter(|ws: &Vec<f64>| !ws.is_empty());
                let mut rows = Vec::new();
                if let Some(head) = obj.get("head").and_then(Value::as_array)
                    && !head.is_empty()
                {
                    let cells = head
                        .iter()
                        .enumerate()
                        .map(|(col_idx, h)| {
                            let label = styled_text(
                                h.as_str().unwrap_or_default().to_owned(),
                                Some(TextHierarchy::Caption),
                                None,
                            );
                            table_cell(label, widths.as_deref(), col_idx)
                        })
                        .collect();
                    rows.push(PlanNode::Styled {
                        style: Style {
                            surface: Some(Surface::TableHead),
                            align: Some(Alignment::Center),
                            spacing: Some(Spacing::Normal),
                            ..Default::default()
                        },
                        content: Box::new(PlanNode::Row {
                            key: None,
                            children: cells,
                        }),
                    });
                }
                if let Some(body) = obj.get("rows").and_then(Value::as_array) {
                    for row in body.iter().take(MAX_CHILDREN) {
                        let cells = self
                            .lower_list(row, next)
                            .into_iter()
                            .enumerate()
                            .map(|(col_idx, cell)| {
                                table_cell(cell, widths.as_deref(), col_idx)
                            })
                            .collect();
                        rows.push(PlanNode::Styled {
                            style: Style {
                                align: Some(Alignment::Start),
                                spacing: Some(Spacing::Normal),
                                ..Default::default()
                            },
                            content: Box::new(PlanNode::Row {
                                key: None,
                                children: cells,
                            }),
                        });
                    }
                }
                PlanNode::Stack {
                    key: None,
                    children: rows,
                }
            }
            "rows" => {
                let rows = obj
                    .get("rows")
                    .and_then(Value::as_array)
                    .map(|entries| {
                        entries
                            .iter()
                            .take(MAX_CHILDREN)
                            .map(|entry| {
                                let k = entry
                                    .get("key")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned();
                                let v = entry
                                    .get("value")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned();
                                PlanNode::Row {
                                    key: None,
                                    children: vec![
                                        styled_text(
                                            k,
                                            Some(TextHierarchy::Caption),
                                            None,
                                        ),
                                        text_node(v),
                                    ],
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                PlanNode::Stack {
                    key: None,
                    children: rows,
                }
            }
            "secret" => {
                let Some(source) = self.source.filter(|s| s.app_credentials)
                else {
                    return text_node(
                        "Edit plugin keys in app settings.".into(),
                    );
                };
                let Some(name) = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .and_then(|name| name.parse().ok())
                else {
                    return text_node("Invalid plugin key name.".into());
                };
                let key = crate::credentials::PluginKey {
                    package: source.plugin.to_owned(),
                    name,
                };
                let field = key.field();
                let placeholder = obj
                    .get("placeholder")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                PlanNode::Input {
                    key: self.alloc_key("secret"),
                    label: placeholder.clone().unwrap_or_else(|| field.clone()),
                    field,
                    secret: true,
                    placeholder,
                    submit: Some(self.bind(Act::SaveKey(key))),
                }
            }
            "input" | "search" => {
                let raw_id =
                    obj.get("id").and_then(Value::as_str).unwrap_or_default();
                let placeholder = obj
                    .get("placeholder")
                    .or_else(|| obj.get("label"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let multiline = obj
                    .get("multiline")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let keep =
                    obj.get("keep").and_then(Value::as_bool).unwrap_or(false);
                let secret =
                    obj.get("secret").and_then(Value::as_bool).unwrap_or(false);
                let local =
                    obj.get("local").and_then(Value::as_bool).unwrap_or(false);

                // If `action` is explicitly set alongside a `submit` button
                // label (as in sandbox/form specs), render the input plus an
                // explicit submit button.
                if let Some(action) = obj.get("action").and_then(Value::as_str)
                {
                    let mut children = Vec::new();
                    children.push(PlanNode::Styled {
                        style: Style {
                            surface: Some(Surface::Inset),
                            ..Default::default()
                        },
                        content: Box::new(PlanNode::Stack {
                            key: None,
                            children: vec![text_node(
                                placeholder.unwrap_or_default(),
                            )],
                        }),
                    });
                    if let Some(submit_label) =
                        obj.get("submit").and_then(Value::as_str)
                        && !submit_label.trim().is_empty()
                    {
                        let args =
                            obj.get("args").cloned().unwrap_or(json!({}));
                        let key = self.alloc_key("submit");
                        let binding = self.bind(Act::Plugin {
                            action: self.qualify_action(action),
                            args,
                        });
                        children.push(PlanNode::Button {
                            key,
                            label: submit_label.to_owned(),
                            binding,
                        });
                    }
                    return PlanNode::Stack {
                        key: None,
                        children,
                    };
                }

                let field = if raw_id.is_empty() {
                    self.alloc_key("input").0
                } else {
                    self.own_id(raw_id)
                };
                let key = self.alloc_key("input");
                let submit =
                    obj.get("submit").and_then(Value::as_str).map(|s| {
                        let qualified = if self
                            .source
                            .and_then(|source| source.submit_action)
                            == Some(s)
                        {
                            self.qualify_action(&format!("{s}/{field}"))
                        } else {
                            self.qualify_action(s)
                        };
                        self.bind(Act::Submit {
                            field: field.clone(),
                            action: qualified,
                            keep,
                            secret,
                            local,
                        })
                    });
                self.inputs.insert(
                    field.clone(),
                    InputMeta {
                        multiline,
                        keep,
                        local,
                    },
                );
                PlanNode::Input {
                    key,
                    label: placeholder.clone().unwrap_or_else(|| field.clone()),
                    field,
                    secret,
                    placeholder,
                    submit,
                }
            }
            "graph" => {
                let height = obj
                    .get("height")
                    .and_then(Value::as_f64)
                    .and_then(|h| GraphHeight::try_from(h).ok())
                    .unwrap_or_default();
                let nodes = obj
                    .get("nodes")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .take(MAX_CHILDREN)
                            .enumerate()
                            .map(|(idx, n)| {
                                let id = n
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| format!("n-{idx}"));
                                let label = n
                                    .get("label")
                                    .and_then(Value::as_str)
                                    .unwrap_or(&id)
                                    .to_owned();
                                let x = n
                                    .get("x")
                                    .and_then(Value::as_f64)
                                    .unwrap_or(0.5)
                                    .clamp(0.0, 1.0);
                                let y = n
                                    .get("y")
                                    .and_then(Value::as_f64)
                                    .unwrap_or(0.5)
                                    .clamp(0.0, 1.0);
                                let binding = n
                                    .get("to")
                                    .and_then(|to| self.qualify_link(to))
                                    .map(|link| self.bind(Act::Navigate(link)));
                                PlanGraphNode {
                                    id: NodeKey(id),
                                    label,
                                    x: Coordinate::try_from(x).unwrap_or_else(
                                        |_| Coordinate::try_from(0.5).unwrap(),
                                    ),
                                    y: Coordinate::try_from(y).unwrap_or_else(
                                        |_| Coordinate::try_from(0.5).unwrap(),
                                    ),
                                    tone: parse_tone(
                                        n.get("tone").and_then(Value::as_str),
                                    )
                                    .unwrap_or_default(),
                                    focus: n
                                        .get("focus")
                                        .and_then(Value::as_bool)
                                        .unwrap_or(false),
                                    binding,
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let edges = obj
                    .get("edges")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .take(MAX_CHILDREN)
                            .filter_map(|e| {
                                let pair = e.as_array()?;
                                let from = pair.first()?.as_str()?;
                                let to = pair.get(1)?.as_str()?;
                                Some([
                                    NodeKey(from.to_owned()),
                                    NodeKey(to.to_owned()),
                                ])
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                PlanNode::Graph {
                    key: self.alloc_key("graph"),
                    height,
                    nodes,
                    edges,
                }
            }
            "status" => {
                let mark = obj
                    .get("state")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let count = obj.get("count").and_then(|v| {
                    v.as_u64()
                        .map(|n| n.to_string())
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                        .or_else(|| {
                            v.as_str()
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                        })
                });
                let label = obj
                    .get("label")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let text = match (count, label) {
                    (Some(c), Some(l)) if !l.contains(&c) => {
                        format!("{c} {l}")
                    }
                    (_, Some(l)) => l,
                    (Some(c), None) => c,
                    (None, None) => String::new(),
                };
                PlanNode::Styled {
                    style: Style {
                        text: Some(TextHierarchy::Caption),
                        mark,
                        ..Default::default()
                    },
                    content: Box::new(text_node(text)),
                }
            }
            "step" | "rule_row" | "server" | "change" | "note" => {
                let mut children = Vec::new();
                for field in [
                    "tool", "title", "label", "name", "verb", "subject",
                    "text", "receipt", "detail", "sub", "summary",
                ] {
                    if let Some(s) = obj.get(field).and_then(Value::as_str)
                        && !s.is_empty()
                    {
                        children.push(text_node(s.to_owned()));
                    }
                }
                if let Some(link) =
                    obj.get("to").and_then(|to| self.qualify_link(to))
                {
                    let key = self.alloc_key("link");
                    let binding = self.bind(Act::Navigate(link));
                    let label = obj
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Open")
                        .to_owned();
                    children.push(PlanNode::Styled {
                        style: Style {
                            variant: Some(ButtonVariant::Ghost),
                            ..Default::default()
                        },
                        content: Box::new(PlanNode::Button {
                            key,
                            label,
                            binding,
                        }),
                    });
                } else if let Some(action) =
                    obj.get("action").and_then(Value::as_str)
                {
                    let args = obj.get("args").cloned().unwrap_or(json!({}));
                    let key = self.alloc_key("act");
                    let binding = self.bind(Act::Plugin {
                        action: self.qualify_action(action),
                        args,
                    });
                    let label = obj
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Open")
                        .to_owned();
                    children.push(PlanNode::Styled {
                        style: Style {
                            variant: Some(ButtonVariant::Ghost),
                            ..Default::default()
                        },
                        content: Box::new(PlanNode::Button {
                            key,
                            label,
                            binding,
                        }),
                    });
                }
                if let Some(body) = obj.get("children") {
                    children.extend(self.lower_list(body, next));
                }
                if let Some(body) = obj.get("body") {
                    children.push(self.lower(body, next));
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            "tabs" => {
                let mut children = Vec::new();
                let mut bar_children = Vec::new();
                if let Some(before) = obj.get("before") {
                    bar_children.extend(self.lower_list(before, next));
                }
                let raw_id =
                    obj.get("id").and_then(Value::as_str).unwrap_or("tabs");
                let tab_ui_key = self.own_id(raw_id);
                let tabs = obj.get("tabs").and_then(Value::as_array);
                let active_idx = tabs
                    .map(|arr| {
                        if let Some(idx) =
                            obj.get("active").and_then(Value::as_u64)
                        {
                            return (idx as usize)
                                .min(arr.len().saturating_sub(1));
                        }
                        if let Some(name) =
                            obj.get("active").and_then(Value::as_str)
                            && let Some(pos) = arr.iter().position(|t| {
                                t.get("label").and_then(Value::as_str)
                                    == Some(name)
                            })
                        {
                            return pos;
                        }
                        arr.iter()
                            .position(|t| {
                                t.get("selected").and_then(Value::as_bool)
                                    == Some(true)
                                    || t.get("active").and_then(Value::as_bool)
                                        == Some(true)
                            })
                            .unwrap_or(0)
                    })
                    .unwrap_or(0);
                if let Some(tabs) = tabs {
                    for (idx, tab) in tabs.iter().take(MAX_CHILDREN).enumerate()
                    {
                        let raw_label = tab
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let label = if raw_label.trim().is_empty() {
                            format!("Tab {}", idx + 1)
                        } else {
                            raw_label.to_owned()
                        };
                        let badge = tab.get("badge").and_then(|v| {
                            v.as_str()
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .or_else(|| v.as_u64().map(|n| n.to_string()))
                                .or_else(|| v.as_i64().map(|n| n.to_string()))
                        });
                        let key = self.alloc_key("tab");
                        let binding = self.bind(Act::Ui {
                            key: tab_ui_key.clone(),
                            value: Some(json!(idx)),
                        });
                        bar_children.push(PlanNode::Styled {
                            style: Style {
                                variant: Some(ButtonVariant::Tab),
                                selected: (idx == active_idx).then_some(true),
                                badge,
                                ..Default::default()
                            },
                            content: Box::new(PlanNode::Button {
                                key,
                                label,
                                binding,
                            }),
                        });
                    }
                }
                if !bar_children.is_empty() {
                    children.push(PlanNode::Styled {
                        style: Style {
                            align: Some(Alignment::Center),
                            spacing: Some(Spacing::Small),
                            ..Default::default()
                        },
                        content: Box::new(PlanNode::Row {
                            key: None,
                            children: bar_children,
                        }),
                    });
                }
                if let Some(active_tab) =
                    tabs.and_then(|arr| arr.get(active_idx))
                    && let Some(body) = active_tab.get("children")
                {
                    children.extend(self.lower_list(body, next));
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            "board" => {
                let mut children = Vec::new();
                if let Some(cols) = obj.get("columns").and_then(Value::as_array)
                {
                    for col in cols.iter().take(MAX_CHILDREN) {
                        if let Some(title) =
                            col.get("title").and_then(Value::as_str)
                        {
                            children.push(styled_text(
                                title.to_owned(),
                                Some(TextHierarchy::Heading),
                                None,
                            ));
                        }
                        if let Some(cards) =
                            col.get("cards").and_then(Value::as_array)
                        {
                            for card in cards.iter().take(MAX_CHILDREN) {
                                if let Some(title) =
                                    card.get("title").and_then(Value::as_str)
                                {
                                    children.push(text_node(title.to_owned()));
                                }
                            }
                        }
                    }
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            "bars" => {
                if obj.get("lit").is_some() {
                    let total = obj
                        .get("total")
                        .and_then(Value::as_u64)
                        .unwrap_or(20)
                        .max(1);
                    let lit = obj
                        .get("lit")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                        .min(total);
                    let tone = (obj.get("look").and_then(Value::as_str)
                        == Some("hot"))
                    .then_some(GraphTone::Warn);
                    return PlanNode::Styled {
                        style: Style {
                            text: Some(TextHierarchy::Caption),
                            tone,
                            meter: Some(format!("{lit}/{total}")),
                            grow: Some(true),
                            ..Default::default()
                        },
                        content: Box::new(text_node(String::new())),
                    };
                }
                let mut children = Vec::new();
                if let Some(bars) = obj.get("bars").and_then(Value::as_array) {
                    for bar in bars.iter().take(MAX_CHILDREN) {
                        if let Some(label) =
                            bar.get("label").and_then(Value::as_str)
                        {
                            children.push(text_node(label.to_owned()));
                        }
                    }
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            "gap" => text_node(String::new()),
            "spacer" => spacer_node(),
            _ => {
                let fallback = obj
                    .get("text")
                    .or_else(|| obj.get("label"))
                    .or_else(|| obj.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                text_node(fallback)
            }
        }
    }
}

fn str_field(obj: &Map<String, Value>, key: &str) -> String {
    obj.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn text_node(text: String) -> PlanNode {
    PlanNode::Text { key: None, text }
}

fn spacer_node() -> PlanNode {
    PlanNode::Styled {
        style: Style {
            grow: Some(true),
            ..Default::default()
        },
        content: Box::new(text_node(String::new())),
    }
}

fn table_cell(
    cell: PlanNode,
    widths: Option<&[f64]>,
    col_idx: usize,
) -> PlanNode {
    let style = match widths {
        Some(ws) if !ws.is_empty() => {
            let total: f64 = ws.iter().copied().sum::<f64>().max(0.1);
            let max_w = ws.iter().copied().fold(0.0_f64, f64::max);
            let w = ws.get(col_idx).copied().unwrap_or(1.0).max(0.1);
            let max_width = if w >= max_w * 0.75 {
                None
            } else {
                Some(((w / total) * 720.0).clamp(64.0, 280.0).round() as u16)
            };
            Style {
                grow: Some(true),
                max_width,
                ..Default::default()
            }
        }
        _ => Style {
            grow: Some(true),
            ..Default::default()
        },
    };
    PlanNode::Styled {
        style,
        content: Box::new(PlanNode::Stack {
            key: None,
            children: vec![cell],
        }),
    }
}

fn styled_text(
    text: String,
    hierarchy: Option<TextHierarchy>,
    tone: Option<GraphTone>,
) -> PlanNode {
    let node = text_node(text);
    if hierarchy.is_none() && tone.is_none() {
        return node;
    }
    PlanNode::Styled {
        style: Style {
            text: hierarchy,
            tone,
            ..Default::default()
        },
        content: Box::new(node),
    }
}

fn parse_tone(tone: Option<&str>) -> Option<GraphTone> {
    match tone? {
        "good" | "ok" | "green" => Some(GraphTone::Good),
        "warn" | "amber" | "yellow" => Some(GraphTone::Warn),
        "bad" | "err" | "error" | "red" => Some(GraphTone::Bad),
        "info" | "accent" | "blue" => Some(GraphTone::Info),
        _ => Some(GraphTone::Neutral),
    }
}

/// Merges child [`Node`]s into a single [`PlanNode`] child list, rebasing
/// binding references, fetch mount tokens, and control keys so sibling children
/// never collide.
#[allow(clippy::type_complexity)]
fn merge_children(
    children: impl IntoIterator<Item = Node>,
) -> (
    Vec<PlanNode>,
    BTreeMap<u64, Act>,
    BTreeMap<String, InputMeta>,
    BTreeMap<u64, FetchSpec>,
) {
    let mut nodes = Vec::new();
    let mut bindings = BTreeMap::new();
    let mut inputs = BTreeMap::new();
    let mut fetches = BTreeMap::new();
    let mut next_binding: u64 = 1;
    let mut next_mount: u64 = 1;

    for (child_idx, child) in children.into_iter().enumerate() {
        match child {
            Node::Plan {
                mut root,
                bindings: child_bindings,
                inputs: child_inputs,
                fetches: child_fetches,
            } => {
                let binding_offset = next_binding.saturating_sub(1);
                let mut max_binding = 0u64;
                for (id, act) in child_bindings {
                    max_binding = max_binding.max(id);
                    bindings.insert(id + binding_offset, act);
                }
                if max_binding > 0 {
                    next_binding += max_binding;
                }
                let mount_offset = next_mount.saturating_sub(1);
                let mut max_mount = 0u64;
                for (id, spec) in child_fetches {
                    max_mount = max_mount.max(id);
                    fetches.insert(id + mount_offset, spec);
                }
                if max_mount > 0 {
                    next_mount += max_mount;
                }
                rebase_plan_node(
                    &mut root,
                    binding_offset,
                    mount_offset,
                    child_idx,
                );
                inputs.extend(child_inputs);
                nodes.push(root);
            }
            Node::Fetched { key, fetch } => {
                let mount_id = next_mount;
                next_mount += 1;
                fetches.insert(mount_id, FetchSpec { key, fetch });
                nodes.push(PlanNode::Mount {
                    key: NodeKey(format!("c{child_idx}-fetch-{mount_id}")),
                    token: MountToken(mount_id),
                });
            }
        }
    }
    (nodes, bindings, inputs, fetches)
}

fn rebase_plan_node(
    node: &mut PlanNode,
    binding_offset: u64,
    mount_offset: u64,
    child_idx: usize,
) {
    match node {
        PlanNode::Styled { content, .. } => {
            rebase_plan_node(content, binding_offset, mount_offset, child_idx);
        }
        PlanNode::Row { children, .. } | PlanNode::Stack { children, .. } => {
            for c in children {
                rebase_plan_node(c, binding_offset, mount_offset, child_idx);
            }
        }
        PlanNode::Header { header, content } => {
            rebase_plan_node(header, binding_offset, mount_offset, child_idx);
            rebase_plan_node(content, binding_offset, mount_offset, child_idx);
        }
        PlanNode::Footer { footer, content } => {
            rebase_plan_node(footer, binding_offset, mount_offset, child_idx);
            rebase_plan_node(content, binding_offset, mount_offset, child_idx);
        }
        PlanNode::Split { rail, content, .. } => {
            rebase_plan_node(rail, binding_offset, mount_offset, child_idx);
            rebase_plan_node(content, binding_offset, mount_offset, child_idx);
        }
        PlanNode::Button { key, binding, .. } => {
            if binding_offset > 0 {
                binding.0 += binding_offset;
            }
            if child_idx > 0 {
                key.0 = format!("c{child_idx}-{}", key.0);
            }
        }
        PlanNode::Input { key, submit, .. } => {
            if let Some(b) = submit
                && binding_offset > 0
            {
                b.0 += binding_offset;
            }
            if child_idx > 0 {
                key.0 = format!("c{child_idx}-{}", key.0);
            }
        }
        PlanNode::Graph { key, nodes, .. } => {
            if child_idx > 0 {
                key.0 = format!("c{child_idx}-{}", key.0);
            }
            for gn in nodes {
                if let Some(b) = &mut gn.binding
                    && binding_offset > 0
                {
                    b.0 += binding_offset;
                }
            }
        }
        PlanNode::Mount { key, token } => {
            if mount_offset > 0 {
                token.0 += mount_offset;
            }
            if child_idx > 0 {
                key.0 = format!("c{child_idx}-{}", key.0);
            }
        }
        PlanNode::Text { .. }
        | PlanNode::Prose { .. }
        | PlanNode::Code { .. }
        | PlanNode::Rule { .. }
        | PlanNode::Badge { .. }
        | PlanNode::VirtualList { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_heights_reach_the_plan_in_rems() {
        for rems in [4.0, 12.5, 16.0, 40.0] {
            let value = serde_json::json!({"piece":"graph","height":rems,"nodes":[],"edges":[]});
            let Node::Plan { root, .. } = Node::lower(&value, None) else {
                panic!()
            };
            let PlanNode::Graph { height, .. } = &root else {
                panic!()
            };
            assert_eq!(f64::from(*height), rems);
            let mut raw = serde_json::to_value(&root).unwrap();
            assert_eq!(PlanNode::decode(raw.clone()).unwrap(), root);
            raw["height"] = serde_json::json!(256);
            assert!(PlanNode::decode(raw).is_err());
        }
    }

    #[test]
    fn a_piece_cannot_pick_a_different_plugin_or_submit_a_host_fetch() {
        let opts = PieceSource {
            plugin: "demo",
            action_prefix: "luau/",
            map_link: None,
            app_credentials: false,
            submit_action: None,
        };
        for local in [
            "luau/peer/accept",
            "luau-app/peer/grant",
            "luau-project/peer/close",
        ] {
            let button = Node::lower(
                &json!({"piece": "button", "action": local}),
                Some(&opts),
            );
            let (_, bindings, _) = button.plan_parts().expect("button");
            assert!(
                matches!(bindings.values().next(), Some(Act::Plugin { action, .. })
                if action == &format!("luau/demo/{local}")),
                "{bindings:?}"
            );
        }
        let fetch =
            json!({"piece": "fetched", "key":"a", "fetch":{"plugin":"peer"}});
        for piece in
            [fetch.clone(), json!({"piece":"stack", "children":[fetch]})]
        {
            assert!(
                matches!(Node::lower(&piece, Some(&opts)), Node::Plan { fetches, .. } if fetches.is_empty())
            );
        }
    }

    #[test]
    fn broken_links_have_no_navigation_binding() {
        for to in [
            Value::Null,
            json!(""),
            json!({"page":"  "}),
            json!({"plugin":"peer"}),
            json!({"page":"notes","params":{"x":7}}),
        ] {
            let button =
                Node::piece(&json!({"piece":"link","label":"Title","to":to}));
            assert!(
                matches!(button.plan_parts(),
                Some((PlanNode::Text{text, ..}, bindings, _)) if text == "Title" && bindings.is_empty()),
                "{button:?}"
            );
        }
    }

    #[test]
    fn lower_qualifies_actions_and_links() {
        let piece = json!({
            "piece": "stack",
            "children": [
                { "piece": "button", "label": "Add", "action": "add", "args": { "n": 1 } },
                { "piece": "link", "label": "Open", "to": { "page": "details" } },
            ]
        });
        let opts = PieceSource {
            plugin: "demo",
            action_prefix: "luau/",
            map_link: None,
            app_credentials: false,
            submit_action: None,
        };
        let lowered = Node::lower(&piece, Some(&opts));
        let (_, bindings, _) = lowered.plan_parts().expect("plan");
        assert!(bindings.values().any(|act| matches!(
            act,
            Act::Plugin { action, .. } if action == "luau/demo/add"
        )));
        assert!(bindings.values().any(|act| matches!(
            act,
            Act::Navigate(link) if link.page == "details"
        )));
    }

    #[test]
    fn card_preserves_nested_fetched_subtrees_as_mount_tokens() {
        let first = Node::Fetched {
            key: "settings-view/a".into(),
            fetch: json!({ "act": "settings_view", "plugin": "heiko-memory" }),
        };
        let second = Node::Fetched {
            key: "settings-view/b".into(),
            fetch: json!({ "act": "settings_view", "plugin": "heiko-compaction" }),
        };
        let wrapped = Node::stack([Node::card([first]), Node::card([second])]);
        let roundtripped: Node =
            serde_json::from_value(wrapped.value()).expect("json roundtrip");
        let Node::Plan { fetches, .. } = roundtripped else {
            panic!("expected Node::Plan");
        };
        assert_eq!(fetches.len(), 2);
        assert_eq!(fetches[&1].key, "settings-view/a");
        assert_eq!(fetches[&1].fetch["act"], "settings_view");
        assert_eq!(fetches[&2].key, "settings-view/b");
        assert_eq!(fetches[&2].fetch["plugin"], "heiko-compaction");
    }

    fn assert_valid_plan(node: &Node) -> &PlanNode {
        let (root, _, _) = node.plan_parts().expect("expected Node::Plan");
        heiko_ui_client::plan::Plan::new(
            root.clone(),
            heiko_ui_client::plan::Limits::default(),
        )
        .expect("lowered plan must satisfy Plan::new validation");
        root
    }

    #[test]
    fn lower_rich_to_prose_and_num_to_badge() {
        let rich = Node::lower(
            &json!({ "piece": "rich", "text": "**bold** and `code`" }),
            None,
        );
        let root = assert_valid_plan(&rich);
        assert!(matches!(
            root,
            PlanNode::Prose { markdown, .. } if markdown == "**bold** and `code`"
        ));

        let num = Node::lower(&json!({ "piece": "num", "text": "21" }), None);
        let root = assert_valid_plan(&num);
        assert!(matches!(
            root,
            PlanNode::Badge { text, hot: false, .. } if text == "21"
        ));
    }

    #[test]
    fn lower_spacer_sets_grow_true() {
        let spacer = Node::lower(&json!({ "piece": "spacer" }), None);
        let root = assert_valid_plan(&spacer);
        assert!(matches!(
            root,
            PlanNode::Styled {
                style: Style { grow: Some(true), .. },
                content,
            } if matches!(content.as_ref(), PlanNode::Text { text, .. } if text.is_empty())
        ));
    }

    #[test]
    fn lower_header_uses_horizontal_row_with_spacer_before_actions() {
        let header = Node::lower(
            &json!({
                "piece": "header",
                "title": "Suggestions",
                "meta": [{ "piece": "num", "text": "2" }],
                "actions": [{ "piece": "button", "label": "Refresh", "action": "refresh" }]
            }),
            None,
        );
        let root = assert_valid_plan(&header);
        let PlanNode::Styled { style, content } = root else {
            panic!("expected styled row for header");
        };
        assert_eq!(style.align, Some(Alignment::Center));
        assert_eq!(style.spacing, Some(Spacing::Small));
        let PlanNode::Row { children, .. } = content.as_ref() else {
            panic!("expected Row inside header");
        };
        assert_eq!(children.len(), 4);
        assert!(matches!(
            &children[1],
            PlanNode::Badge { text, .. } if text == "2"
        ));
        assert!(matches!(
            &children[2],
            PlanNode::Styled {
                style: Style {
                    grow: Some(true),
                    ..
                },
                ..
            }
        ));
        assert!(matches!(
            &children[3],
            PlanNode::Styled { content, .. } if matches!(content.as_ref(), PlanNode::Button { label, .. } if label == "Refresh")
        ));
    }

    #[test]
    fn lower_tabs_preserves_before_and_only_renders_active_tab_body() {
        let tabs = Node::lower(
            &json!({
                "piece": "tabs",
                "id": "mem-tabs",
                "before": [
                    { "piece": "search", "id": "q", "placeholder": "Search memories" }
                ],
                "tabs": [
                    { "label": "Wake view", "badge": "3", "children": [{ "piece": "text", "text": "wake-item" }] },
                    { "label": "All memories", "badge": "10", "children": [{ "piece": "text", "text": "all-item" }] }
                ]
            }),
            None,
        );
        let root = assert_valid_plan(&tabs);
        let PlanNode::Stack { children, .. } = root else {
            panic!("expected Stack for tabs");
        };
        assert_eq!(children.len(), 2);
        let PlanNode::Styled { content, .. } = &children[0] else {
            panic!("expected styled Row for tab bar");
        };
        let PlanNode::Row {
            children: bar_children,
            ..
        } = content.as_ref()
        else {
            panic!("expected Row for tab bar");
        };
        assert_eq!(bar_children.len(), 3);
        assert!(matches!(&bar_children[0], PlanNode::Input { .. }));
        assert!(matches!(
            &bar_children[1],
            PlanNode::Styled {
                style: Style {
                    variant: Some(ButtonVariant::Tab),
                    selected: Some(true),
                    badge: Some(b),
                    ..
                },
                ..
            } if b == "3"
        ));
        assert!(matches!(
            &bar_children[2],
            PlanNode::Styled {
                style: Style {
                    variant: Some(ButtonVariant::Tab),
                    selected: None,
                    badge: Some(b),
                    ..
                },
                ..
            } if b == "10"
        ));
        assert!(matches!(
            &children[1],
            PlanNode::Text { text, .. } if text == "wake-item"
        ));
    }

    #[test]
    fn lower_table_uses_table_head_and_horizontal_body_rows_with_widths() {
        let table = Node::lower(
            &json!({
                "piece": "table",
                "head": ["Skill", "What it is for", "Files"],
                "widths": [2.2, 7, 1],
                "rows": [
                    [
                        { "piece": "rich", "text": "**rust**" },
                        { "piece": "text", "text": "Write Rust code" },
                        { "piece": "num", "text": "3" }
                    ]
                ]
            }),
            None,
        );
        let root = assert_valid_plan(&table);
        let PlanNode::Stack { children, .. } = root else {
            panic!("expected Stack for table");
        };
        assert_eq!(children.len(), 2);
        let PlanNode::Styled {
            style: head_style,
            content: head_content,
        } = &children[0]
        else {
            panic!("expected styled head row");
        };
        assert_eq!(head_style.surface, Some(Surface::TableHead));
        let PlanNode::Row {
            children: head_cells,
            ..
        } = head_content.as_ref()
        else {
            panic!("expected Row for table head");
        };
        assert_eq!(head_cells.len(), 3);

        let PlanNode::Styled {
            content: body_content,
            ..
        } = &children[1]
        else {
            panic!("expected styled body row");
        };
        let PlanNode::Row {
            children: body_cells,
            ..
        } = body_content.as_ref()
        else {
            panic!("expected horizontal Row for table body");
        };
        assert_eq!(body_cells.len(), 3);
        // Middle column has the largest width share (7), so no max_width cap.
        assert!(matches!(
            &body_cells[1],
            PlanNode::Styled {
                style: Style {
                    grow: Some(true),
                    max_width: None,
                    ..
                },
                ..
            }
        ));
        // Narrow columns get a proportional max_width cap.
        assert!(matches!(
            &body_cells[0],
            PlanNode::Styled {
                style: Style {
                    grow: Some(true),
                    max_width: Some(_),
                    ..
                },
                ..
            }
        ));
    }

    #[test]
    fn lower_bars_lit_total_and_section_and_status_and_button_icon() {
        let bars = Node::lower(
            &json!({ "piece": "bars", "lit": 2, "total": 5 }),
            None,
        );
        let root = assert_valid_plan(&bars);
        assert!(matches!(
            root,
            PlanNode::Styled {
                style: Style {
                    meter: Some(m),
                    grow: Some(true),
                    ..
                },
                ..
            } if m == "2/5"
        ));

        let status = Node::lower(
            &json!({ "piece": "status", "state": "working", "count": null, "label": null }),
            None,
        );
        let root = assert_valid_plan(&status);
        assert!(matches!(
            root,
            PlanNode::Styled {
                style: Style { mark: Some(m), .. },
                ..
            } if m == "working"
        ));

        let section = Node::lower(
            &json!({
                "piece": "section",
                "id": "todo-band",
                "title": "",
                "open": true,
                "lead": [
                    { "piece": "bars", "lit": 1, "total": 3 },
                    { "piece": "num", "text": "1 of 3" }
                ],
                "children": [
                    { "piece": "text", "text": "Step 1" }
                ]
            }),
            None,
        );
        let root = assert_valid_plan(&section);
        let PlanNode::Stack { children, .. } = root else {
            panic!("expected Stack for section");
        };
        assert_eq!(children.len(), 3);
        assert!(matches!(
            &children[0],
            PlanNode::Styled {
                style: Style { align: Some(Alignment::Center), .. },
                content,
            } if matches!(content.as_ref(), PlanNode::Row { children: lead, .. } if lead.len() == 3)
        ));
        assert!(matches!(&children[1], PlanNode::Rule { .. }));

        let btn = Node::lower(
            &json!({
                "piece": "button",
                "label": "All memories",
                "action": "heiko.open",
                "icon": "back"
            }),
            None,
        );
        let root = assert_valid_plan(&btn);
        assert!(matches!(
            root,
            PlanNode::Styled {
                style: Style { icon: Some(ic), .. },
                ..
            } if ic == "back"
        ));
    }
}

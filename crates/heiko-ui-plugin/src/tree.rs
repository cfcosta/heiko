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
    Editor,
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
use serde::{Deserialize, Deserializer, Serialize, de::IgnoredAny};
use serde_json::{Map, Value};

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

#[derive(Deserialize)]
#[serde(untagged)]
enum OrIgnore<T> {
    Ok(T),
    Ignore(IgnoredAny),
}

impl<T> OrIgnore<T> {
    fn into_option(self) -> Option<T> {
        match self {
            Self::Ok(value) => Some(value),
            Self::Ignore(_) => None,
        }
    }

    fn unwrap_or_default(self) -> T
    where
        T: Default,
    {
        self.into_option().unwrap_or_default()
    }
}

fn lenient_opt<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(OrIgnore::<T>::deserialize(deserializer)?.into_option())
}

fn lenient_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(OrIgnore::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn default_true() -> bool {
    true
}

fn lenient_true<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(OrIgnore::<bool>::deserialize(deserializer)?
        .into_option()
        .unwrap_or(true))
}

fn present_lenient_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Some(
        OrIgnore::<u64>::deserialize(deserializer)?
            .into_option()
            .unwrap_or(0),
    ))
}

fn some_value<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

#[derive(Deserialize)]
#[serde(untagged)]
enum LinkWire {
    Page(String),
    Link(Link),
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum ToneWire {
    #[serde(alias = "ok", alias = "green")]
    Good,
    #[serde(alias = "amber", alias = "yellow")]
    Warn,
    #[serde(alias = "err", alias = "error", alias = "red")]
    Bad,
    #[serde(alias = "accent", alias = "blue")]
    Info,
    #[serde(other)]
    Neutral,
}

impl From<ToneWire> for GraphTone {
    fn from(tone: ToneWire) -> Self {
        match tone {
            ToneWire::Good => Self::Good,
            ToneWire::Warn => Self::Warn,
            ToneWire::Bad => Self::Bad,
            ToneWire::Info => Self::Info,
            ToneWire::Neutral => Self::Neutral,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ButtonKind {
    Primary,
    Danger,
    #[serde(alias = "plain")]
    Ghost,
    #[default]
    #[serde(other)]
    Secondary,
}

impl From<ButtonKind> for ButtonVariant {
    fn from(kind: ButtonKind) -> Self {
        match kind {
            ButtonKind::Primary => Self::Primary,
            ButtonKind::Danger => Self::Danger,
            ButtonKind::Ghost => Self::Ghost,
            ButtonKind::Secondary => Self::Secondary,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ScalarText {
    Str(String),
    U64(u64),
    I64(i64),
}

impl ScalarText {
    fn into_non_empty(self) -> Option<String> {
        match self {
            Self::Str(s) if !s.is_empty() => Some(s),
            Self::Str(_) => None,
            Self::U64(n) => Some(n.to_string()),
            Self::I64(n) => Some(n.to_string()),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TabActive {
    Index(u64),
    Label(String),
}

#[derive(Default, Deserialize)]
struct SegmentChoiceWire {
    #[serde(default, deserialize_with = "lenient_default")]
    label: String,
    #[serde(default)]
    value: Value,
}

#[derive(Default, Deserialize)]
struct KeyValueWire {
    #[serde(default, deserialize_with = "lenient_default")]
    key: String,
    #[serde(default, deserialize_with = "lenient_default")]
    value: String,
}

#[derive(Default, Deserialize)]
struct GraphNodeWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    id: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    x: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    y: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    to: Option<LinkWire>,
    #[serde(default, deserialize_with = "lenient_opt")]
    tone: Option<ToneWire>,
    #[serde(default, deserialize_with = "lenient_default")]
    focus: bool,
}

#[derive(Default, Deserialize)]
struct TabWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    badge: Option<ScalarText>,
    #[serde(default, deserialize_with = "lenient_default")]
    selected: bool,
    #[serde(default, deserialize_with = "lenient_default")]
    active: bool,
    #[serde(default, deserialize_with = "lenient_default")]
    children: Vec<Value>,
}

#[derive(Default, Deserialize)]
struct BoardColumnWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    title: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    badge: Option<ScalarText>,
    #[serde(default, deserialize_with = "lenient_default")]
    items: Vec<Value>,
    #[serde(default, deserialize_with = "lenient_default")]
    cards: Vec<OrIgnore<BoardCardWire>>,
}

#[derive(Default, Deserialize)]
struct BoardCardWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    title: Option<String>,
}

#[derive(Default, Deserialize)]
struct DetailRowWire {
    #[serde(default, deserialize_with = "lenient_default")]
    label: String,
    #[serde(default)]
    value: Value,
}

#[derive(Default, Deserialize)]
struct ChartPointWire {
    #[serde(default, deserialize_with = "lenient_default")]
    label: String,
    #[serde(default, deserialize_with = "lenient_default")]
    value: f64,
    #[serde(default, deserialize_with = "lenient_opt")]
    tone: Option<ToneWire>,
}

#[derive(Default, Deserialize)]
struct TimelineItemWire {
    #[serde(default, deserialize_with = "lenient_default")]
    date: String,
    #[serde(default, deserialize_with = "lenient_default")]
    title: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    detail: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    badge: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    tone: Option<ToneWire>,
    #[serde(default, deserialize_with = "lenient_default")]
    children: Vec<Value>,
}

#[derive(Default, Deserialize)]
struct BarWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    label: Option<String>,
}

#[derive(Deserialize)]
struct StepWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    tool: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    title: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    name: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    verb: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    subject: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    text: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    receipt: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    detail: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    sub: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    summary: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    to: Option<LinkWire>,
    #[serde(default, deserialize_with = "lenient_opt")]
    action: Option<String>,
    #[serde(default = "empty_object")]
    args: Value,
    #[serde(default, deserialize_with = "lenient_default")]
    children: Vec<Value>,
    #[serde(default, deserialize_with = "some_value")]
    body: Option<Value>,
}

#[derive(Deserialize)]
struct FallbackWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    text: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireNode {
    Piece(Box<PieceWire>),
    Fallback(FallbackWire),
    Text(String),
    Empty(IgnoredAny),
}

#[derive(Deserialize)]
#[serde(tag = "piece", rename_all = "snake_case")]
enum PieceWire {
    #[serde(alias = "scroll")]
    Stack {
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    Modal {
        #[serde(default, deserialize_with = "lenient_default")]
        title: String,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
        #[serde(default, deserialize_with = "lenient_opt")]
        dismiss: Option<String>,
    },
    List {
        #[serde(default, deserialize_with = "lenient_default")]
        items: Vec<Value>,
    },
    Card {
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    Ask {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
        #[serde(default, deserialize_with = "lenient_default")]
        answers: Vec<Value>,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    #[serde(alias = "line")]
    Row {
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    #[serde(alias = "say", alias = "empty", alias = "marked")]
    Text {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Rich {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Mono {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Num {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    #[serde(alias = "figure")]
    Heading {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Title {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        sub: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        subtitle: Option<String>,
    },
    Toned {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
        #[serde(default, deserialize_with = "lenient_default")]
        mono: bool,
        #[serde(default, deserialize_with = "lenient_opt")]
        tone: Option<ToneWire>,
    },
    #[serde(alias = "pill")]
    Badge {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
        #[serde(default, deserialize_with = "lenient_default")]
        hot: bool,
    },
    #[serde(alias = "markdown")]
    Prose {
        #[serde(default, deserialize_with = "lenient_opt")]
        markdown: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        text: Option<String>,
    },
    #[serde(alias = "diff")]
    Code {
        #[serde(default, deserialize_with = "lenient_opt")]
        lang: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Rule,
    Button {
        #[serde(default, deserialize_with = "lenient_default")]
        label: String,
        #[serde(default, deserialize_with = "lenient_default")]
        action: String,
        #[serde(default = "empty_object")]
        args: Value,
        #[serde(default, deserialize_with = "lenient_default")]
        kind: ButtonKind,
        #[serde(default, deserialize_with = "lenient_opt")]
        disabled: Option<bool>,
        #[serde(default, deserialize_with = "lenient_opt")]
        icon: Option<String>,
    },
    Link {
        #[serde(default, deserialize_with = "lenient_default")]
        label: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        to: Option<LinkWire>,
    },
    Toggle {
        #[serde(default, deserialize_with = "lenient_opt")]
        label: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        key: String,
    },
    Switch {
        #[serde(default, deserialize_with = "lenient_default")]
        label: String,
        #[serde(default, deserialize_with = "lenient_default")]
        action: String,
        #[serde(default = "empty_object")]
        args: Value,
        #[serde(default, deserialize_with = "lenient_default")]
        on: bool,
        #[serde(default, deserialize_with = "lenient_opt")]
        detail: Option<String>,
    },
    Choice {
        #[serde(default, deserialize_with = "lenient_default")]
        id: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        label: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        options: Vec<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        initial: Option<String>,
    },
    Segments {
        #[serde(default, deserialize_with = "lenient_default")]
        action: String,
        #[serde(default = "empty_object")]
        args: Value,
        #[serde(default, deserialize_with = "some_value")]
        picked: Option<Value>,
        #[serde(default, deserialize_with = "lenient_default")]
        choices: Vec<OrIgnore<SegmentChoiceWire>>,
    },
    Section {
        #[serde(default = "default_true", deserialize_with = "lenient_true")]
        open: bool,
        #[serde(default, deserialize_with = "lenient_default")]
        title: String,
        #[serde(default, deserialize_with = "lenient_default")]
        lead: Vec<Value>,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    #[serde(alias = "field")]
    Setting {
        #[serde(default, deserialize_with = "lenient_default")]
        label: String,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    Header {
        #[serde(default, deserialize_with = "lenient_default")]
        title: String,
        #[serde(default, deserialize_with = "lenient_default")]
        meta: Vec<Value>,
        #[serde(default, deserialize_with = "lenient_opt")]
        right: Option<Vec<Value>>,
        #[serde(default, deserialize_with = "lenient_opt")]
        actions: Option<Vec<Value>>,
    },
    Table {
        #[serde(default, deserialize_with = "lenient_opt")]
        widths: Option<Vec<OrIgnore<f64>>>,
        #[serde(default, deserialize_with = "lenient_default")]
        head: Vec<OrIgnore<String>>,
        #[serde(default, deserialize_with = "lenient_default")]
        rows: Vec<OrIgnore<Vec<Value>>>,
    },
    Rows {
        #[serde(default, deserialize_with = "lenient_default")]
        rows: Vec<OrIgnore<KeyValueWire>>,
    },
    Secret {
        #[serde(default, deserialize_with = "lenient_opt")]
        name: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        placeholder: Option<String>,
    },
    #[serde(alias = "search")]
    Input {
        #[serde(default, deserialize_with = "lenient_default")]
        id: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        placeholder: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        label: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        multiline: bool,
        #[serde(default, deserialize_with = "lenient_default")]
        keep: bool,
        #[serde(default, deserialize_with = "lenient_opt")]
        action: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        submit: Option<String>,
        #[serde(default = "empty_object")]
        args: Value,
    },
    Graph {
        #[serde(default, deserialize_with = "lenient_opt")]
        height: Option<f64>,
        #[serde(default, deserialize_with = "lenient_default")]
        nodes: Vec<OrIgnore<GraphNodeWire>>,
        #[serde(default, deserialize_with = "lenient_default")]
        edges: Vec<OrIgnore<[String; 2]>>,
    },
    Status {
        #[serde(default, deserialize_with = "lenient_opt")]
        state: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        count: Option<ScalarText>,
        #[serde(default, deserialize_with = "lenient_opt")]
        label: Option<String>,
    },
    #[serde(
        alias = "rule_row",
        alias = "server",
        alias = "change",
        alias = "note"
    )]
    Step(Box<StepWire>),
    Tabs {
        #[serde(default, deserialize_with = "lenient_default")]
        before: Vec<Value>,
        #[serde(default, deserialize_with = "lenient_opt")]
        id: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        active: Option<TabActive>,
        #[serde(default, deserialize_with = "lenient_opt")]
        tabs: Option<Vec<OrIgnore<TabWire>>>,
    },
    Board {
        #[serde(default, deserialize_with = "lenient_default")]
        columns: Vec<OrIgnore<BoardColumnWire>>,
    },
    Progress {
        #[serde(default, deserialize_with = "lenient_default")]
        value: u64,
        #[serde(default, deserialize_with = "lenient_opt")]
        label: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        tone: Option<ToneWire>,
    },
    Alert {
        #[serde(default, deserialize_with = "lenient_opt")]
        tone: Option<ToneWire>,
        #[serde(default, deserialize_with = "lenient_opt")]
        title: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Metric {
        #[serde(default, deserialize_with = "lenient_default")]
        label: String,
        #[serde(default, deserialize_with = "lenient_default")]
        value: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        delta: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        tone: Option<ToneWire>,
    },
    Details {
        #[serde(default, deserialize_with = "lenient_default")]
        rows: Vec<OrIgnore<DetailRowWire>>,
    },
    Disclosure {
        #[serde(default, deserialize_with = "lenient_default")]
        title: String,
        #[serde(default, deserialize_with = "lenient_default")]
        open: bool,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    Chart {
        #[serde(default, deserialize_with = "lenient_opt")]
        title: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        unit: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        series: Vec<OrIgnore<ChartPointWire>>,
    },
    Timeline {
        #[serde(default, deserialize_with = "lenient_default")]
        items: Vec<OrIgnore<TimelineItemWire>>,
    },
    Drawer {
        #[serde(default, deserialize_with = "lenient_default")]
        trigger: String,
        #[serde(default, deserialize_with = "lenient_default")]
        title: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        kind: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    Bars {
        #[serde(default, deserialize_with = "present_lenient_u64")]
        lit: Option<u64>,
        #[serde(default, deserialize_with = "lenient_opt")]
        total: Option<u64>,
        #[serde(default, deserialize_with = "lenient_opt")]
        look: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        bars: Vec<OrIgnore<BarWire>>,
    },
    Gap,
    Spacer,
}

struct PieceLowerer<'a> {
    source: Option<&'a PieceSource<'a>>,
    next_id: u64,
    bindings: BTreeMap<u64, Act>,
}

impl<'a> PieceLowerer<'a> {
    fn new(source: Option<&'a PieceSource<'a>>) -> Self {
        Self {
            source,
            next_id: 1,
            bindings: BTreeMap::new(),
        }
    }

    fn text_input(
        &mut self,
        field: String,
        placeholder: Option<String>,
        multiline: bool,
        action: Option<String>,
        keep: bool,
    ) -> PlanNode {
        let submit = action.map(|action| {
            self.bind(Act::Submit {
                field: field.clone(),
                action,
                keep,
            })
        });
        let editor = if multiline {
            Editor::Multiline
        } else {
            Editor::Line
        };
        self.input(field, editor, placeholder, submit)
    }

    fn secret(
        &mut self,
        key: crate::credentials::PluginKey,
        placeholder: Option<String>,
    ) -> PlanNode {
        let field = key.field();
        let submit = self.bind(Act::SaveKey(key));
        self.input(field, Editor::Secret, placeholder, Some(submit))
    }

    fn input(
        &mut self,
        field: String,
        editor: Editor,
        placeholder: Option<String>,
        submit: Option<BindingRef>,
    ) -> PlanNode {
        PlanNode::Input {
            key: self.alloc_key("input"),
            label: placeholder.clone().unwrap_or_else(|| field.clone()),
            field,
            editor,
            placeholder,
            submit,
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

    fn qualify_link(&self, to: Option<LinkWire>) -> Option<Link> {
        let link = match to? {
            LinkWire::Page(page) => Link::page(page),
            LinkWire::Link(link) => link,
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

    fn lower_list(&mut self, items: &[Value], depth: usize) -> Vec<PlanNode> {
        items
            .iter()
            .take(MAX_CHILDREN)
            .map(|item| self.lower(item, depth))
            .collect()
    }

    fn lower(&mut self, value: &Value, depth: usize) -> PlanNode {
        if depth > MAX_DEPTH {
            return text_node(String::new());
        }
        let wire = match WireNode::deserialize(value) {
            Ok(wire) => wire,
            Err(_) => return text_node(String::new()),
        };
        match wire {
            WireNode::Text(text) => text_node(text),
            WireNode::Empty(_) => text_node(String::new()),
            WireNode::Fallback(fallback) => text_node(
                fallback
                    .text
                    .or(fallback.label)
                    .or(fallback.name)
                    .unwrap_or_default(),
            ),
            WireNode::Piece(piece) => self.lower_piece(*piece, depth + 1),
        }
    }

    fn lower_piece(&mut self, piece: PieceWire, next: usize) -> PlanNode {
        match piece {
            PieceWire::Stack { children } => PlanNode::Stack {
                key: None,
                children: self.lower_list(&children, next),
            },
            PieceWire::Modal {
                title,
                children: raw_children,
                dismiss,
            } => {
                let mut children = Vec::new();
                if !title.is_empty() {
                    children.push(styled_text(
                        title,
                        Some(TextHierarchy::Heading),
                        None,
                    ));
                }
                children.extend(self.lower_list(&raw_children, next));
                if let Some(dismiss) = dismiss {
                    let key = self.alloc_key("dismiss");
                    let binding = self.bind(Act::Plugin {
                        action: self.qualify_action(&dismiss),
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
            PieceWire::List { items } => PlanNode::Stack {
                key: None,
                children: self.lower_list(&items, next),
            },
            PieceWire::Card { children } => PlanNode::Styled {
                style: Style {
                    surface: Some(Surface::Card),
                    ..Default::default()
                },
                content: Box::new(PlanNode::Stack {
                    key: None,
                    children: self.lower_list(&children, next),
                }),
            },
            PieceWire::Ask {
                text,
                answers,
                children: raw_children,
            } => {
                let mut children = Vec::new();
                if !text.is_empty() {
                    children.push(text_node(text));
                }
                let answers = self.lower_list(&answers, next);
                if !answers.is_empty() {
                    children.push(PlanNode::Stack {
                        key: None,
                        children: answers,
                    });
                }
                children.extend(self.lower_list(&raw_children, next));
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
            PieceWire::Row { children } => PlanNode::Row {
                key: None,
                children: self.lower_list(&children, next),
            },
            PieceWire::Text { text } => text_node(text),
            PieceWire::Rich { text } => PlanNode::Prose {
                key: None,
                markdown: text,
            },
            PieceWire::Mono { text } => {
                styled_text(text, Some(TextHierarchy::Mono), None)
            }
            PieceWire::Num { text } => PlanNode::Badge {
                key: None,
                text,
                hot: false,
            },
            PieceWire::Heading { text } => {
                styled_text(text, Some(TextHierarchy::Heading), None)
            }
            PieceWire::Title {
                text,
                sub,
                subtitle,
            } => {
                let mut children =
                    vec![styled_text(text, Some(TextHierarchy::Title), None)];
                if let Some(sub) = sub.or(subtitle).filter(|s| !s.is_empty()) {
                    children.push(styled_text(
                        sub,
                        Some(TextHierarchy::Caption),
                        None,
                    ));
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            PieceWire::Toned { text, mono, tone } => styled_text(
                text,
                mono.then_some(TextHierarchy::Mono),
                tone.map(Into::into),
            ),
            PieceWire::Badge { text, hot } => PlanNode::Badge {
                key: None,
                text,
                hot,
            },
            PieceWire::Prose { markdown, text } => PlanNode::Prose {
                key: None,
                markdown: markdown.or(text).unwrap_or_default(),
            },
            PieceWire::Code { lang, text } => PlanNode::Code {
                key: None,
                lang,
                text,
            },
            PieceWire::Rule => PlanNode::Rule { key: None },
            PieceWire::Button {
                label: raw_label,
                action,
                args,
                kind,
                disabled,
                icon,
            } => {
                let label = if raw_label.trim().is_empty() {
                    "Action".to_owned()
                } else {
                    raw_label
                };
                let key = self.alloc_key("btn");
                let binding = self.bind(Act::Plugin {
                    action: self.qualify_action(&action),
                    args,
                });
                let icon = icon.filter(|s| !s.is_empty());
                PlanNode::Styled {
                    style: Style {
                        variant: Some(kind.into()),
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
            PieceWire::Link { label, to } => {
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
            PieceWire::Toggle { label, key: ui_key } => {
                let label = label.unwrap_or_else(|| "Toggle".to_owned());
                let key = self.alloc_key("toggle");
                let binding = self.bind(Act::Ui {
                    key: ui_key,
                    value: Some(Value::Bool(true)),
                });
                PlanNode::Button {
                    key,
                    label,
                    binding,
                }
            }
            PieceWire::Switch {
                label,
                action,
                args,
                on,
                detail,
            } => {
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
                if let Some(detail) = detail.filter(|d| !d.is_empty()) {
                    PlanNode::Stack {
                        key: None,
                        children: vec![
                            switch,
                            styled_text(
                                detail,
                                Some(TextHierarchy::Caption),
                                None,
                            ),
                        ],
                    }
                } else {
                    switch
                }
            }
            PieceWire::Choice {
                id,
                label,
                options,
                initial,
            } => {
                let mut pills = Vec::new();
                for option in options.into_iter().take(MAX_CHILDREN) {
                    let is_selected =
                        initial.as_deref() == Some(option.as_str());
                    let key = self.alloc_key("choice");
                    let binding = self.bind(Act::Ui {
                        key: id.clone(),
                        value: Some(Value::String(option.clone())),
                    });
                    pills.push(PlanNode::Styled {
                        style: Style {
                            variant: Some(ButtonVariant::Pill),
                            selected: is_selected.then_some(true),
                            ..Default::default()
                        },
                        content: Box::new(PlanNode::Button {
                            key,
                            label: option,
                            binding,
                        }),
                    });
                }
                let row = PlanNode::Styled {
                    style: Style {
                        align: Some(Alignment::Center),
                        spacing: Some(Spacing::Small),
                        ..Default::default()
                    },
                    content: Box::new(PlanNode::Row {
                        key: None,
                        children: pills,
                    }),
                };
                if let Some(title) = label.filter(|s| !s.is_empty()) {
                    PlanNode::Stack {
                        key: None,
                        children: vec![
                            styled_text(
                                title,
                                Some(TextHierarchy::Caption),
                                None,
                            ),
                            row,
                        ],
                    }
                } else {
                    row
                }
            }
            PieceWire::Segments {
                action,
                args,
                picked,
                choices,
            } => {
                let children = choices
                    .into_iter()
                    .map(|choice| {
                        let SegmentChoiceWire { label, value: val } =
                            choice.unwrap_or_default();
                        let is_selected = picked.as_ref() == Some(&val);
                        let mut call_args = args.clone();
                        if let Value::Object(map) = &mut call_args {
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
            PieceWire::Section {
                open,
                title,
                lead,
                children: body,
            } => {
                let mut children = Vec::new();
                let chevron = if open { "down" } else { "chevron" };
                let mut lead_children = vec![PlanNode::Styled {
                    style: Style {
                        icon: Some(chevron.to_owned()),
                        ..Default::default()
                    },
                    content: Box::new(text_node(String::new())),
                }];
                if !title.is_empty() {
                    lead_children.push(styled_text(
                        title,
                        Some(TextHierarchy::Heading),
                        None,
                    ));
                }
                lead_children.extend(self.lower_list(&lead, next));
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
                let body_nodes = self.lower_list(&body, next);
                if !body_nodes.is_empty() {
                    children.push(PlanNode::Rule { key: None });
                    children.extend(body_nodes);
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            PieceWire::Setting {
                label,
                children: body,
            } => {
                let mut children = Vec::new();
                if !label.is_empty() {
                    children.push(styled_text(
                        label,
                        Some(TextHierarchy::Caption),
                        None,
                    ));
                }
                children.extend(self.lower_list(&body, next));
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            PieceWire::Header {
                title,
                meta,
                right,
                actions,
            } => {
                let mut children = Vec::new();
                if !title.is_empty() {
                    children.push(styled_text(
                        title,
                        Some(TextHierarchy::Title),
                        None,
                    ));
                }
                children.extend(self.lower_list(&meta, next));
                if let Some(right) = right.or(actions) {
                    let actions = self.lower_list(&right, next);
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
            PieceWire::Table {
                widths,
                head,
                rows: body,
            } => {
                let widths: Option<Vec<f64>> = widths
                    .map(|arr| {
                        arr.into_iter()
                            .map(|v| v.into_option().unwrap_or(1.0).max(0.1))
                            .collect()
                    })
                    .filter(|ws: &Vec<f64>| !ws.is_empty());
                let mut rows = Vec::new();
                if !head.is_empty() {
                    let cells = head
                        .into_iter()
                        .enumerate()
                        .map(|(col_idx, h)| {
                            let label = styled_text(
                                h.unwrap_or_default(),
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
                for row in body.into_iter().take(MAX_CHILDREN) {
                    let row_cells = row.unwrap_or_default();
                    let cells = self
                        .lower_list(&row_cells, next)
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
                PlanNode::Stack {
                    key: None,
                    children: rows,
                }
            }
            PieceWire::Rows { rows } => {
                let rows = rows
                    .into_iter()
                    .take(MAX_CHILDREN)
                    .map(|entry| {
                        let KeyValueWire { key, value } =
                            entry.unwrap_or_default();
                        PlanNode::Row {
                            key: None,
                            children: vec![
                                styled_text(
                                    key,
                                    Some(TextHierarchy::Caption),
                                    None,
                                ),
                                text_node(value),
                            ],
                        }
                    })
                    .collect();
                PlanNode::Stack {
                    key: None,
                    children: rows,
                }
            }
            PieceWire::Secret { name, placeholder } => {
                let Some(source) = self.source.filter(|s| s.app_credentials)
                else {
                    return text_node(
                        "Edit plugin keys in app settings.".into(),
                    );
                };
                let Some(name) = name.as_deref().and_then(|n| n.parse().ok())
                else {
                    return text_node("Invalid plugin key name.".into());
                };
                let key = crate::credentials::PluginKey {
                    package: source.plugin.to_owned(),
                    name,
                };
                self.secret(key, placeholder)
            }
            PieceWire::Input {
                id: raw_id,
                placeholder,
                label,
                multiline,
                keep,
                action,
                submit,
                args,
            } => {
                let placeholder = placeholder.or(label);

                // If `action` is explicitly set alongside a `submit` button
                // label (as in sandbox/form specs), render the input plus an
                // explicit submit button.
                if let Some(action) = action {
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
                        submit.filter(|s| !s.trim().is_empty())
                    {
                        let key = self.alloc_key("submit");
                        let binding = self.bind(Act::Plugin {
                            action: self.qualify_action(&action),
                            args,
                        });
                        children.push(PlanNode::Button {
                            key,
                            label: submit_label,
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
                    self.own_id(&raw_id)
                };
                let submit = submit.map(|s| {
                    if self.source.and_then(|src| src.submit_action)
                        == Some(s.as_str())
                    {
                        self.qualify_action(&format!("{s}/{field}"))
                    } else {
                        self.qualify_action(&s)
                    }
                });
                self.text_input(field, placeholder, multiline, submit, keep)
            }
            PieceWire::Graph {
                height,
                nodes,
                edges,
            } => {
                let height = height
                    .and_then(|h| GraphHeight::try_from(h).ok())
                    .unwrap_or_default();
                let nodes = nodes
                    .into_iter()
                    .take(MAX_CHILDREN)
                    .enumerate()
                    .map(|(idx, n)| {
                        let node = n.unwrap_or_default();
                        let id = node.id.unwrap_or_else(|| format!("n-{idx}"));
                        let label = node.label.unwrap_or_else(|| id.clone());
                        let x = node.x.unwrap_or(0.5).clamp(0.0, 1.0);
                        let y = node.y.unwrap_or(0.5).clamp(0.0, 1.0);
                        let binding = self
                            .qualify_link(node.to)
                            .map(|link| self.bind(Act::Navigate(link)));
                        PlanGraphNode {
                            id: NodeKey(id),
                            label,
                            x: Coordinate::try_from(x).unwrap_or_else(|_| {
                                Coordinate::try_from(0.5).unwrap()
                            }),
                            y: Coordinate::try_from(y).unwrap_or_else(|_| {
                                Coordinate::try_from(0.5).unwrap()
                            }),
                            tone: node.tone.map(Into::into).unwrap_or_default(),
                            focus: node.focus,
                            binding,
                        }
                    })
                    .collect();
                let edges = edges
                    .into_iter()
                    .take(MAX_CHILDREN)
                    .filter_map(|e| {
                        let [from, to] = e.into_option()?;
                        Some([NodeKey(from), NodeKey(to)])
                    })
                    .collect();
                PlanNode::Graph {
                    key: self.alloc_key("graph"),
                    height,
                    nodes,
                    edges,
                }
            }
            PieceWire::Status {
                state,
                count,
                label,
            } => {
                let mark = state.filter(|s| !s.is_empty());
                let count = count.and_then(ScalarText::into_non_empty);
                let label = label.filter(|s| !s.is_empty());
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
            PieceWire::Step(step) => {
                let StepWire {
                    tool,
                    title,
                    label,
                    name,
                    verb,
                    subject,
                    text,
                    receipt,
                    detail,
                    sub,
                    summary,
                    to,
                    action,
                    args,
                    children: raw_children,
                    body,
                } = *step;
                let mut children = Vec::new();
                for field in [
                    &tool, &title, &label, &name, &verb, &subject, &text,
                    &receipt, &detail, &sub, &summary,
                ] {
                    if let Some(s) = field
                        && !s.is_empty()
                    {
                        children.push(text_node(s.clone()));
                    }
                }
                if let Some(link) = self.qualify_link(to) {
                    let key = self.alloc_key("link");
                    let binding = self.bind(Act::Navigate(link));
                    let label = title
                        .as_deref()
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
                } else if let Some(action) = action {
                    let key = self.alloc_key("act");
                    let binding = self.bind(Act::Plugin {
                        action: self.qualify_action(&action),
                        args,
                    });
                    let label = title
                        .as_deref()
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
                children.extend(self.lower_list(&raw_children, next));
                if let Some(body) = body {
                    children.push(self.lower(&body, next));
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            PieceWire::Tabs {
                before,
                id,
                active,
                tabs,
            } => {
                let mut children = Vec::new();
                let mut bar_children = self.lower_list(&before, next);
                let tab_ui_key = self.own_id(id.as_deref().unwrap_or("tabs"));
                let tabs: Option<Vec<TabWire>> = tabs.map(|arr| {
                    arr.into_iter().map(OrIgnore::unwrap_or_default).collect()
                });
                let active_idx = tabs
                    .as_deref()
                    .map(|arr| match active.as_ref() {
                        Some(TabActive::Index(idx)) => {
                            (*idx as usize).min(arr.len().saturating_sub(1))
                        }
                        Some(TabActive::Label(name)) => arr
                            .iter()
                            .position(|t| t.label.as_deref() == Some(name))
                            .unwrap_or_else(|| {
                                arr.iter()
                                    .position(|t| t.selected || t.active)
                                    .unwrap_or(0)
                            }),
                        None => arr
                            .iter()
                            .position(|t| t.selected || t.active)
                            .unwrap_or(0),
                    })
                    .unwrap_or(0);
                if let Some(tabs) = tabs.as_deref() {
                    for (idx, tab) in tabs.iter().take(MAX_CHILDREN).enumerate()
                    {
                        let label = match tab.label.as_deref() {
                            Some(s) if !s.trim().is_empty() => s.to_owned(),
                            _ => format!("Tab {}", idx + 1),
                        };
                        let badge = tab.badge.as_ref().and_then(|b| match b {
                            ScalarText::Str(s) if !s.is_empty() => {
                                Some(s.clone())
                            }
                            ScalarText::Str(_) => None,
                            ScalarText::U64(n) => Some(n.to_string()),
                            ScalarText::I64(n) => Some(n.to_string()),
                        });
                        let key = self.alloc_key("tab");
                        let binding = self.bind(Act::Ui {
                            key: tab_ui_key.clone(),
                            value: Some(Value::from(idx)),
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
                    tabs.as_deref().and_then(|arr| arr.get(active_idx))
                {
                    children
                        .extend(self.lower_list(&active_tab.children, next));
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            PieceWire::Board { columns } => {
                let mut cols = Vec::new();
                for col in columns.into_iter().take(MAX_CHILDREN) {
                    let col = col.unwrap_or_default();
                    let mut col_children = Vec::new();
                    let badge = col.badge.and_then(ScalarText::into_non_empty);
                    match (col.title.filter(|t| !t.is_empty()), badge) {
                        (Some(title), Some(badge)) => {
                            col_children.push(PlanNode::Styled {
                                style: Style {
                                    align: Some(Alignment::Center),
                                    spacing: Some(Spacing::Small),
                                    ..Default::default()
                                },
                                content: Box::new(PlanNode::Row {
                                    key: None,
                                    children: vec![
                                        styled_text(
                                            title,
                                            Some(TextHierarchy::Heading),
                                            None,
                                        ),
                                        PlanNode::Badge {
                                            key: None,
                                            text: badge,
                                            hot: false,
                                        },
                                    ],
                                }),
                            });
                        }
                        (Some(title), None) => {
                            col_children.push(styled_text(
                                title,
                                Some(TextHierarchy::Heading),
                                None,
                            ));
                        }
                        (None, Some(badge)) => {
                            col_children.push(PlanNode::Badge {
                                key: None,
                                text: badge,
                                hot: false,
                            });
                        }
                        (None, None) => {}
                    }
                    if !col.items.is_empty() {
                        col_children.extend(self.lower_list(&col.items, next));
                    } else {
                        for card in col.cards.into_iter().take(MAX_CHILDREN) {
                            if let Some(title) = card.unwrap_or_default().title
                            {
                                col_children.push(text_node(title));
                            }
                        }
                    }
                    cols.push(PlanNode::Styled {
                        style: Style {
                            surface: Some(Surface::Panel),
                            grow: Some(true),
                            spacing: Some(Spacing::Small),
                            ..Default::default()
                        },
                        content: Box::new(PlanNode::Stack {
                            key: None,
                            children: col_children,
                        }),
                    });
                }
                PlanNode::Styled {
                    style: Style {
                        align: Some(Alignment::Start),
                        spacing: Some(Spacing::Normal),
                        ..Default::default()
                    },
                    content: Box::new(PlanNode::Row {
                        key: None,
                        children: cols,
                    }),
                }
            }
            PieceWire::Progress { value, label, tone } => {
                let value = value.min(100);
                let tone = tone.map(Into::into);
                let mut children = Vec::new();
                if let Some(label) = label.filter(|s| !s.is_empty()) {
                    children.push(styled_text(
                        label,
                        Some(TextHierarchy::Caption),
                        None,
                    ));
                }
                children.push(PlanNode::Styled {
                    style: Style {
                        text: Some(TextHierarchy::Caption),
                        tone,
                        meter: Some(format!("{value}/100")),
                        grow: Some(true),
                        ..Default::default()
                    },
                    content: Box::new(text_node(String::new())),
                });
                children.push(styled_text(
                    format!("{value}%"),
                    Some(TextHierarchy::Mono),
                    tone,
                ));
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
            PieceWire::Alert { tone, title, text } => {
                let tone = tone.map(Into::into);
                let mut children = Vec::new();
                if let Some(title) = title.filter(|s| !s.is_empty()) {
                    children.push(styled_text(
                        title,
                        Some(TextHierarchy::Heading),
                        tone,
                    ));
                }
                if !text.is_empty() {
                    children.push(styled_text(text, None, tone));
                }
                PlanNode::Styled {
                    style: Style {
                        surface: Some(Surface::Inset),
                        spacing: Some(Spacing::Small),
                        ..Default::default()
                    },
                    content: Box::new(PlanNode::Stack {
                        key: None,
                        children,
                    }),
                }
            }
            PieceWire::Metric {
                label,
                value,
                delta,
                tone,
            } => {
                let tone = tone.map(Into::into);
                let mut children = Vec::new();
                if !label.is_empty() {
                    children.push(styled_text(
                        label,
                        Some(TextHierarchy::Caption),
                        None,
                    ));
                }
                children.push(styled_text(
                    value,
                    Some(TextHierarchy::Title),
                    None,
                ));
                if let Some(delta) = delta.filter(|s| !s.is_empty()) {
                    children.push(styled_text(
                        delta,
                        Some(TextHierarchy::Caption),
                        tone,
                    ));
                }
                PlanNode::Styled {
                    style: Style {
                        surface: Some(Surface::Card),
                        spacing: Some(Spacing::Small),
                        ..Default::default()
                    },
                    content: Box::new(PlanNode::Stack {
                        key: None,
                        children,
                    }),
                }
            }
            PieceWire::Details { rows } => {
                let rows = rows
                    .into_iter()
                    .take(MAX_CHILDREN)
                    .map(|entry| {
                        let DetailRowWire { label, value } =
                            entry.unwrap_or_default();
                        let val_node = self.lower(&value, next);
                        PlanNode::Styled {
                            style: Style {
                                align: Some(Alignment::Center),
                                spacing: Some(Spacing::Normal),
                                ..Default::default()
                            },
                            content: Box::new(PlanNode::Row {
                                key: None,
                                children: vec![
                                    styled_text(
                                        label,
                                        Some(TextHierarchy::Caption),
                                        None,
                                    ),
                                    val_node,
                                ],
                            }),
                        }
                    })
                    .collect();
                PlanNode::Stack {
                    key: None,
                    children: rows,
                }
            }
            PieceWire::Disclosure {
                title,
                open,
                children: body,
            } => {
                let key = self.alloc_key("disclosure");
                let toggle = self.bind(Act::UiToggle {
                    key: key.0.clone(),
                    default: open,
                });
                let children = self.lower_list(&body, next);
                PlanNode::Disclosure {
                    key,
                    title,
                    open,
                    toggle,
                    children,
                }
            }
            PieceWire::Chart {
                title,
                unit,
                series,
            } => {
                let mut children = Vec::new();
                if let Some(title) = title.filter(|s| !s.is_empty()) {
                    children.push(styled_text(
                        title,
                        Some(TextHierarchy::Heading),
                        None,
                    ));
                }
                let points: Vec<ChartPointWire> = series
                    .into_iter()
                    .take(MAX_CHILDREN)
                    .map(OrIgnore::unwrap_or_default)
                    .collect();
                let max_val = points
                    .iter()
                    .map(|p| {
                        if p.value.is_finite() {
                            p.value.abs()
                        } else {
                            0.0
                        }
                    })
                    .fold(0.0_f64, f64::max);
                let unit = unit.unwrap_or_default();
                for point in points {
                    let value = if point.value.is_finite() {
                        point.value
                    } else {
                        0.0
                    };
                    let pct = if max_val > 0.0 {
                        ((value.max(0.0) / max_val) * 100.0).round() as u64
                    } else {
                        0
                    };
                    let formatted = if value.fract() == 0.0 {
                        format!("{}{unit}", value as i64)
                    } else {
                        format!("{value:.1}{unit}")
                    };
                    let tone = point.tone.map(Into::into);
                    children.push(PlanNode::Styled {
                        style: Style {
                            align: Some(Alignment::Center),
                            spacing: Some(Spacing::Small),
                            ..Default::default()
                        },
                        content: Box::new(PlanNode::Row {
                            key: None,
                            children: vec![
                                styled_text(
                                    point.label,
                                    Some(TextHierarchy::Caption),
                                    None,
                                ),
                                PlanNode::Styled {
                                    style: Style {
                                        text: Some(TextHierarchy::Caption),
                                        tone,
                                        meter: Some(format!("{pct}/100")),
                                        grow: Some(true),
                                        ..Default::default()
                                    },
                                    content: Box::new(text_node(String::new())),
                                },
                                styled_text(
                                    formatted,
                                    Some(TextHierarchy::Mono),
                                    None,
                                ),
                            ],
                        }),
                    });
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            PieceWire::Timeline { items } => {
                let rows = items
                    .into_iter()
                    .take(MAX_CHILDREN)
                    .map(|entry| {
                        let item = entry.unwrap_or_default();
                        let tone = item.tone.map(Into::into);
                        let mut entry_children = Vec::new();
                        let mut header = Vec::new();
                        if !item.date.is_empty() {
                            header.push(styled_text(
                                item.date,
                                Some(TextHierarchy::Mono),
                                None,
                            ));
                        }
                        if !item.title.is_empty() {
                            header.push(styled_text(
                                item.title,
                                Some(TextHierarchy::Heading),
                                tone,
                            ));
                        }
                        if let Some(badge) =
                            item.badge.filter(|b| !b.is_empty())
                        {
                            header.push(PlanNode::Badge {
                                key: None,
                                text: badge,
                                hot: false,
                            });
                        }
                        if !header.is_empty() {
                            entry_children.push(PlanNode::Styled {
                                style: Style {
                                    align: Some(Alignment::Center),
                                    spacing: Some(Spacing::Small),
                                    ..Default::default()
                                },
                                content: Box::new(PlanNode::Row {
                                    key: None,
                                    children: header,
                                }),
                            });
                        }
                        if let Some(detail) =
                            item.detail.filter(|d| !d.is_empty())
                        {
                            entry_children.push(styled_text(
                                detail,
                                Some(TextHierarchy::Caption),
                                None,
                            ));
                        }
                        entry_children
                            .extend(self.lower_list(&item.children, next));
                        PlanNode::Stack {
                            key: None,
                            children: entry_children,
                        }
                    })
                    .collect();
                PlanNode::Stack {
                    key: None,
                    children: rows,
                }
            }
            PieceWire::Drawer {
                trigger,
                title,
                kind,
                children: body,
            } => {
                let trigger_label = if !trigger.is_empty() {
                    trigger
                } else if !title.is_empty() {
                    title.clone()
                } else {
                    "Open".to_owned()
                };
                let sheet_title = if !title.is_empty() {
                    title
                } else {
                    trigger_label.clone()
                };
                let trigger_variant = match kind.as_deref() {
                    Some("primary") => Some(ButtonVariant::Primary),
                    Some("ghost") => Some(ButtonVariant::Ghost),
                    _ => Some(ButtonVariant::Secondary),
                };
                let key = self.alloc_key("drawer");
                let toggle = self.bind(Act::UiToggle {
                    key: key.0.clone(),
                    default: false,
                });
                let children = self.lower_list(&body, next);
                PlanNode::Drawer {
                    key,
                    trigger: trigger_label,
                    title: sheet_title,
                    trigger_variant,
                    toggle,
                    children,
                }
            }
            PieceWire::Bars {
                lit,
                total,
                look,
                bars,
            } => {
                if let Some(lit) = lit {
                    let total = total.unwrap_or(20).max(1);
                    let lit = lit.min(total);
                    let tone = (look.as_deref() == Some("hot"))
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
                for bar in bars.into_iter().take(MAX_CHILDREN) {
                    if let Some(label) = bar.unwrap_or_default().label {
                        children.push(text_node(label));
                    }
                }
                PlanNode::Stack {
                    key: None,
                    children,
                }
            }
            PieceWire::Gap => text_node(String::new()),
            PieceWire::Spacer => spacer_node(),
        }
    }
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

/// Merges child [`Node`]s into a single [`PlanNode`] child list, rebasing
/// binding references, fetch mount tokens, and control keys so sibling children
/// never collide.
#[allow(clippy::type_complexity)]
fn merge_children(
    children: impl IntoIterator<Item = Node>,
) -> (Vec<PlanNode>, BTreeMap<u64, Act>, BTreeMap<u64, FetchSpec>) {
    let mut nodes = Vec::new();
    let mut bindings = BTreeMap::new();
    let mut fetches = BTreeMap::new();
    let mut next_binding: u64 = 1;
    let mut next_mount: u64 = 1;

    for (child_idx, child) in children.into_iter().enumerate() {
        match child {
            Node::Plan {
                mut root,
                bindings: child_bindings,
                fetches: child_fetches,
            } => {
                let binding_offset = next_binding.saturating_sub(1);
                let mut max_binding = 0u64;
                for (id, mut act) in child_bindings {
                    max_binding = max_binding.max(id);
                    if child_idx > 0
                        && let Act::UiToggle { key, .. } = &mut act
                    {
                        *key = format!("c{child_idx}-{key}");
                    }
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
    (nodes, bindings, fetches)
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
        PlanNode::Disclosure {
            key,
            toggle,
            children,
            ..
        }
        | PlanNode::Drawer {
            key,
            toggle,
            children,
            ..
        } => {
            if binding_offset > 0 {
                toggle.0 += binding_offset;
            }
            if child_idx > 0 {
                key.0 = format!("c{child_idx}-{}", key.0);
            }
            for c in children {
                rebase_plan_node(c, binding_offset, mount_offset, child_idx);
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
    use serde_json::json;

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
            "luau-owner/peer/close",
        ] {
            let button = Node::lower(
                &json!({"piece": "button", "action": local}),
                Some(&opts),
            );
            let (_, bindings) = button.plan_parts().expect("button");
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
                Some((PlanNode::Text{text, ..}, bindings)) if text == "Title" && bindings.is_empty()),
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
        let (_, bindings) = lowered.plan_parts().expect("plan");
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
        let (root, _) = node.plan_parts().expect("expected Node::Plan");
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

    #[test]
    fn lower_handles_lenient_lua_wire_shapes_and_aliases() {
        // Empty Lua tables serialize as `{}` instead of `[]`.
        let stack = Node::piece(&json!({ "piece": "stack", "children": {} }));
        assert!(matches!(
            assert_valid_plan(&stack),
            PlanNode::Stack { children, .. } if children.is_empty()
        ));

        // Unknown / missing piece falls back to text -> label -> name.
        let unknown =
            Node::piece(&json!({ "piece": "future_widget", "label": "Hi" }));
        assert!(matches!(
            assert_valid_plan(&unknown),
            PlanNode::Text { text, .. } if text == "Hi"
        ));

        // Tone aliases and button kind aliases.
        let toned = Node::piece(
            &json!({ "piece": "toned", "text": "ok", "tone": "green", "mono": true }),
        );
        assert!(matches!(
            assert_valid_plan(&toned),
            PlanNode::Styled {
                style: Style {
                    text: Some(TextHierarchy::Mono),
                    tone: Some(GraphTone::Good),
                    ..
                },
                ..
            }
        ));

        let plain_btn = Node::piece(
            &json!({ "piece": "button", "label": "   ", "kind": "plain", "action": "go" }),
        );
        assert!(matches!(
            assert_valid_plan(&plain_btn),
            PlanNode::Styled {
                style: Style { variant: Some(ButtonVariant::Ghost), .. },
                content,
            } if matches!(content.as_ref(), PlanNode::Button { label, .. } if label == "Action")
        ));

        // Segments with `picked` matching value and merging into args.
        let segs = Node::piece(&json!({
            "piece": "segments",
            "action": "pick",
            "args": { "scope": "all" },
            "picked": "b",
            "choices": [
                { "label": "A", "value": "a" },
                { "label": "B", "value": "b" }
            ]
        }));
        let PlanNode::Row { children, .. } = assert_valid_plan(&segs) else {
            panic!("expected Row for segments");
        };
        assert_eq!(children.len(), 2);
        assert!(matches!(
            &children[1],
            PlanNode::Styled {
                style: Style {
                    variant: Some(ButtonVariant::Segment),
                    selected: Some(true),
                    ..
                },
                ..
            }
        ));

        // Tabs active by label and integer badge.
        let tabs = Node::piece(&json!({
            "piece": "tabs",
            "active": "Second",
            "tabs": [
                { "label": "First", "badge": 1, "children": [{ "piece": "text", "text": "one" }] },
                { "label": "Second", "badge": 2, "children": [{ "piece": "text", "text": "two" }] }
            ]
        }));
        let PlanNode::Stack { children, .. } = assert_valid_plan(&tabs) else {
            panic!("expected Stack for tabs");
        };
        assert!(matches!(
            &children[1],
            PlanNode::Text { text, .. } if text == "two"
        ));

        // Bars with `"lit": null` still renders a meter (0/20).
        let bars = Node::piece(
            &json!({ "piece": "bars", "lit": null, "look": "hot" }),
        );
        assert!(matches!(
            assert_valid_plan(&bars),
            PlanNode::Styled {
                style: Style {
                    tone: Some(GraphTone::Warn),
                    meter: Some(m),
                    ..
                },
                ..
            } if m == "0/20"
        ));
    }

    #[test]
    fn lower_tier_1_2_3_components_to_valid_plans() {
        // Progress
        let progress = Node::piece(&json!({
            "piece": "progress",
            "value": 75,
            "label": "Quarter goal",
            "tone": "info"
        }));
        let PlanNode::Styled { content, .. } = assert_valid_plan(&progress)
        else {
            panic!("expected styled row for progress");
        };
        let PlanNode::Row { children, .. } = content.as_ref() else {
            panic!("expected Row for progress");
        };
        assert_eq!(children.len(), 3);
        assert!(matches!(
            &children[1],
            PlanNode::Styled {
                style: Style {
                    meter: Some(m),
                    tone: Some(GraphTone::Info),
                    ..
                },
                ..
            } if m == "75/100"
        ));

        // Alert
        let alert = Node::piece(&json!({
            "piece": "alert",
            "tone": "warn",
            "title": "Follow-ups",
            "text": "2 deals overdue"
        }));
        assert!(matches!(
            assert_valid_plan(&alert),
            PlanNode::Styled {
                style: Style {
                    surface: Some(Surface::Inset),
                    ..
                },
                content,
            } if matches!(content.as_ref(), PlanNode::Stack { children, .. } if children.len() == 2)
        ));

        // Metric
        let metric = Node::piece(&json!({
            "piece": "metric",
            "label": "Pipeline",
            "value": "$142k",
            "delta": "+12%",
            "tone": "good"
        }));
        assert!(matches!(
            assert_valid_plan(&metric),
            PlanNode::Styled {
                style: Style { surface: Some(Surface::Card), .. },
                content,
            } if matches!(content.as_ref(), PlanNode::Stack { children, .. } if children.len() == 3)
        ));

        // Details
        let details = Node::piece(&json!({
            "piece": "details",
            "rows": [
                { "label": "Owner", "value": { "piece": "text", "text": "Milo" } },
                { "label": "Stage", "value": { "piece": "badge", "text": "Qualified", "hot": false } }
            ]
        }));
        let PlanNode::Stack { children, .. } = assert_valid_plan(&details)
        else {
            panic!("expected Stack for details");
        };
        assert_eq!(children.len(), 2);

        // Board with items + badge
        let board = Node::piece(&json!({
            "piece": "board",
            "columns": [
                {
                    "title": "Lead",
                    "badge": "1",
                    "items": [
                        { "piece": "card", "children": [{ "piece": "button", "label": "Advance", "action": "advance" }] }
                    ]
                },
                {
                    "title": "Won",
                    "items": []
                }
            ]
        }));
        let (_, bindings) = board.plan_parts().expect("board plan");
        assert_eq!(bindings.len(), 1);
        let PlanNode::Styled { content, .. } = assert_valid_plan(&board) else {
            panic!("expected styled row for board");
        };
        let PlanNode::Row { children, .. } = content.as_ref() else {
            panic!("expected Row for board");
        };
        assert_eq!(children.len(), 2);

        // Disclosure open vs closed preserves children and binds toggle action
        let closed = Node::piece(&json!({
            "piece": "disclosure",
            "title": "Notes",
            "open": false,
            "children": [{ "piece": "text", "text": "Hidden" }]
        }));
        let (_, closed_bindings) =
            closed.plan_parts().expect("closed disclosure plan");
        assert_eq!(closed_bindings.len(), 1);
        let PlanNode::Disclosure {
            title,
            open,
            children,
            ..
        } = assert_valid_plan(&closed)
        else {
            panic!("expected Disclosure for closed disclosure");
        };
        assert_eq!(title, "Notes");
        assert!(!open);
        assert_eq!(children.len(), 1);

        let opened = Node::piece(&json!({
            "piece": "disclosure",
            "title": "Notes",
            "open": true,
            "children": [{ "piece": "text", "text": "Visible" }]
        }));
        let PlanNode::Disclosure { open, children, .. } =
            assert_valid_plan(&opened)
        else {
            panic!("expected Disclosure for open disclosure");
        };
        assert!(open);
        assert_eq!(children.len(), 1);

        // Chart
        let chart = Node::piece(&json!({
            "piece": "chart",
            "kind": "bar",
            "title": "By Stage",
            "unit": "k",
            "series": [
                { "label": "Lead", "value": 40.0, "tone": "info" },
                { "label": "Won", "value": 100.0, "tone": "good" }
            ]
        }));
        let PlanNode::Stack { children, .. } = assert_valid_plan(&chart) else {
            panic!("expected Stack for chart");
        };
        assert_eq!(children.len(), 3);

        // Timeline
        let timeline = Node::piece(&json!({
            "piece": "timeline",
            "items": [
                {
                    "date": "2026-12-20",
                    "title": "Discovery call",
                    "detail": "Budget confirmed",
                    "badge": "Done",
                    "tone": "good",
                    "children": [{ "piece": "text", "text": "Next step: proposal" }]
                }
            ]
        }));
        let PlanNode::Stack { children, .. } = assert_valid_plan(&timeline)
        else {
            panic!("expected Stack for timeline");
        };
        assert_eq!(children.len(), 1);

        // Drawer binds toggle action and preserves nested button binding
        let drawer = Node::piece(&json!({
            "piece": "drawer",
            "trigger": "Inspect",
            "title": "Deal details",
            "kind": "plain",
            "children": [
                { "piece": "button", "label": "Close won", "action": "win" }
            ]
        }));
        let (_, drawer_bindings) = drawer.plan_parts().expect("drawer plan");
        assert_eq!(drawer_bindings.len(), 2);
        assert!(matches!(
            assert_valid_plan(&drawer),
            PlanNode::Drawer {
                trigger,
                title,
                children,
                ..
            } if trigger == "Inspect" && title == "Deal details" && children.len() == 1
        ));
    }
}

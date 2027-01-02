//! The bounded, keyed tree that a client renderer receives.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{ContractError, RecordId, binding::LocalControl};

mod style;
pub use style::{
    Alignment,
    ButtonVariant,
    Justify,
    Spacing,
    SplitSide,
    Style,
    Surface,
    TextHierarchy,
};

/// A key belongs to one sibling scope.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct NodeKey(pub String);

/// The renderer may share ordinary drafts. Secret edits stay local.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Editor {
    Line,
    Multiline,
    Secret,
}

/// A reference within a frame. The native action registry owns the live handle.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct BindingRef(pub u64);

/// An opaque child issued by the parent for this frame.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct MountToken(pub u64);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "piece", rename_all = "snake_case", deny_unknown_fields)]
pub enum Node {
    Styled {
        style: Style,
        content: Box<Node>,
    },
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<NodeKey>,
        text: String,
    },
    Prose {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<NodeKey>,
        markdown: String,
    },
    Code {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<NodeKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lang: Option<String>,
        text: String,
    },
    Rule {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<NodeKey>,
    },
    Badge {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<NodeKey>,
        text: String,
        #[serde(default)]
        hot: bool,
    },
    Row {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<NodeKey>,
        children: Vec<Node>,
    },
    Stack {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<NodeKey>,
        children: Vec<Node>,
    },
    Header {
        header: Box<Node>,
        content: Box<Node>,
    },
    Footer {
        footer: Box<Node>,
        content: Box<Node>,
    },
    Split {
        width: u16,
        #[serde(default)]
        side: SplitSide,
        rail: Box<Node>,
        content: Box<Node>,
    },
    Button {
        key: NodeKey,
        label: String,
        binding: BindingRef,
    },
    /// Content that can be pressed as a whole. Controls inside it still
    /// take their own presses.
    Press {
        /// The button that gives the press its action and its name.
        press: Box<Node>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        selected: bool,
        content: Box<Node>,
    },
    Input {
        key: NodeKey,
        label: String,
        field: String,
        editor: Editor,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        submit: Option<BindingRef>,
    },
    Graph {
        key: NodeKey,
        height: GraphHeight,
        nodes: Vec<GraphNode>,
        edges: Vec<[NodeKey; 2]>,
    },
    /// Parts of one length beside each other: a bar, a line of time, the
    /// marks under it.
    Track {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<NodeKey>,
        /// What it says to someone who cannot see it.
        label: String,
        /// In pixels.
        height: u16,
        /// Runs from the bottom up instead of from left to right.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        upright: bool,
        spans: Vec<TrackSpan>,
    },
    VirtualList {
        key: NodeKey,
        list: VirtualList,
    },
    Mount {
        key: NodeKey,
        token: MountToken,
    },
    Disclosure {
        key: NodeKey,
        title: String,
        #[serde(default)]
        open: bool,
        toggle: BindingRef,
        #[serde(default)]
        children: Vec<Node>,
    },
    Drawer {
        key: NodeKey,
        trigger: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger_variant: Option<ButtonVariant>,
        toggle: BindingRef,
        #[serde(default)]
        children: Vec<Node>,
    },
}

impl Node {
    pub fn decode(data: serde_json::Value) -> Result<Self, ContractError> {
        serde_path_to_error::deserialize(data).map_err(|failure| {
            let path = failure.path().to_string();
            let path = if path == "." {
                "plan".to_owned()
            } else {
                format!("plan.{path}")
            };
            error(&path, &failure.inner().to_string())
        })
    }

    pub fn key(&self) -> Option<&NodeKey> {
        match self {
            Self::Styled { content, .. } => content.key(),
            Self::Press { press, .. } => press.key(),
            Self::Split { .. } | Self::Header { .. } | Self::Footer { .. } => {
                None
            }
            Self::Text { key, .. }
            | Self::Prose { key, .. }
            | Self::Code { key, .. }
            | Self::Rule { key, .. }
            | Self::Badge { key, .. }
            | Self::Row { key, .. }
            | Self::Stack { key, .. }
            | Self::Track { key, .. } => key.as_ref(),
            Self::Button { key, .. }
            | Self::Input { key, .. }
            | Self::Graph { key, .. }
            | Self::VirtualList { key, .. }
            | Self::Mount { key, .. }
            | Self::Disclosure { key, .. }
            | Self::Drawer { key, .. } => Some(key),
        }
    }
}

pub const MAX_VIRTUAL_ROWS: usize = 128;
pub const LAYOUT_CHILD_LIMIT: &str = "layout exceeds its child limit";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VirtualViewport {
    pub start: usize,
    pub end_exclusive: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<NodeKey>,
    pub revision: String,
}

/// The range a UI list can read after resolving its visible row in the
/// current collection revision.
pub fn virtual_range(
    count: usize,
    viewport: Option<&VirtualViewport>,
    anchor_index: Option<usize>,
) -> Range<usize> {
    let first = anchor_index
        .or_else(|| viewport.map(|view| view.start))
        .unwrap_or_default()
        .min(count.saturating_sub(1));
    let visible = viewport.map_or(24, |view| {
        view.end_exclusive.saturating_sub(view.start).max(1)
    });
    let overscan = visible.div_ceil(2).min(24);
    let start = first.saturating_sub(overscan);
    let length = visible
        .saturating_add(2 * overscan)
        .min(MAX_VIRTUAL_ROWS)
        .min(count - start);
    start..start + length
}

/// The resolved virtual-list slice and optional re-anchored index for one
/// collection revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualWindow {
    pub start: usize,
    pub anchor_index: Option<usize>,
    pub range: Range<usize>,
}

/// Resolve the visible row anchor on revision changes and return the bounded
/// virtual-list window for the current revision.
pub fn virtual_window(
    count: usize,
    viewport: Option<&VirtualViewport>,
    revision: &str,
    locate_anchor: impl FnOnce(&str) -> Option<usize>,
) -> VirtualWindow {
    let anchor_index = viewport
        .filter(|view| view.revision != revision)
        .and_then(|view| view.anchor.as_ref())
        .and_then(|anchor| locate_anchor(&anchor.0));
    let range = virtual_range(count, viewport, anchor_index);
    VirtualWindow {
        start: range.start,
        anchor_index,
        range,
    }
}

/// A contiguous slice of one collection revision. Only these rows carry UI
/// nodes and bindings. `count` includes the rows outside the slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VirtualList {
    pub count: usize,
    pub row_height: u16,
    pub revision: String,
    pub start: usize,
    pub rows: Vec<VirtualRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VirtualRow {
    pub id: NodeKey,
    pub content: Node,
}

/// Height in rems. Only the layout engine converts rems to pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct GraphHeight(f64);

impl Eq for GraphHeight {}

impl Default for GraphHeight {
    fn default() -> Self {
        Self(12.5)
    }
}

impl TryFrom<f64> for GraphHeight {
    type Error = &'static str;

    fn try_from(rems: f64) -> Result<Self, Self::Error> {
        (4.0..=40.0)
            .contains(&rems)
            .then_some(Self(rems))
            .ok_or("graph height must be between 4 and 40 rems")
    }
}

impl From<GraphHeight> for f64 {
    fn from(value: GraphHeight) -> Self {
        value.0
    }
}

impl From<GraphHeight> for f32 {
    fn from(value: GraphHeight) -> Self {
        value.0 as f32
    }
}

/// A finite position in the graph's normalized coordinate space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct Coordinate(f64);

// The constructor and deserializer reject NaN.
impl Eq for Coordinate {}

impl TryFrom<f64> for Coordinate {
    type Error = &'static str;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        if (0.0..=1.0).contains(&value) {
            Ok(Self(value))
        } else {
            Err("graph coordinates must be finite and between zero and one")
        }
    }
}

impl TryFrom<f32> for Coordinate {
    type Error = &'static str;

    fn try_from(value: f32) -> Result<Self, Self::Error> {
        Self::try_from(f64::from(value))
    }
}

impl From<Coordinate> for f64 {
    fn from(value: Coordinate) -> Self {
        value.0
    }
}

impl From<Coordinate> for f32 {
    fn from(value: Coordinate) -> Self {
        value.0 as f32
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum GraphTone {
    #[default]
    Neutral,
    Good,
    Warn,
    Bad,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphNode {
    pub id: NodeKey,
    pub label: String,
    pub x: Coordinate,
    pub y: Coordinate,
    #[serde(default)]
    pub tone: GraphTone,
    #[serde(default)]
    pub focus: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<BindingRef>,
}

/// A part of a track, in order and without an overlap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackSpan {
    pub from: Coordinate,
    pub to: Coordinate,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub tone: GraphTone,
    /// Only the label, without a bar behind it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bare: bool,
}

pub const TRACK_HEIGHTS: std::ops::RangeInclusive<u16> = 2..=320;

/// A graph control's identity includes the graph and the node because
/// separate graphs can contain the same node ID.
pub fn graph_control_key(graph: &NodeKey, node: &NodeKey) -> NodeKey {
    NodeKey(format!("graph:{}:{}{}", graph.0.len(), graph.0, node.0))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub depth: usize,
    pub nodes: usize,
    /// Total UTF-8 bytes in keys and display strings.
    pub bytes: usize,
    pub children: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            depth: 32,
            nodes: 2048,
            bytes: 128 * 1024,
            children: 200,
        }
    }
}

/// Only a complete validated tree can be published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    root: Node,
    lists: BTreeSet<NodeKey>,
    index: ControlIndex,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ControlIndex {
    bindings: Vec<Control>,
    inputs: BTreeMap<NodeKey, (String, Editor)>,
}

/// The native registry receives only enabled controls. A disabled
/// button still consumes the reference assigned by the Luau renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    Disabled(BindingRef),
    Enabled {
        binding: BindingRef,
        local: LocalControl,
        revision: Option<Arc<str>>,
    },
}

impl Plan {
    pub fn new(root: Node, limits: Limits) -> Result<Self, ContractError> {
        let mut budget = Budget {
            limits,
            nodes: 0,
            bytes: 0,
            mounts: BTreeSet::new(),
            lists: BTreeSet::new(),
            revision: None,
            index: ControlIndex::default(),
        };
        budget.check(&root, 1, "plan", None)?;
        Ok(Self {
            root,
            lists: budget.lists,
            index: budget.index,
        })
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    pub fn virtual_lists(&self) -> BTreeSet<&NodeKey> {
        self.lists.iter().collect()
    }

    pub fn controls(&self) -> &[Control] {
        &self.index.bindings
    }

    pub fn input(&self, key: &NodeKey) -> Option<(&str, Editor)> {
        self.index
            .inputs
            .get(key)
            .map(|(name, editor)| (name.as_str(), *editor))
    }
}

struct Budget {
    limits: Limits,
    nodes: usize,
    bytes: usize,
    mounts: BTreeSet<MountToken>,
    lists: BTreeSet<NodeKey>,
    revision: Option<Arc<str>>,
    index: ControlIndex,
}

impl Budget {
    fn bind(
        &mut self,
        binding: BindingRef,
        key: NodeKey,
        entity: Option<RecordId>,
    ) {
        self.index.bindings.push(Control::Enabled {
            binding,
            local: LocalControl { key, entity },
            revision: self.revision.clone(),
        });
    }

    fn check(
        &mut self,
        node: &Node,
        depth: usize,
        path: &str,
        appearance: Option<&Style>,
    ) -> Result<(), ContractError> {
        if depth > self.limits.depth {
            return Err(error(path, "plan exceeds its depth limit"));
        }
        if self.nodes == self.limits.nodes {
            return Err(error(path, "plan exceeds its node limit"));
        }
        self.nodes += 1;
        if !matches!(node, Node::Styled { .. })
            && let Some(key) = node.key()
        {
            let key_path = format!("{path}.key");
            if key.0.trim().is_empty() || key.0.contains('\0') {
                return Err(error(&key_path, "invalid local key"));
            }
            self.charge(&key.0, &key_path)?;
        }
        match node {
            Node::Styled { style, content } => {
                let style_path = format!("{path}.style");
                self.style(content, style, &style_path)?;
                self.check(
                    content,
                    depth + 1,
                    &format!("{path}.content"),
                    Some(style),
                )?;
            }
            Node::Text { text, .. } | Node::Badge { text, .. } => {
                self.charge(text, &format!("{path}.text"))?;
            }
            Node::Prose { markdown, .. } => {
                self.charge(markdown, &format!("{path}.markdown"))?;
            }
            Node::Code { lang, text, .. } => {
                if let Some(lang) = lang {
                    self.charge(lang, &format!("{path}.lang"))?;
                }
                self.charge(text, &format!("{path}.text"))?;
            }
            Node::Rule { .. } => {}
            Node::Button {
                label,
                key,
                binding,
            } => {
                if appearance.is_some_and(|s| s.disabled == Some(true)) {
                    self.index.bindings.push(Control::Disabled(*binding));
                } else {
                    self.bind(*binding, key.clone(), None);
                }
                let path = format!("{path}.label");
                if appearance
                    .and_then(|s| s.accessible_name.as_ref())
                    .is_none()
                    && label.trim().is_empty()
                {
                    return Err(error(
                        &path,
                        "a button needs an accessible name",
                    ));
                }
                self.charge(label, &path)?;
            }
            Node::Press { press, content, .. } => {
                if !matches!(**press, Node::Button { .. }) {
                    return Err(error(
                        &format!("{path}.press"),
                        "content is pressed through a button",
                    ));
                }
                self.check(press, depth + 1, &format!("{path}.press"), None)?;
                self.check(
                    content,
                    depth + 1,
                    &format!("{path}.content"),
                    None,
                )?;
            }
            Node::Input {
                label,
                field,
                placeholder,
                key,
                submit,
                editor,
            } => {
                if let Some((other, existing)) = self
                    .index
                    .inputs
                    .insert(key.clone(), (field.clone(), *editor))
                    && (&other != field || existing != *editor)
                {
                    return Err(error(
                        path,
                        "the same input key has conflicting fields",
                    ));
                }
                if let Some(binding) = submit {
                    self.bind(*binding, key.clone(), None);
                }
                if field.is_empty()
                    || field.len() > 256
                    || field.chars().any(char::is_control)
                {
                    return Err(error(
                        &format!("{path}.field"),
                        "invalid field name",
                    ));
                }
                if label.trim().is_empty() {
                    return Err(error(
                        &format!("{path}.label"),
                        "a text field needs an accessible name",
                    ));
                }
                self.charge(label, &format!("{path}.label"))?;
                self.charge(field, &format!("{path}.field"))?;
                if let Some(placeholder) = placeholder {
                    self.charge(placeholder, &format!("{path}.placeholder"))?;
                }
            }
            Node::Row { children, .. } | Node::Stack { children, .. } => {
                if children.len() > self.limits.children {
                    return Err(error(
                        &format!("{path}.children[{}]", self.limits.children),
                        LAYOUT_CHILD_LIMIT,
                    ));
                }
                let mut keys = BTreeSet::new();
                for (index, child) in children.iter().enumerate() {
                    let child_path = format!("{path}.children[{index}]");
                    if let Some(key) = child.key()
                        && !keys.insert(key)
                    {
                        return Err(error(
                            &format!("{child_path}.key"),
                            "duplicate sibling key",
                        ));
                    }
                    self.check(child, depth + 1, &child_path, None)?;
                }
            }
            Node::Disclosure {
                key,
                title,
                toggle,
                children,
                ..
            } => {
                self.bind(*toggle, key.clone(), None);
                self.charge(title, &format!("{path}.title"))?;
                if children.len() > self.limits.children {
                    return Err(error(
                        &format!("{path}.children[{}]", self.limits.children),
                        LAYOUT_CHILD_LIMIT,
                    ));
                }
                let mut keys = BTreeSet::new();
                for (index, child) in children.iter().enumerate() {
                    let child_path = format!("{path}.children[{index}]");
                    if let Some(child_key) = child.key()
                        && !keys.insert(child_key)
                    {
                        return Err(error(
                            &format!("{child_path}.key"),
                            "duplicate sibling key",
                        ));
                    }
                    self.check(child, depth + 1, &child_path, None)?;
                }
            }
            Node::Drawer {
                key,
                trigger,
                title,
                toggle,
                children,
                ..
            } => {
                self.bind(*toggle, key.clone(), None);
                self.charge(trigger, &format!("{path}.trigger"))?;
                self.charge(title, &format!("{path}.title"))?;
                if children.len() > self.limits.children {
                    return Err(error(
                        &format!("{path}.children[{}]", self.limits.children),
                        LAYOUT_CHILD_LIMIT,
                    ));
                }
                let mut keys = BTreeSet::new();
                for (index, child) in children.iter().enumerate() {
                    let child_path = format!("{path}.children[{index}]");
                    if let Some(child_key) = child.key()
                        && !keys.insert(child_key)
                    {
                        return Err(error(
                            &format!("{child_path}.key"),
                            "duplicate sibling key",
                        ));
                    }
                    self.check(child, depth + 1, &child_path, None)?;
                }
            }
            Node::Graph {
                key, nodes, edges, ..
            } => {
                self.graph(nodes, edges, path)?;
                for node in nodes {
                    if let Some(binding) = node.binding {
                        self.charge(&key.0, path)?;
                        self.bind(
                            binding,
                            graph_control_key(key, &node.id),
                            Some(RecordId::new(node.id.0.clone())),
                        );
                    }
                }
            }
            Node::Track {
                label,
                height,
                spans,
                ..
            } => {
                self.charge(label, path)?;
                if !TRACK_HEIGHTS.contains(height) {
                    return Err(error(
                        &format!("{path}.height"),
                        "a track is 2 to 320 pixels high",
                    ));
                }
                if spans.len() > self.limits.children {
                    return Err(error(path, "track exceeds its span limit"));
                }
                let mut reached = 0.0;
                for (index, span) in spans.iter().enumerate() {
                    let at = format!("{path}.spans[{index}]");
                    let (from, to) = (f64::from(span.from), f64::from(span.to));
                    if from < reached || to < from {
                        return Err(error(
                            &at,
                            "track spans must be in order, without an overlap",
                        ));
                    }
                    reached = to;
                    self.charge(span.label.as_deref().unwrap_or(""), &at)?;
                }
            }
            Node::Footer { footer, content } => {
                self.check(
                    content,
                    depth + 1,
                    &format!("{path}.content"),
                    None,
                )?;
                self.check(footer, depth + 1, &format!("{path}.footer"), None)?;
            }
            Node::Header { header, content } => {
                self.check(header, depth + 1, &format!("{path}.header"), None)?;
                self.check(
                    content,
                    depth + 1,
                    &format!("{path}.content"),
                    None,
                )?;
            }
            Node::Split {
                width,
                side: _,
                rail,
                content,
            } => {
                if !(128..=480).contains(width) {
                    return Err(error(
                        &format!("{path}.width"),
                        "invalid split width",
                    ));
                }
                self.check(rail, depth + 1, &format!("{path}.rail"), None)?;
                self.check(
                    content,
                    depth + 1,
                    &format!("{path}.content"),
                    None,
                )?;
            }
            Node::VirtualList { key, list } => {
                if self.revision.is_some()
                    || self.lists.len() == 8
                    || key.0.len() > 128
                    || !self.lists.insert(key.clone())
                {
                    return Err(error(
                        path,
                        "invalid or duplicate virtual list",
                    ));
                }
                self.virtual_list(list, depth, &format!("{path}.list"))?;
            }
            Node::Mount { token, .. } => {
                if self.revision.is_some() {
                    return Err(error(
                        path,
                        "a virtual row cannot mount a native child",
                    ));
                }
                if !self.mounts.insert(*token) {
                    return Err(error(
                        &format!("{path}.token"),
                        "child mount token is already used",
                    ));
                }
            }
        }
        Ok(())
    }

    fn virtual_list(
        &mut self,
        list: &VirtualList,
        depth: usize,
        path: &str,
    ) -> Result<(), ContractError> {
        if list.count > 1_000_000 || !(24..=256).contains(&list.row_height) {
            return Err(error(path, "invalid virtual list dimensions"));
        }
        if list.start > list.count
            || list.rows.len() > (list.count - list.start).min(MAX_VIRTUAL_ROWS)
            || (list.rows.is_empty() && list.start != 0)
        {
            return Err(error(path, "invalid virtual list range"));
        }
        if list.revision.is_empty()
            || list.revision.len() > 256
            || list.revision.chars().any(char::is_control)
        {
            return Err(error(path, "invalid virtual list revision"));
        }
        self.charge(&list.revision, path)?;
        let mut ids = BTreeSet::new();
        self.revision = Some(Arc::from(list.revision.as_str()));
        for (index, row) in list.rows.iter().enumerate() {
            let row_path = format!("{path}.rows[{index}]");
            if row.id.0.len() > 256
                || row.id.0.trim().is_empty()
                || row.id.0.chars().any(char::is_control)
                || !ids.insert(&row.id)
            {
                return Err(error(
                    &row_path,
                    "invalid or duplicate virtual row ID",
                ));
            }
            self.charge(&row.id.0, &row_path)?;
            self.check(&row.content, depth + 1, &row_path, None)?;
        }
        self.revision = None;
        Ok(())
    }

    fn style(
        &mut self,
        node: &Node,
        style: &Style,
        path: &str,
    ) -> Result<(), ContractError> {
        let text = matches!(node, Node::Text { .. });
        let tintable =
            text || matches!(node, Node::Badge { .. } | Node::Button { .. });
        let layout = matches!(node, Node::Row { .. } | Node::Stack { .. });
        let button = matches!(node, Node::Button { .. });
        let only_accent = Style {
            accent: style.accent.clone(),
            ..Style::default()
        };
        if !(tintable || layout || *style == only_accent) {
            return Err(error(
                path,
                "style requires text, a badge, a layout or a button",
            ));
        }
        for (field, valid) in [
            ("text", style.text.is_none() || text),
            ("tone", style.tone.is_none() || tintable),
            ("spacing", style.spacing.is_none() || layout),
            ("align", style.align.is_none() || layout),
            ("accessible_name", style.accessible_name.is_none() || button),
            ("disabled", style.disabled.is_none() || button),
            (
                "selected",
                style.selected.is_none()
                    || button
                    || style.surface == Some(Surface::Tab),
            ),
            ("icon", style.icon.is_none() || button || text),
            ("mark", style.mark.is_none() || button || text),
            ("kbd", style.kbd.is_none() || button),
            ("badge", style.badge.is_none() || button),
            ("variant", style.variant.is_none() || button),
            ("justify", style.justify.is_none() || layout),
            ("surface", style.surface.is_none() || layout),
            ("grow", style.grow.is_none() || layout || text || button),
            ("max_width", style.max_width.is_none() || layout),
            ("width", style.width.is_none() || layout),
            ("meter", style.meter.is_none() || text),
            ("stick_bottom", style.stick_bottom.is_none() || layout),
            ("reveal", style.reveal.is_none() || layout),
        ] {
            if !valid {
                return Err(error(
                    &format!("{path}.{field}"),
                    "style does not apply to this piece",
                ));
            }
        }
        for (field, value) in [
            ("icon", style.icon.as_deref()),
            ("mark", style.mark.as_deref()),
            ("kbd", style.kbd.as_deref()),
            ("badge", style.badge.as_deref()),
            ("meter", style.meter.as_deref()),
            ("reveal", style.reveal.as_deref()),
            ("accent", style.accent.as_deref()),
        ] {
            if let Some(text) = value {
                self.charge(text, &format!("{path}.{field}"))?;
            }
        }
        if let Some(name) = style.accessible_name.as_deref() {
            let path = format!("{path}.accessible_name");
            if name.trim().is_empty() || name.chars().any(char::is_control) {
                return Err(error(
                    &path,
                    "a button needs a valid accessible name",
                ));
            }
            self.charge(name, &path)?;
        }
        Ok(())
    }

    fn graph(
        &mut self,
        nodes: &[GraphNode],
        edges: &[[NodeKey; 2]],
        path: &str,
    ) -> Result<(), ContractError> {
        if nodes.len() > self.limits.children
            || edges.len() > self.limits.children
        {
            return Err(error(path, "graph exceeds its node or edge limit"));
        }
        if nodes.len() > self.limits.nodes - self.nodes {
            return Err(error(path, "plan exceeds its node limit"));
        }
        self.nodes += nodes.len();
        let mut ids = BTreeSet::new();
        for (index, node) in nodes.iter().enumerate() {
            let at = format!("{path}.nodes[{index}]");
            if node.id.0.trim().is_empty() || node.id.0.contains('\0') {
                return Err(error(
                    &format!("{at}.id"),
                    "invalid graph node ID",
                ));
            }
            if node.label.trim().is_empty() {
                return Err(error(
                    &format!("{at}.label"),
                    "graph nodes need an accessible label",
                ));
            }
            if !ids.insert(&node.id) {
                return Err(error(
                    &format!("{at}.id"),
                    "duplicate graph node ID",
                ));
            }
            self.charge(&node.id.0, &format!("{at}.id"))?;
            self.charge(&node.label, &format!("{at}.label"))?;
        }
        let mut directed = BTreeSet::new();
        for (index, [from, to]) in edges.iter().enumerate() {
            let at = format!("{path}.edges[{index}]");
            if !ids.contains(from) || !ids.contains(to) {
                return Err(error(&at, "graph edge has a missing endpoint"));
            }
            if !directed.insert((from, to)) {
                return Err(error(&at, "duplicate directed graph edge"));
            }
            self.charge(&from.0, &at)?;
            self.charge(&to.0, &at)?;
        }
        Ok(())
    }

    fn charge(&mut self, text: &str, path: &str) -> Result<(), ContractError> {
        if text.len() > self.limits.bytes - self.bytes {
            return Err(error(path, "plan exceeds its UTF-8 byte limit"));
        }
        self.bytes += text.len();
        Ok(())
    }
}

fn error(path: &str, message: &str) -> ContractError {
    ContractError {
        path: path.to_owned(),
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn text(text: &str) -> Node {
        Node::Text {
            key: None,
            text: text.to_owned(),
        }
    }

    fn stack(children: Vec<Node>) -> Node {
        Node::Stack {
            key: None,
            children,
        }
    }

    fn button(key: &str, binding: u64) -> Node {
        Node::Button {
            key: NodeKey(key.to_owned()),
            label: "Open".to_owned(),
            binding: BindingRef(binding),
        }
    }

    #[test]
    fn client_plan_values_all_boundaries_are_atomic() {
        let limits = Limits {
            depth: 2,
            nodes: 201,
            bytes: 400,
            children: 200,
        };
        assert!(Plan::new(stack(vec![text("é"); 200]), limits).is_ok());
        let extra = Plan::new(stack(vec![text("é"); 201]), limits).unwrap_err();
        assert_eq!(extra.path, "plan.children[200]");
        assert!(extra.message.contains("child"));
        let nested =
            Plan::new(stack(vec![stack(vec![text("é")])]), limits).unwrap_err();
        assert_eq!(nested.path, "plan.children[0].children[0]");
        assert!(nested.message.contains("depth"));
        let too_many = Plan::new(
            stack(vec![text("é"); 200]),
            Limits {
                nodes: 200,
                ..limits
            },
        )
        .unwrap_err();
        assert_eq!(too_many.path, "plan.children[199]");
        assert!(too_many.message.contains("node"));
        let too_large = Plan::new(
            stack(vec![text("é"); 200]),
            Limits {
                bytes: 399,
                ..limits
            },
        )
        .unwrap_err();
        assert_eq!(too_large.path, "plan.children[199].text");
        assert!(too_large.message.contains("byte"));
    }

    #[test]
    fn content_is_pressed_through_a_button_and_keeps_its_own_controls() {
        let press = |press, content| {
            stack(vec![Node::Press {
                press: Box::new(press),
                selected: false,
                content: Box::new(content),
            }])
        };
        let inside = stack(vec![button("open", 1)]);
        let plan =
            Plan::new(press(button("ask", 2), inside), Limits::default())
                .unwrap();
        assert_eq!(plan.root().key(), None);
        let failure =
            Plan::new(press(text("ask"), text("Orbit")), Limits::default())
                .unwrap_err();
        assert_eq!(failure.path, "plan.children[0].press");
    }

    fn track(height: u16, spans: &[(f64, f64)]) -> Node {
        Node::Track {
            key: None,
            label: "Work of ceo".to_owned(),
            height,
            upright: false,
            spans: spans
                .iter()
                .map(|(from, to)| TrackSpan {
                    from: (*from).try_into().unwrap(),
                    to: (*to).try_into().unwrap(),
                    label: None,
                    tone: GraphTone::default(),
                    bare: false,
                })
                .collect(),
        }
    }

    #[test]
    fn the_spans_of_a_track_are_in_order() {
        let checked =
            |node| Plan::new(stack(vec![node]), Limits::default()).map(drop);
        let touching = track(8, &[(0.0, 0.5), (0.5, 0.5), (0.5, 1.0)]);
        assert!(checked(touching).is_ok());
        assert!(checked(track(8, &[])).is_ok());
        for (node, path) in [
            (track(1, &[]), "plan.children[0].height"),
            (track(321, &[]), "plan.children[0].height"),
            (
                track(8, &[(0.0, 0.5), (0.4, 0.6)]),
                "plan.children[0].spans[1]",
            ),
            (track(8, &[(0.5, 0.4)]), "plan.children[0].spans[0]"),
        ] {
            assert_eq!(checked(node).unwrap_err().path, path);
        }
    }

    /// Any spans are taken exactly when none starts before the last ends.
    #[hegel::test(test_cases = 200)]
    fn a_track_takes_only_spans_that_do_not_overlap(tc: TestCase) {
        let point = || gs::integers::<u32>().max_value(20);
        let spans: Vec<(f64, f64)> = tc
            .draw(gs::vecs(gs::tuples!(point(), point())).max_size(4))
            .into_iter()
            .map(|(a, b)| (f64::from(a) / 20.0, f64::from(b) / 20.0))
            .collect();
        let edges: Vec<f64> = spans.iter().flat_map(|s| [s.0, s.1]).collect();
        assert_eq!(
            Plan::new(track(8, &spans), Limits::default()).is_ok(),
            edges.is_sorted()
        );
    }

    #[test]
    fn controls_share_the_validated_input_identity() {
        let field = |editor| Node::Input {
            key: NodeKey("answer".into()),
            label: "Answer".into(),
            field: "answer".into(),
            editor,
            placeholder: None,
            submit: Some(BindingRef(8)),
        };
        let disabled = Node::Styled {
            style: Style {
                disabled: Some(true),
                ..Default::default()
            },
            content: Box::new(button("b", 3)),
        };
        let plan = Plan::new(
            stack(vec![disabled, field(Editor::Secret)]),
            Limits::default(),
        )
        .unwrap();
        assert_eq!(
            plan.input(&NodeKey("answer".into())),
            Some(("answer", Editor::Secret))
        );
        assert!(matches!(
            plan.controls(),
            [
                Control::Disabled(BindingRef(3)),
                Control::Enabled {
                    binding: BindingRef(8),
                    revision: None,
                    ..
                }
            ]
        ));
        let alias = stack(vec![
            stack(vec![field(Editor::Secret)]),
            stack(vec![field(Editor::Line)]),
        ]);
        assert!(
            Plan::new(alias, Limits::default())
                .unwrap_err()
                .to_string()
                .contains("conflicting fields")
        );
    }

    #[test]
    fn client_plan_values_require_unique_keys_and_single_use_mounts() {
        let a = button("a", 3);
        let b = button("b", 4);
        for children in [vec![a.clone(), b.clone()], vec![b.clone(), a.clone()]]
        {
            let nodes = children
                .iter()
                .map(|node| (node.key().unwrap().clone(), node.clone()))
                .collect::<std::collections::BTreeMap<_, _>>();
            let plan = Plan::new(stack(children), Limits::default()).unwrap();
            let Node::Stack { children, .. } = plan.root() else {
                panic!("stack")
            };
            assert_eq!(nodes[&NodeKey("a".to_owned())], a);
            assert_eq!(nodes[&NodeKey("b".to_owned())], b);
            assert_eq!(children.len(), 2);
        }
        let duplicate =
            Plan::new(stack(vec![a, button("a", 4)]), Limits::default())
                .unwrap_err();
        assert_eq!(duplicate.path, "plan.children[1].key");
        let mount = |key: &str| Node::Mount {
            key: NodeKey(key.to_owned()),
            token: MountToken(1),
        };
        let reused = Plan::new(
            stack(vec![mount("first"), stack(vec![mount("second")])]),
            Limits::default(),
        )
        .unwrap_err();
        assert_eq!(reused.path, "plan.children[1].children[0].token");
    }

    #[test]
    fn only_a_layout_can_be_the_part_a_person_was_led_to() {
        let led = |content| Node::Styled {
            style: Style {
                reveal: Some("customer-2-1".into()),
                ..Style::default()
            },
            content: Box::new(content),
        };
        let plan = led(stack(vec![text("Orbit Freight")]));
        assert!(Plan::new(plan, Limits::default()).is_ok());
        let err = Plan::new(led(text("Orbit")), Limits::default()).unwrap_err();
        assert_eq!(err.path, "plan.style.reveal");
    }

    #[test]
    fn stick_bottom_style_requires_layout() {
        let on_stack = Node::Styled {
            style: Style {
                stick_bottom: Some(true),
                ..Style::default()
            },
            content: Box::new(stack(vec![text("hello")])),
        };
        assert!(Plan::new(on_stack, Limits::default()).is_ok());

        let on_text = Node::Styled {
            style: Style {
                stick_bottom: Some(true),
                ..Style::default()
            },
            content: Box::new(text("hello")),
        };
        let err = Plan::new(on_text, Limits::default()).unwrap_err();
        assert_eq!(err.path, "plan.style.stick_bottom");
    }

    #[hegel::test(test_cases = 64)]
    fn client_plan_values_match_an_independent_recursive_count(tc: TestCase) {
        fn model(node: &Node) -> (usize, usize, usize) {
            match node {
                Node::Text { text, .. } => (1, 1, text.len()),
                Node::Stack { children, .. } => children
                    .iter()
                    .map(model)
                    .fold((1, 1, 0), |(depth, nodes, bytes), (d, n, b)| {
                        (depth.max(1 + d), nodes + n, bytes + b)
                    }),
                _ => unreachable!(),
            }
        }
        let mask = tc.draw(gs::integers::<u16>());
        let mut forest = Vec::new();
        for index in 0..4 {
            let mut branches = Vec::new();
            for leaves in 0..4 {
                if mask & (1 << (4 * index + leaves)) != 0 {
                    branches.push(stack(vec![text("μ"); leaves]));
                }
            }
            forest.push(stack(branches));
        }
        let root = stack(forest);
        let (depth, nodes, bytes) = model(&root);
        let limits = Limits {
            depth: tc.draw(gs::integers::<usize>().max_value(5)),
            nodes: tc.draw(gs::integers::<usize>().max_value(50)),
            bytes: tc.draw(gs::integers::<usize>().max_value(60)),
            children: 4,
        };
        assert_eq!(
            Plan::new(root, limits).is_ok(),
            depth <= limits.depth
                && nodes <= limits.nodes
                && bytes <= limits.bytes,
        );
    }
}

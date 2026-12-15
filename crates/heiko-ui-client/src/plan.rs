//! The bounded, keyed tree that a client renderer receives.

use std::{collections::BTreeSet, ops::Range};

use serde::{Deserialize, Serialize};

use crate::ContractError;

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
    Input {
        key: NodeKey,
        label: String,
        field: String,
        #[serde(default, skip_serializing_if = "is_false")]
        secret: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        submit: Option<BindingRef>,
    },
    Graph {
        key: NodeKey,
        height: u16,
        nodes: Vec<GraphNode>,
        edges: Vec<[NodeKey; 2]>,
    },
    VirtualList {
        key: NodeKey,
        list: VirtualList,
    },
    Mount {
        key: NodeKey,
        token: MountToken,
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
            Self::Split { .. } | Self::Header { .. } | Self::Footer { .. } => {
                None
            }
            Self::Text { key, .. }
            | Self::Prose { key, .. }
            | Self::Code { key, .. }
            | Self::Rule { key, .. }
            | Self::Badge { key, .. }
            | Self::Row { key, .. }
            | Self::Stack { key, .. } => key.as_ref(),
            Self::Button { key, .. }
            | Self::Input { key, .. }
            | Self::Graph { key, .. }
            | Self::VirtualList { key, .. }
            | Self::Mount { key, .. } => Some(key),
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
pub struct Plan(Node);

impl Plan {
    pub fn new(root: Node, limits: Limits) -> Result<Self, ContractError> {
        let mut budget = Budget {
            limits,
            nodes: 0,
            bytes: 0,
            mounts: BTreeSet::new(),
            lists: BTreeSet::new(),
            in_virtual_row: false,
        };
        budget.check(&root, 1, "plan", None)?;
        Ok(Self(root))
    }

    pub fn root(&self) -> &Node {
        &self.0
    }

    pub fn virtual_lists(&self) -> BTreeSet<&NodeKey> {
        fn collect<'a>(node: &'a Node, lists: &mut BTreeSet<&'a NodeKey>) {
            match node {
                Node::Styled { content, .. } => collect(content, lists),
                Node::Split { rail, content, .. }
                | Node::Header {
                    header: rail,
                    content,
                }
                | Node::Footer {
                    footer: rail,
                    content,
                } => {
                    collect(rail, lists);
                    collect(content, lists);
                }
                Node::Row { children, .. } | Node::Stack { children, .. } => {
                    for child in children {
                        collect(child, lists);
                    }
                }
                Node::VirtualList { key, .. } => {
                    lists.insert(key);
                }
                _ => {}
            }
        }
        let mut lists = BTreeSet::new();
        collect(self.root(), &mut lists);
        lists
    }

    /// Bindings suppressed by a disabled style are absent from the native frame.
    pub fn disabled_bindings(&self) -> BTreeSet<BindingRef> {
        fn collect(node: &Node, disabled: &mut BTreeSet<BindingRef>) {
            match node {
                Node::Styled { style, content } => {
                    if style.disabled == Some(true)
                        && let Node::Button { binding, .. } = content.as_ref()
                    {
                        disabled.insert(*binding);
                    }
                    collect(content, disabled);
                }
                Node::Row { children, .. } | Node::Stack { children, .. } => {
                    for child in children {
                        collect(child, disabled);
                    }
                }
                Node::VirtualList { list, .. } => {
                    for row in &list.rows {
                        collect(&row.content, disabled);
                    }
                }
                Node::Split { rail, content, .. }
                | Node::Header {
                    header: rail,
                    content,
                }
                | Node::Footer {
                    footer: rail,
                    content,
                } => {
                    collect(rail, disabled);
                    collect(content, disabled);
                }
                _ => {}
            }
        }
        let mut disabled = BTreeSet::new();
        collect(self.root(), &mut disabled);
        disabled
    }
}

struct Budget {
    limits: Limits,
    nodes: usize,
    bytes: usize,
    mounts: BTreeSet<MountToken>,
    lists: BTreeSet<NodeKey>,
    in_virtual_row: bool,
}

impl Budget {
    fn check(
        &mut self,
        node: &Node,
        depth: usize,
        path: &str,
        accessible_name: Option<&str>,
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
                    style.accessible_name.as_deref(),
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
            Node::Button { label, .. } => {
                let path = format!("{path}.label");
                if accessible_name.is_none() && label.trim().is_empty() {
                    return Err(error(
                        &path,
                        "a button needs an accessible name",
                    ));
                }
                self.charge(label, &path)?;
            }
            Node::Input {
                label,
                field,
                placeholder,
                ..
            } => {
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
            Node::Graph {
                height,
                nodes,
                edges,
                ..
            } => {
                self.graph(*height, nodes, edges, path)?;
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
                if self.in_virtual_row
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
                if self.in_virtual_row {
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
        if list.count > 1_000_000 || !(32..=256).contains(&list.row_height) {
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
        self.in_virtual_row = true;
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
        self.in_virtual_row = false;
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
        if !(tintable || layout) {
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
            ("selected", style.selected.is_none() || button),
            ("icon", style.icon.is_none() || button || text),
            ("mark", style.mark.is_none() || button || text),
            ("kbd", style.kbd.is_none() || button),
            ("badge", style.badge.is_none() || button),
            ("variant", style.variant.is_none() || button),
            ("justify", style.justify.is_none() || layout),
            ("surface", style.surface.is_none() || layout),
            ("grow", style.grow.is_none() || layout || text || button),
            ("max_width", style.max_width.is_none() || layout),
            ("meter", style.meter.is_none() || text),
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
        height: u16,
        nodes: &[GraphNode],
        edges: &[[NodeKey; 2]],
        path: &str,
    ) -> Result<(), ContractError> {
        if !(4..=40).contains(&height) {
            return Err(error(
                &format!("{path}.height"),
                "graph height must be between 4 and 40",
            ));
        }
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

fn is_false(value: &bool) -> bool {
    !*value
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

    #[test]
    fn prose_code_rule_switch_and_input_roundtrip_and_validate() {
        let tree = stack(vec![
            Node::Prose {
                key: Some(NodeKey("body".into())),
                markdown: "# Heading\n\nSome **bold** prose.".into(),
            },
            Node::Code {
                key: Some(NodeKey("snippet".into())),
                lang: Some("rust".into()),
                text: "fn main() {}".into(),
            },
            Node::Code {
                key: None,
                lang: None,
                text: "plain".into(),
            },
            Node::Rule {
                key: Some(NodeKey("sep".into())),
            },
            Node::Styled {
                style: Style {
                    variant: Some(ButtonVariant::Switch),
                    selected: Some(true),
                    ..Style::default()
                },
                content: Box::new(button("toggle", 1)),
            },
            Node::Input {
                key: NodeKey("token".into()),
                label: "API Token".into(),
                field: "api_token".into(),
                secret: true,
                placeholder: Some("sk-...".into()),
                submit: Some(BindingRef(2)),
            },
            Node::Input {
                key: NodeKey("plain".into()),
                label: "Name".into(),
                field: "name".into(),
                secret: false,
                placeholder: None,
                submit: None,
            },
        ]);

        let json = serde_json::to_value(&tree).unwrap();
        let decoded = Node::decode(json.clone()).unwrap();
        assert_eq!(decoded, tree);
        assert!(Plan::new(decoded, Limits::default()).is_ok());

        // Legacy Input JSON without optional fields still decodes cleanly.
        let legacy_input = serde_json::json!({
            "piece": "input",
            "key": "legacy",
            "label": "Title",
            "field": "title",
        });
        assert_eq!(
            Node::decode(legacy_input).unwrap(),
            Node::Input {
                key: NodeKey("legacy".into()),
                label: "Title".into(),
                field: "title".into(),
                secret: false,
                placeholder: None,
                submit: None,
            }
        );

        // Optional false/None fields are omitted on serialization.
        let plain_input_json = &json["children"][6];
        assert!(plain_input_json.get("secret").is_none());
        assert!(plain_input_json.get("placeholder").is_none());
        assert!(plain_input_json.get("submit").is_none());

        // Switch variant wire name is "switch".
        assert_eq!(
            json["children"][4]["style"]["variant"],
            serde_json::json!("switch")
        );

        // Byte budgets charge prose markdown, code lang/text, and input placeholder.
        let prose_too_large = Plan::new(
            Node::Prose {
                key: None,
                markdown: "123456".into(),
            },
            Limits {
                bytes: 5,
                ..Limits::default()
            },
        )
        .unwrap_err();
        assert_eq!(prose_too_large.path, "plan.markdown");

        let code_lang_too_large = Plan::new(
            Node::Code {
                key: None,
                lang: Some("typescript".into()),
                text: "x".into(),
            },
            Limits {
                bytes: 5,
                ..Limits::default()
            },
        )
        .unwrap_err();
        assert_eq!(code_lang_too_large.path, "plan.lang");

        let placeholder_too_large = Plan::new(
            Node::Input {
                key: NodeKey("k".into()),
                label: "L".into(),
                field: "f".into(),
                secret: false,
                placeholder: Some("123456".into()),
                submit: None,
            },
            Limits {
                bytes: 6,
                ..Limits::default()
            },
        )
        .unwrap_err();
        assert_eq!(placeholder_too_large.path, "plan.placeholder");

        // Duplicate sibling keys on Prose/Code/Rule are rejected.
        let dup_rule = Plan::new(
            stack(vec![
                Node::Rule {
                    key: Some(NodeKey("r".into())),
                },
                Node::Prose {
                    key: Some(NodeKey("r".into())),
                    markdown: "hi".into(),
                },
            ]),
            Limits::default(),
        )
        .unwrap_err();
        assert_eq!(dup_rule.path, "plan.children[1].key");
    }
}

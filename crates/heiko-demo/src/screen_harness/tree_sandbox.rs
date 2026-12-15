//! Sandboxed renderer for Luau `app:render_tree(...)` tests backed by
//! [`heiko_ui_client::plan::Node`] and [`heiko_ui_tree_rune::client::Draw`].

use std::{collections::BTreeMap, rc::Rc};

use heiko_ui_client::{
    ContributionId,
    PackageId,
    binding::{LocalControl, MountId, Owner, Registry},
    plan::{
        BindingRef,
        ButtonVariant,
        Coordinate,
        GraphNode,
        GraphTone,
        Limits,
        Node,
        NodeKey,
        Plan,
        Style,
        Surface,
        TextHierarchy,
    },
};
use heiko_ui_data::theme::Palette;
use heiko_ui_tree_rune::client::Draw;
use rune::{Cx, El, ScrollSpec, col, el};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SandboxAction {
    Plugin { action: String, args: Value },
    Navigate(String),
    Ui { key: String, value: Value },
}

impl SandboxAction {
    pub(super) fn into_json(self) -> Value {
        match self {
            Self::Plugin { action, args } => json!({
                "kind": "plugin",
                "action": action,
                "args": args,
            }),
            Self::Navigate(link) => json!({
                "kind": "navigate",
                "link": link,
            }),
            Self::Ui { key, value } => json!({
                "kind": "ui",
                "key": key,
                "value": value,
            }),
        }
    }
}

pub(super) struct TreeSandboxState {
    pub(super) plan: Plan,
    pub(super) owner: Owner,
    pub(super) registry: Registry<SandboxAction>,
    pub(super) mount: MountId,
    pub(super) bindings: BTreeMap<BindingRef, LocalControl>,
    pub(super) last_piece: Option<Value>,
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) acted: Vec<SandboxAction>,
}

impl TreeSandboxState {
    pub(super) fn new(width: f32, height: f32) -> Self {
        let owner = sandbox_owner();
        let mut registry = Registry::default();
        let mount = registry.mount(owner.clone()).expect("sandbox mount");
        let plan = Plan::new(
            Node::Text {
                key: None,
                text: String::new(),
            },
            sandbox_limits(),
        )
        .expect("empty sandbox plan");
        Self {
            plan,
            owner,
            registry,
            mount,
            bindings: BTreeMap::new(),
            last_piece: None,
            width,
            height,
            acted: Vec::new(),
        }
    }

    pub(super) fn set_piece(&mut self, piece: &Value) {
        self.last_piece = Some(piece.clone());
        self.rebuild();
    }

    pub(super) fn resize(&mut self, width: f32, height: f32) {
        let was_compact = self.width < 720.0;
        self.width = width;
        self.height = height;
        if was_compact != (width < 720.0) && self.last_piece.is_some() {
            self.rebuild();
        }
    }

    fn rebuild(&mut self) {
        let Some(piece) = self.last_piece.as_ref() else {
            return;
        };
        let mut lower = Lowerer::new("plugin", self.width < 720.0);
        let root = lower.lower(piece);
        let plan = Plan::new(root, sandbox_limits()).unwrap_or_else(|_| {
            Plan::new(
                Node::Text {
                    key: None,
                    text: String::new(),
                },
                sandbox_limits(),
            )
            .expect("fallback plan")
        });
        let _ = self.registry.paint(self.mount, lower.controls);
        self.plan = plan;
        self.bindings = lower.bindings;
    }
}

pub(super) fn tree_sandbox_view(
    s: &TreeSandboxState,
    _cx: &mut Cx<TreeSandboxState>,
) -> El {
    let palette = &Palette::HEIKO;
    let on_press =
        Rc::new(|state: &mut TreeSandboxState, handle, _tx: &mut _| {
            if let Some(action) = state.registry.resolve(&state.owner, handle) {
                state.acted.push(action.clone());
            }
        });
    let drawn = Draw {
        palette,
        registry: &s.registry,
        mount: s.mount,
        bindings: &s.bindings,
        on_press,
        preserve_focus: None,
        child: &|_| None,
        on_virtual_range: None,
        virtual_scroll: None,
        compact: s.width < 720.0,
        width: s.width,
    }
    .render(&s.plan)
    .map(|frame| frame.view)
    .unwrap_or_else(|_| col());

    col()
        .key("tree-sandbox")
        .w_full()
        .h_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(el().w(s.width).child(drawn.w_full()))
}

fn sandbox_owner() -> Owner {
    Owner {
        window: 1,
        surface: "tree-sandbox".into(),
        package: PackageId::new("tree-sandbox"),
        contribution: ContributionId::new("sandbox"),
        project: None,
    }
}

fn sandbox_limits() -> Limits {
    Limits {
        depth: 64,
        nodes: 8192,
        bytes: 512 * 1024,
        children: 512,
    }
}

struct Lowerer<'a> {
    plugin: &'a str,
    compact: bool,
    next_id: u64,
    controls: Vec<(LocalControl, SandboxAction)>,
    bindings: BTreeMap<BindingRef, LocalControl>,
}

impl<'a> Lowerer<'a> {
    fn new(plugin: &'a str, compact: bool) -> Self {
        Self {
            plugin,
            compact,
            next_id: 1,
            controls: Vec::new(),
            bindings: BTreeMap::new(),
        }
    }

    fn alloc_key(&mut self, prefix: &str) -> NodeKey {
        let id = self.next_id;
        self.next_id += 1;
        NodeKey(format!("{prefix}-{id}"))
    }

    fn bind(&mut self, key: &NodeKey, action: SandboxAction) -> BindingRef {
        let id = self.next_id;
        self.next_id += 1;
        let binding = BindingRef(id);
        let local = LocalControl {
            entity: None,
            key: key.clone(),
        };
        self.controls.push((local.clone(), action));
        self.bindings.insert(binding, local);
        binding
    }

    fn qualify_action(&self, action: &str) -> String {
        if action.starts_with("luau/")
            || action.starts_with("luau-page/")
            || action.starts_with("luau-project/")
            || action.starts_with("luau-app/")
        {
            action.to_owned()
        } else {
            format!("luau/{}/{action}", self.plugin)
        }
    }

    fn lower_list(&mut self, value: &Value) -> Vec<Node> {
        value
            .as_array()
            .map(|items| items.iter().map(|item| self.lower(item)).collect())
            .unwrap_or_default()
    }

    fn lower(&mut self, value: &Value) -> Node {
        let Some(obj) = value.as_object() else {
            return match value {
                Value::String(s) => text_node(s.clone()),
                _ => text_node(String::new()),
            };
        };
        let piece =
            obj.get("piece").and_then(Value::as_str).unwrap_or_default();
        match piece {
            "stack" | "scroll" | "modal" => Node::Stack {
                key: None,
                children: self
                    .lower_list(obj.get("children").unwrap_or(&Value::Null)),
            },
            "list" => Node::Stack {
                key: None,
                children: self
                    .lower_list(obj.get("items").unwrap_or(&Value::Null)),
            },
            "card" => Node::Styled {
                style: Style {
                    surface: Some(Surface::Card),
                    ..Default::default()
                },
                content: Box::new(Node::Stack {
                    key: None,
                    children: self.lower_list(
                        obj.get("children").unwrap_or(&Value::Null),
                    ),
                }),
            },
            "ask" => {
                let mut children = Vec::new();
                let text = str_field(obj, "text");
                if !text.is_empty() {
                    children.push(text_node(text));
                }
                let answers =
                    self.lower_list(obj.get("answers").unwrap_or(&Value::Null));
                if !answers.is_empty() {
                    children.push(Node::Stack {
                        key: None,
                        children: answers,
                    });
                }
                children.extend(
                    self.lower_list(
                        obj.get("children").unwrap_or(&Value::Null),
                    ),
                );
                Node::Styled {
                    style: Style {
                        surface: Some(Surface::Card),
                        ..Default::default()
                    },
                    content: Box::new(Node::Stack {
                        key: None,
                        children,
                    }),
                }
            }
            "keys" => Node::Stack {
                key: None,
                children: self
                    .lower_list(obj.get("children").unwrap_or(&Value::Null)),
            },
            "row" | "line" => {
                let children = self
                    .lower_list(obj.get("children").unwrap_or(&Value::Null));
                if self.compact {
                    Node::Stack {
                        key: None,
                        children,
                    }
                } else {
                    Node::Row {
                        key: None,
                        children,
                    }
                }
            }
            "text" | "rich" | "say" | "empty" | "marked" => {
                text_node(str_field(obj, "text"))
            }
            "mono" | "num" => styled_text(
                str_field(obj, "text"),
                Some(TextHierarchy::Mono),
                None,
            ),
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
                if let Some(sub) = obj.get("sub").and_then(Value::as_str)
                    && !sub.is_empty()
                {
                    children.push(styled_text(
                        sub.to_owned(),
                        Some(TextHierarchy::Caption),
                        None,
                    ));
                }
                Node::Stack {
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
            "pill" | "badge" => Node::Badge {
                key: None,
                text: str_field(obj, "text"),
                hot: obj.get("hot").and_then(Value::as_bool).unwrap_or(false),
            },
            "markdown" | "prose" => Node::Prose {
                key: None,
                markdown: obj
                    .get("markdown")
                    .or_else(|| obj.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            },
            "code" | "diff" => Node::Code {
                key: None,
                lang: obj
                    .get("lang")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                text: str_field(obj, "text"),
            },
            "rule" => Node::Rule { key: None },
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
                let binding = self.bind(
                    &key,
                    SandboxAction::Plugin {
                        action: self.qualify_action(action),
                        args,
                    },
                );
                let variant = match obj.get("kind").and_then(Value::as_str) {
                    Some("primary") => Some(ButtonVariant::Primary),
                    Some("danger") => Some(ButtonVariant::Danger),
                    Some("plain" | "ghost") => Some(ButtonVariant::Ghost),
                    _ => Some(ButtonVariant::Secondary),
                };
                let disabled = obj.get("disabled").and_then(Value::as_bool);
                let button = Node::Button {
                    key,
                    label,
                    binding,
                };
                Node::Styled {
                    style: Style {
                        variant,
                        disabled,
                        ..Default::default()
                    },
                    content: Box::new(button),
                }
            }
            "link" => {
                let label = str_field(obj, "label");
                let to = obj.get("to").cloned().unwrap_or(Value::Null);
                let key = self.alloc_key("link");
                let binding =
                    self.bind(&key, SandboxAction::Navigate(to.to_string()));
                Node::Styled {
                    style: Style {
                        variant: Some(ButtonVariant::Ghost),
                        ..Default::default()
                    },
                    content: Box::new(Node::Button {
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
                let binding = self.bind(
                    &key,
                    SandboxAction::Ui {
                        key: ui_key,
                        value: json!(true),
                    },
                );
                Node::Button {
                    key,
                    label,
                    binding,
                }
            }
            "switch" => {
                let label = str_field(obj, "label");
                let action = str_field(obj, "action");
                let args = obj.get("args").cloned().unwrap_or(json!({}));
                let key = self.alloc_key("switch");
                let binding = self.bind(
                    &key,
                    SandboxAction::Plugin {
                        action: self.qualify_action(&action),
                        args,
                    },
                );
                Node::Styled {
                    style: Style {
                        variant: Some(ButtonVariant::Switch),
                        ..Default::default()
                    },
                    content: Box::new(Node::Button {
                        key,
                        label,
                        binding,
                    }),
                }
            }
            "segments" => {
                let action = str_field(obj, "action");
                let args = obj.get("args").cloned().unwrap_or(json!({}));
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
                        let mut call_args = args.clone();
                        if let Some(map) = call_args.as_object_mut() {
                            map.insert("value".into(), val);
                        }
                        let key = self.alloc_key("seg");
                        let binding = self.bind(
                            &key,
                            SandboxAction::Plugin {
                                action: self.qualify_action(&action),
                                args: call_args,
                            },
                        );
                        Node::Styled {
                            style: Style {
                                variant: Some(ButtonVariant::Segment),
                                ..Default::default()
                            },
                            content: Box::new(Node::Button {
                                key,
                                label,
                                binding,
                            }),
                        }
                    })
                    .collect();
                Node::Row {
                    key: None,
                    children,
                }
            }
            "section" => {
                let mut children = Vec::new();
                let title = str_field(obj, "title");
                if !title.is_empty() {
                    children.push(styled_text(
                        title,
                        Some(TextHierarchy::Heading),
                        None,
                    ));
                }
                if let Some(body) = obj.get("children") {
                    children.extend(self.lower_list(body));
                }
                Node::Stack {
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
                    children.extend(self.lower_list(body));
                }
                Node::Stack {
                    key: None,
                    children,
                }
            }
            "header" => {
                let mut children = Vec::new();
                if let Some(title) = obj.get("title").and_then(Value::as_str) {
                    children.push(styled_text(
                        title.to_owned(),
                        Some(TextHierarchy::Title),
                        None,
                    ));
                }
                if let Some(right) = obj.get("right") {
                    children.extend(self.lower_list(right));
                }
                Node::Stack {
                    key: None,
                    children,
                }
            }
            "table" => {
                let mut rows = Vec::new();
                if let Some(head) = obj.get("head").and_then(Value::as_array)
                    && !head.is_empty()
                {
                    let cells = head
                        .iter()
                        .map(|h| {
                            styled_text(
                                h.as_str().unwrap_or_default().to_owned(),
                                Some(TextHierarchy::Caption),
                                None,
                            )
                        })
                        .collect();
                    rows.push(Node::Row {
                        key: None,
                        children: cells,
                    });
                }
                if let Some(body) = obj.get("rows").and_then(Value::as_array) {
                    for row in body {
                        let cells = self.lower_list(row);
                        rows.push(Node::Stack {
                            key: None,
                            children: cells,
                        });
                    }
                }
                Node::Stack {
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
                                Node::Row {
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
                Node::Stack {
                    key: None,
                    children: rows,
                }
            }
            "input" | "search" => {
                let mut children = Vec::new();
                let placeholder = obj
                    .get("placeholder")
                    .or_else(|| obj.get("label"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                children.push(Node::Styled {
                    style: Style {
                        surface: Some(Surface::Inset),
                        ..Default::default()
                    },
                    content: Box::new(Node::Stack {
                        key: None,
                        children: vec![text_node(placeholder)],
                    }),
                });
                if let Some(submit_label) =
                    obj.get("submit").and_then(Value::as_str)
                    && !submit_label.trim().is_empty()
                    && let Some(action) =
                        obj.get("action").and_then(Value::as_str)
                {
                    let args = obj.get("args").cloned().unwrap_or(json!({}));
                    let key = self.alloc_key("submit");
                    let binding = self.bind(
                        &key,
                        SandboxAction::Plugin {
                            action: self.qualify_action(action),
                            args,
                        },
                    );
                    children.push(Node::Button {
                        key,
                        label: submit_label.to_owned(),
                        binding,
                    });
                }
                Node::Stack {
                    key: None,
                    children,
                }
            }
            "graph" => {
                let height = obj
                    .get("height")
                    .and_then(Value::as_f64)
                    .map(|h| (h * 16.0).clamp(120.0, 600.0) as u16)
                    .unwrap_or(200);
                let nodes = obj
                    .get("nodes")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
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
                                GraphNode {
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
                                    binding: None,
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
                Node::Graph {
                    key: self.alloc_key("graph"),
                    height,
                    nodes,
                    edges,
                }
            }
            "status" | "step" | "rule_row" | "server" | "change" | "note" => {
                let mut children = Vec::new();
                for field in [
                    "title", "label", "name", "verb", "text", "detail", "sub",
                    "summary",
                ] {
                    if let Some(s) = obj.get(field).and_then(Value::as_str)
                        && !s.is_empty()
                    {
                        children.push(text_node(s.to_owned()));
                    }
                }
                if let Some(body) = obj.get("children") {
                    children.extend(self.lower_list(body));
                }
                if let Some(body) = obj.get("body") {
                    children.push(self.lower(body));
                }
                Node::Stack {
                    key: None,
                    children,
                }
            }
            "tabs" => {
                let mut children = Vec::new();
                if let Some(tabs) = obj.get("tabs").and_then(Value::as_array) {
                    for tab in tabs {
                        if let Some(label) =
                            tab.get("label").and_then(Value::as_str)
                        {
                            children.push(text_node(label.to_owned()));
                        }
                        if let Some(body) = tab.get("children") {
                            children.extend(self.lower_list(body));
                        }
                    }
                }
                Node::Stack {
                    key: None,
                    children,
                }
            }
            "board" => {
                let mut children = Vec::new();
                if let Some(cols) = obj.get("columns").and_then(Value::as_array)
                {
                    for col in cols {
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
                            for card in cards {
                                if let Some(title) =
                                    card.get("title").and_then(Value::as_str)
                                {
                                    children.push(text_node(title.to_owned()));
                                }
                            }
                        }
                    }
                }
                Node::Stack {
                    key: None,
                    children,
                }
            }
            "bars" => {
                let mut children = Vec::new();
                if let Some(bars) = obj.get("bars").and_then(Value::as_array) {
                    for bar in bars {
                        if let Some(label) =
                            bar.get("label").and_then(Value::as_str)
                        {
                            children.push(text_node(label.to_owned()));
                        }
                    }
                }
                Node::Stack {
                    key: None,
                    children,
                }
            }
            "gap" | "spacer" => text_node(String::new()),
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

fn str_field(obj: &serde_json::Map<String, Value>, key: &str) -> String {
    obj.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn text_node(text: String) -> Node {
    Node::Text { key: None, text }
}

fn styled_text(
    text: String,
    hierarchy: Option<TextHierarchy>,
    tone: Option<GraphTone>,
) -> Node {
    let node = text_node(text);
    if hierarchy.is_none() && tone.is_none() {
        return node;
    }
    Node::Styled {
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

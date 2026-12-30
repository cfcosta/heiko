use std::collections::BTreeMap;

use heiko_ui_client::plan::{
    Alignment,
    BindingRef,
    ButtonVariant,
    Editor,
    Node as PlanNode,
    NodeKey,
    Spacing,
    Style,
    Surface,
    TextHierarchy,
};
use serde::Deserialize;
use serde_json::Value;

use super::{
    Act,
    MAX_CHILDREN,
    MAX_DEPTH,
    PieceSource,
    rebase::{spacer_node, styled_text, table_cell, text_node},
    wire::{KeyValueWire, LinkWire, PieceWire, SegmentChoiceWire, WireNode},
};
use crate::Link;

pub(super) struct PieceLowerer<'a> {
    source: Option<&'a PieceSource<'a>>,
    next_id: u64,
    pub(super) bindings: BTreeMap<u64, Act>,
}

impl<'a> PieceLowerer<'a> {
    pub(super) fn new(source: Option<&'a PieceSource<'a>>) -> Self {
        Self {
            source,
            next_id: 1,
            bindings: BTreeMap::new(),
        }
    }

    pub(super) fn text_input(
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

    pub(super) fn secret(
        &mut self,
        key: crate::credentials::PluginKey,
        placeholder: Option<String>,
    ) -> PlanNode {
        let field = key.field();
        let submit = self.bind(Act::SaveKey(key));
        self.input(field, Editor::Secret, placeholder, Some(submit))
    }

    pub(super) fn input(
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

    pub(super) fn alloc_key(&mut self, prefix: &str) -> NodeKey {
        let id = self.next_id;
        self.next_id += 1;
        NodeKey(format!("{prefix}-{id}"))
    }

    pub(super) fn bind(&mut self, act: Act) -> BindingRef {
        let id = self.next_id;
        self.next_id += 1;
        self.bindings.insert(id, act);
        BindingRef(id)
    }

    pub(super) fn own_id(&self, id: &str) -> String {
        match self.source {
            Some(source) => format!("{}/{id}", source.plugin),
            None => id.to_owned(),
        }
    }

    pub(super) fn qualify_action(&self, action: &str) -> String {
        match self.source {
            Some(source) => {
                format!("{}{}/{action}", source.action_prefix, source.plugin)
            }
            None => action.to_owned(),
        }
    }

    pub(super) fn qualify_link(&self, to: Option<LinkWire>) -> Option<Link> {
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

    pub(super) fn lower_list(
        &mut self,
        items: &[Value],
        depth: usize,
    ) -> Vec<PlanNode> {
        items
            .iter()
            .take(MAX_CHILDREN)
            .map(|item| self.lower(item, depth))
            .collect()
    }

    pub(super) fn lower(&mut self, value: &Value, depth: usize) -> PlanNode {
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

    pub(super) fn lower_piece(
        &mut self,
        piece: PieceWire,
        next: usize,
    ) -> PlanNode {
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
            PieceWire::Gap => text_node(String::new()),
            PieceWire::Spacer => spacer_node(),
            other => self.lower_component(other, next),
        }
    }
}

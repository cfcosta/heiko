use heiko_ui_client::plan::{
    Alignment,
    ButtonVariant,
    Coordinate,
    GraphHeight,
    GraphNode as PlanGraphNode,
    GraphTone,
    Node as PlanNode,
    NodeKey,
    Spacing,
    Style,
    Surface,
    TextHierarchy,
};
use serde_json::Value;

use super::{
    Act,
    MAX_CHILDREN,
    lower::PieceLowerer,
    rebase::{styled_text, text_node},
    wire::{
        ChartPointWire,
        DetailRowWire,
        OrIgnore,
        PieceWire,
        ScalarText,
        StepWire,
        TabActive,
        TabWire,
    },
};

impl<'a> PieceLowerer<'a> {
    /// A step, a note, a rule, a server or a change: one line with its name
    /// at the left and what qualifies it at the right, then what it says.
    /// A name that leads somewhere is the way there.
    fn lower_step(&mut self, step: StepWire, next: usize) -> PlanNode {
        let some = |text: Option<String>| text.filter(|s| !s.is_empty());
        let caption =
            |text| styled_text(text, Some(TextHierarchy::Caption), None);
        let act = if let Some(link) = self.qualify_link(step.to) {
            Some(("link", Act::Navigate(link)))
        } else {
            step.action.map(|action| {
                let action = self.qualify_action(&action);
                let args = step.args;
                ("act", Act::Plugin { action, args })
            })
        };
        let mut line = Vec::new();
        if let Some(tool) = some(step.tool) {
            line.push(styled_text(tool, Some(TextHierarchy::Tool), None));
        }
        let mut names = [step.title, step.label, step.name]
            .into_iter()
            .filter_map(some);
        let name = names.next();
        match act {
            Some((kind, act)) => {
                let key = self.alloc_key(kind);
                let binding = self.bind(act);
                line.push(PlanNode::Styled {
                    style: Style {
                        variant: Some(ButtonVariant::Ghost),
                        grow: Some(true),
                        ..Default::default()
                    },
                    content: Box::new(PlanNode::Button {
                        key,
                        label: name.unwrap_or_else(|| "Open".to_owned()),
                        binding,
                    }),
                });
            }
            None => line.extend(name.map(text_node)),
        }
        line.extend(names.map(text_node));
        line.extend(
            [step.verb, step.subject]
                .into_iter()
                .filter_map(some)
                .map(text_node),
        );
        line.extend(some(step.pill).map(|text| PlanNode::Badge {
            key: None,
            text,
            hot: false,
        }));
        line.extend(
            [step.receipt, step.links, step.age]
                .into_iter()
                .filter_map(some)
                .map(caption),
        );
        let mut children = Vec::new();
        if !line.is_empty() {
            children.push(PlanNode::Styled {
                style: Style {
                    align: Some(Alignment::Center),
                    spacing: Some(Spacing::Normal),
                    ..Default::default()
                },
                content: Box::new(PlanNode::Row {
                    key: None,
                    children: line,
                }),
            });
        }
        children.extend(
            [step.text, step.detail, step.sub, step.summary]
                .into_iter()
                .filter_map(some)
                .map(caption),
        );
        children.extend(self.lower_list(&step.children, next));
        if let Some(body) = step.body {
            children.push(self.lower(&body, next));
        }
        PlanNode::Styled {
            style: Style {
                surface: Some(Surface::TableRow),
                spacing: Some(Spacing::None),
                ..Default::default()
            },
            content: Box::new(PlanNode::Stack {
                key: None,
                children,
            }),
        }
    }

    pub(super) fn lower_component(
        &mut self,
        piece: PieceWire,
        next: usize,
    ) -> PlanNode {
        match piece {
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
            PieceWire::Step(step) => self.lower_step(*step, next),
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
                    Some(TextHierarchy::Figure),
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
                        let mut val_node = self.lower(&value, next);
                        // A row is as wide as it can be. Beside its label it
                        // takes what the label leaves.
                        if matches!(val_node, PlanNode::Row { .. }) {
                            val_node = PlanNode::Styled {
                                style: Style {
                                    grow: Some(true),
                                    ..Default::default()
                                },
                                content: Box::new(val_node),
                            };
                        }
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
            _ => unreachable!("handled in lower_piece"),
        }
    }
}

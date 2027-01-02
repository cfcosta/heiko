use std::collections::BTreeMap;

use heiko_ui_client::plan::{
    GraphTone,
    MountToken,
    Node as PlanNode,
    NodeKey,
    Style,
    TextHierarchy,
};

use super::{Act, FetchSpec, Node};

pub(super) fn text_node(text: String) -> PlanNode {
    PlanNode::Text { key: None, text }
}

pub(super) fn spacer_node() -> PlanNode {
    PlanNode::Styled {
        style: Style {
            grow: Some(true),
            ..Default::default()
        },
        content: Box::new(text_node(String::new())),
    }
}

pub(super) fn table_cell(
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

pub(super) fn styled_text(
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
pub(super) fn merge_children(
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
        PlanNode::Press { press, content, .. } => {
            rebase_plan_node(press, binding_offset, mount_offset, child_idx);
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
        | PlanNode::Track { .. }
        | PlanNode::Badge { .. }
        | PlanNode::VirtualList { .. } => {}
    }
}

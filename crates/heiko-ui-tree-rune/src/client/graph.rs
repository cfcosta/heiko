use std::{collections::BTreeMap, rc::Rc};

use heiko_ui_client::{
    RecordId,
    binding::Handle,
    plan::{GraphNode, GraphTone, NodeKey, graph_control_key},
};
use heiko_ui_data::theme::{Palette, Type, radius, size};
use heiko_ui_plugin::tree::{MAX_CHILDREN, Tone};
use rune::{Cursor, El, Shape, canvas_with, el};

use super::{Draw, ShortcutHint, controls::with_shortcut};
use crate::style::{sp, text_truncated, to_rune_color, tone_color};

impl<S: 'static, T: Eq> Draw<'_, S, T> {
    pub(super) fn render_graph(
        &self,
        key: &NodeKey,
        height_rems: f32,
        nodes: &[GraphNode],
        edges: &[[NodeKey; 2]],
        controls: &mut BTreeMap<String, Handle>,
        shortcuts: &ShortcutHint<'_>,
    ) -> Result<El, String> {
        let palette = self.palette;
        let mut actions = BTreeMap::new();
        for node in nodes {
            if let Some(binding) = node.binding {
                let local = graph_control_key(key, &node.id);
                let entity = RecordId::new(node.id.0.clone());
                actions.insert(
                    node.id.0.clone(),
                    self.control(binding, &local, Some(&entity), controls)?,
                );
            }
        }
        Ok(draw_graph_layout(
            height_rems,
            nodes,
            edges,
            self.width,
            palette,
            |_, node, item| {
                let Some((id, handle)) = actions.get(&node.id.0) else {
                    return item.key(format!("graph-node-{}", node.id.0));
                };
                let handle = *handle;
                let press = Rc::clone(&self.on_press);
                let hint = shortcuts(handle);
                with_shortcut(
                    item.key(id.clone())
                        .role("button")
                        .label(node.label.clone())
                        .focusable(true)
                        .press_on_return()
                        .cursor(Cursor::Pointer)
                        .on_press_tx::<S>(move |state, tx| {
                            press(state, handle, tx)
                        }),
                    hint,
                )
            },
        )
        .key(key.0.clone()))
    }
}

pub(super) fn graph_tone(tone: GraphTone) -> Tone {
    match tone {
        GraphTone::Neutral => Tone::Neutral,
        GraphTone::Good => Tone::Good,
        GraphTone::Warn => Tone::Warn,
        GraphTone::Bad => Tone::Bad,
        GraphTone::Info => Tone::Info,
    }
}

const REM: f32 = 16.0;

fn draw_graph_layout(
    height_rems: f32,
    nodes: &[GraphNode],
    edges: &[[NodeKey; 2]],
    available_width: f32,
    palette: &Palette,
    decorate: impl Fn(usize, &GraphNode, El) -> El,
) -> El {
    let height_px = height_rems.clamp(4.0, 40.0) * REM;
    let width_px = available_width.max(40.0);

    let spot = |id: &str| {
        nodes.iter().find(|n| n.id.0 == id).map(|n| {
            let x: f32 = n.x.into();
            let y: f32 = n.y.into();
            ((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)), n.focus)
        })
    };
    let accent = to_rune_color(palette.accent_text);
    let border = to_rune_color(palette.border_strong);
    #[derive(Clone, Copy)]
    struct EdgeLine {
        from: (f32, f32),
        to: (f32, f32),
        color: rune::Color,
    }
    let mut descriptions = Vec::new();
    let lines: Vec<EdgeLine> = edges
        .iter()
        .take(MAX_CHILDREN)
        .filter_map(|[from, to]| {
            let ((a, focus_a), (b, focus_b)) = (spot(&from.0)?, spot(&to.0)?);
            descriptions.push(format!("{} → {}", from.0, to.0));
            let color = if focus_a || focus_b { accent } else { border };
            Some(EdgeLine {
                from: a,
                to: b,
                color,
            })
        })
        .collect();

    let edge_canvas = canvas_with(move |[w, h], _scale| {
        let mut shape = Shape::new();
        for edge in &lines {
            let from = [edge.from.0 * w, edge.from.1 * h];
            let to = [edge.to.0 * w, edge.to.1 * h];
            shape = shape.stroke(vec![from, to], size::LINE, edge.color);
            if let Some(arrow) = edge_arrow(from, to) {
                shape = shape.stroke(arrow.to_vec(), size::LINE, edge.color);
            }
        }
        shape
    })
    .w_full()
    .h_full()
    .key("graph-edges")
    .absolute(0.0, 0.0);
    let edge_canvas = if descriptions.is_empty() {
        edge_canvas
    } else {
        edge_canvas.role("img").label(descriptions.join(", "))
    };

    let node_w = size::GRAPH_NODE.min(width_px);
    let node_h = size::PILL;

    let drawn_nodes =
        nodes
            .iter()
            .take(MAX_CHILDREN)
            .enumerate()
            .map(|(idx, node)| {
                let ink = if node.focus {
                    accent
                } else {
                    tone_color(graph_tone(node.tone), border, palette)
                };
                let card = el()
                    .max_w(node_w)
                    .min_w(0.0)
                    .px(sp(2.0))
                    .h(node_h)
                    .center()
                    .fill(to_rune_color(palette.card))
                    .border(size::LINE, ink)
                    .radius(radius::BOX)
                    .child(text_truncated(
                        node.label.clone(),
                        Type::LABEL,
                        to_rune_color(if node.focus {
                            palette.text
                        } else {
                            palette.text_soft
                        }),
                    ));
                let x: f32 = node.x.into();
                let y: f32 = node.y.into();
                let cx = x.clamp(0.0, 1.0) * width_px;
                let cy = y.clamp(0.0, 1.0) * height_px;
                let left = (cx - node_w * 0.5)
                    .clamp(0.0, (width_px - node_w).max(0.0));
                let top = (cy - node_h * 0.5)
                    .clamp(0.0, (height_px - node_h).max(0.0));
                let item = el()
                    .w(node_w)
                    .h(node_h)
                    .center()
                    .absolute(left, top)
                    .child(card);
                decorate(idx, node, item)
            });

    el().w_full()
        .min_w(0.0)
        .h(height_px)
        .clip_soft(0.0)
        .child(edge_canvas)
        .children(drawn_nodes)
}

fn edge_arrow(from: [f32; 2], to: [f32; 2]) -> Option<[[f32; 2]; 3]> {
    let [dx, dy] = [to[0] - from[0], to[1] - from[1]];
    let length = dx.hypot(dy);
    if length < 1.0 {
        return None;
    }
    let [ux, uy] = [dx / length, dy / length];
    let tip = [
        (from[0] + to[0]) * 0.5 + ux * 4.0,
        (from[1] + to[1]) * 0.5 + uy * 4.0,
    ];
    let tail = [tip[0] - ux * 8.0, tip[1] - uy * 8.0];
    Some([
        [tail[0] - uy * 4.0, tail[1] + ux * 4.0],
        tip,
        [tail[0] + uy * 4.0, tail[1] - ux * 4.0],
    ])
}

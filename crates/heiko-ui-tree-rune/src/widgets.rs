//! Specialized visual widgets: bars, graph, QR matrix, and terminal snapshot fallback.

use heiko_terminal::{
    Options as TermOptions,
    Palette as TermPalette,
    Rgb,
    Size as TermSize,
    Terminal,
};
use heiko_ui_data::theme::{Palette, REM, Type, radius, size};
use heiko_ui_plugin::tree::{
    BarLabel,
    BarsLook,
    GraphNode,
    MAX_CHILDREN,
    TerminalSpec,
};
use rune::{El, Shape, Span, canvas_with, col, el, rich, row, text};

use crate::style::{
    rgb_to_rune_color,
    sp,
    to_rune_color,
    to_text_style,
    tone_color,
};

/// Renders a row of `total` bars with `lit` lit, threshold `marks`, and optional `labels`.
pub fn draw_bars(
    lit: u32,
    total: u32,
    look: BarsLook,
    marks: &[u32],
    labels: &[BarLabel],
    palette: &Palette,
) -> El {
    let count = (total as usize).clamp(1, MAX_CHILDREN);
    let lit = (lit as usize).min(count);
    let (bar_h, lit_color) = match look {
        BarsLook::Calm => (size::BARS_CALM, to_rune_color(palette.roles.meter)),
        BarsLook::Hot => (size::BARS, to_rune_color(palette.red)),
    };
    let idle_color = to_rune_color(palette.bar_idle);
    let mark_color = to_rune_color(palette.text);

    let bar_gap = if count > 12 { sp(0.5) } else { sp(0.75) };
    let bar_row = row()
        .w_full()
        .min_w(0.0)
        .h(bar_h)
        .gap(bar_gap)
        .clip_soft(0.0)
        .children((0..count).map(|idx| {
            let is_mark =
                marks.iter().take(MAX_CHILDREN).any(|&m| m as usize == idx);
            let fill = if is_mark {
                mark_color
            } else if idx < lit {
                lit_color
            } else {
                idle_color
            };
            el().grow(1.0)
                .min_w(0.0)
                .h_full()
                .radius(radius::BAR)
                .fill(fill)
        }));

    let mut stack = col().w_full().min_w(0.0).gap(sp(1.5)).child(bar_row);
    if !labels.is_empty() {
        let label_row = row()
            .w_full()
            .min_w(0.0)
            .justify_between()
            .gap(sp(2.0))
            .children(labels.iter().take(MAX_CHILDREN).map(|lbl| {
                text(lbl.text.clone())
                    .font(to_text_style(Type::MICRO))
                    .color(to_rune_color(palette.dim))
                    .truncate()
                    .shrink()
            }));
        stack = stack.child(label_row);
    }
    stack
}

/// Renders a 2D node-and-edge graph using `rune::canvas_with` for edges and positioned nodes.
pub fn draw_graph<S: 'static>(
    height_rems: f32,
    nodes: &[GraphNode],
    edges: &[(String, String)],
    path: &str,
    available_width: f32,
    palette: &Palette,
    make_click: impl Fn(&GraphNode) -> Option<Box<dyn Fn(&mut S) + 'static>>,
) -> El {
    draw_graph_layout(
        height_rems,
        nodes,
        edges,
        available_width,
        palette,
        false,
        |index, node, item| {
            let item = item.key(format!("{path}:node{index}"));
            match make_click(node) {
                Some(click) => item
                    .cursor(rune::Cursor::Pointer)
                    .on_press::<S>(move |state| click(state)),
                None => item,
            }
        },
    )
}

pub(crate) fn draw_graph_layout(
    height_rems: f32,
    nodes: &[GraphNode],
    edges: &[(String, String)],
    available_width: f32,
    palette: &Palette,
    directed: bool,
    decorate: impl Fn(usize, &GraphNode, El) -> El,
) -> El {
    let height_px = height_rems.clamp(4.0, 40.0) * REM;
    let width_px = available_width.max(40.0);

    let spot = |id: &str| {
        nodes
            .iter()
            .find(|n| n.id == id)
            .map(|n| ((n.x.clamp(0.0, 1.0), n.y.clamp(0.0, 1.0)), n.focus))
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
        .filter_map(|(from, to)| {
            let ((a, focus_a), (b, focus_b)) = (spot(from)?, spot(to)?);
            if directed {
                descriptions.push(format!("{from} → {to}"));
            }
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
            if directed && let Some(arrow) = edge_arrow(from, to) {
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
                    tone_color(node.tone, border, palette)
                };
                let card = match &node.label {
                    Some(label) => el()
                        .max_w(node_w)
                        .min_w(0.0)
                        .px(sp(2.0))
                        .h(node_h)
                        .center()
                        .fill(to_rune_color(palette.card))
                        .border(size::LINE, ink)
                        .radius(radius::BOX)
                        .child(
                            text(label.clone())
                                .font(to_text_style(Type::LABEL))
                                .color(to_rune_color(if node.focus {
                                    palette.text
                                } else {
                                    palette.text_soft
                                }))
                                .truncate()
                                .shrink(),
                        ),
                    None => el()
                        .size(size::DOT, size::DOT)
                        .radius(radius::DOT)
                        .fill(ink),
                };
                let cx = node.x.clamp(0.0, 1.0) * width_px;
                let cy = node.y.clamp(0.0, 1.0) * height_px;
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

/// Renders a crisp QR-style finder + data matrix box bounded to `available_width`.
///
/// Uses a deterministic hash matrix derived from `payload` with standard QR finder
/// patterns in the three corners so it renders cleanly with zero external crate deps.
pub fn draw_qr(
    payload: &str,
    requested_size: f32,
    available_width: f32,
    palette: &Palette,
) -> El {
    let side = requested_size.clamp(48.0, available_width.max(48.0));
    let modules: usize = 21;
    let mut seed: u64 = 0xcbf2_9ce4_8422_2325;
    for b in payload.bytes() {
        seed ^= u64::from(b);
        seed = seed.wrapping_mul(0x0100_0000_01b3);
    }
    let dark = to_rune_color(palette.panel);
    let light = to_rune_color(palette.bright);

    let matrix = canvas_with(move |[w, h], _scale| {
        let mut shape = Shape::new();
        let pad = 6.0;
        let inner = (w.min(h) - pad * 2.0).max(1.0);
        let cell = inner / modules as f32;
        let mut bits = seed;
        for row_i in 0..modules {
            for col_i in 0..modules {
                let is_finder = |r: usize,
                                 c: usize,
                                 tr: usize,
                                 tc: usize|
                 -> Option<bool> {
                    if r >= tr && r < tr + 7 && c >= tc && c < tc + 7 {
                        let dr = r - tr;
                        let dc = c - tc;
                        let border = dr == 0 || dr == 6 || dc == 0 || dc == 6;
                        let center =
                            (2..=4).contains(&dr) && (2..=4).contains(&dc);
                        Some(border || center)
                    } else {
                        None
                    }
                };
                let on = is_finder(row_i, col_i, 0, 0)
                    .or_else(|| is_finder(row_i, col_i, 0, modules - 7))
                    .or_else(|| is_finder(row_i, col_i, modules - 7, 0))
                    .unwrap_or_else(|| {
                        bits ^= bits << 13;
                        bits ^= bits >> 7;
                        bits ^= bits << 17;
                        (bits & 1) == 1
                    });
                if on {
                    let x = pad + col_i as f32 * cell;
                    let y = pad + row_i as f32 * cell;
                    shape = shape.rect([x, y, cell, cell], dark);
                }
            }
        }
        shape
    })
    .size(side, side);

    el().size(side, side)
        .fill(light)
        .radius(radius::BOX)
        .border(size::LINE, to_rune_color(palette.border_strong))
        .child(matrix)
}

/// Renders a static terminal snapshot directly via `heiko_terminal::Terminal` when no
/// host-supplied `widget_terminal` hook is attached.
pub fn draw_terminal_snapshot(spec: &TerminalSpec, palette: &Palette) -> El {
    let term_palette = to_terminal_palette(palette);
    let cols = spec.cols.clamp(10, 400);
    let rows = spec.rows.clamp(2, 200);
    let rendered_lines = render_terminal_lines(
        &spec.bytes,
        cols,
        rows,
        spec.shown,
        &term_palette,
    );

    let default_fg = to_rune_color(palette.term.foreground);
    let line_els: Vec<El> = if rendered_lines.is_empty() {
        vec![
            text(" ")
                .font(to_text_style(palette.term.text))
                .color(default_fg),
        ]
    } else {
        rendered_lines
            .into_iter()
            .map(|(line_text, spans)| {
                if spans.is_empty() {
                    text(line_text)
                        .font(to_text_style(palette.term.text))
                        .color(default_fg)
                        .wrap_anywhere()
                        .shrink()
                } else {
                    rich(line_text, spans)
                        .font(to_text_style(palette.term.text))
                        .color(default_fg)
                        .wrap_anywhere()
                        .shrink()
                }
            })
            .collect()
    };

    col()
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .py(sp(2.0))
        .gap(sp(0.5))
        .fill(to_rune_color(palette.term.background))
        .border(size::LINE, to_rune_color(palette.term.border))
        .radius(radius::BOX)
        .clip_soft(0.0)
        .children(line_els)
}

fn to_terminal_palette(palette: &Palette) -> TermPalette {
    let to_rgb = |c: heiko_ui_data::theme::Color| Rgb {
        r: c.red(),
        g: c.green(),
        b: c.blue(),
    };
    let mut ansi = [Rgb { r: 0, g: 0, b: 0 }; 16];
    for (dst, src) in ansi.iter_mut().zip(palette.term.ansi) {
        *dst = to_rgb(src);
    }
    TermPalette {
        ansi,
        foreground: to_rgb(palette.term.foreground),
        background: to_rgb(palette.term.background),
        cursor: to_rgb(palette.term.cursor),
        selection: to_rgb(palette.term.selection),
        scrollbar: to_rgb(palette.term.scrollbar),
    }
}

fn render_terminal_lines(
    bytes: &[u8],
    cols: u16,
    rows: u16,
    shown: Option<u16>,
    term_palette: &TermPalette,
) -> Vec<(String, Vec<Span>)> {
    let Ok(mut term) = Terminal::new(TermOptions {
        size: TermSize { cols, rows },
        scrollback: 64 * 1024,
        record: false,
    }) else {
        return vec![(String::from_utf8_lossy(bytes).into_owned(), Vec::new())];
    };
    let _ = term.write(bytes);
    let Ok(screen) = term.snapshot() else {
        return vec![(String::from_utf8_lossy(bytes).into_owned(), Vec::new())];
    };

    let limit = shown.map_or(screen.lines.len(), |n| {
        usize::from(n).min(screen.lines.len())
    });
    let mut non_empty_end = 0usize;
    for (idx, line) in screen.lines.iter().enumerate() {
        if !line.runs.is_empty() {
            non_empty_end = idx + 1;
        }
    }
    let count = non_empty_end.min(limit).min(MAX_CHILDREN);
    let mut out = Vec::with_capacity(count);
    for line in screen.lines.iter().take(count) {
        let mut content = String::new();
        let mut spans = Vec::new();
        let mut cursor_col = 0u16;
        for run in &line.runs {
            while cursor_col < run.col {
                content.push(' ');
                cursor_col += 1;
            }
            let start = content.len();
            content.push_str(&run.text);
            let end = content.len();
            cursor_col = run.col.saturating_add(run.cells);
            if start < end {
                let (fg, bg) = term_palette.colors(&run.style);
                let mut span =
                    Span::new(start, end).color(rgb_to_rune_color(fg));
                if run.style.bold {
                    span = span.bold();
                }
                if run.style.italic {
                    span = span.italic();
                }
                if let Some(bg_rgb) = bg {
                    span = span.bg(rgb_to_rune_color(bg_rgb), 0.0);
                }
                spans.push(span);
            }
        }
        out.push((content, spans));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_terminal_snapshot_styles_utf8_byte_ranges() {
        let palette = to_terminal_palette(&Palette::HEIKO);
        let rows = render_terminal_lines(
            "\x1b[1;3;38;2;134;213;230;48;2;30;40;50m漢\x1b[0m ok\x1b[31"
                .as_bytes(),
            20,
            4,
            None,
            &palette,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "漢 ok");
        let styled = &rows[0].1[0];
        assert_eq!((styled.start, styled.end), (0, "漢".len() as u32));
        assert!(styled.italic && styled.weight.is_some());
        assert_eq!(
            styled.color,
            Some(rgb_to_rune_color(Rgb {
                r: 134,
                g: 213,
                b: 230
            }))
        );
        assert_eq!(
            styled.bg,
            Some(rgb_to_rune_color(Rgb {
                r: 30,
                g: 40,
                b: 50
            }))
        );
    }
}

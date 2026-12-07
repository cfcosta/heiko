//! Monospace fixed-grid terminal renderer for Rune.
//!
//! Renders [`heiko_terminal::Screen`] snapshots (and [`Line`], [`TextRun`],
//! [`Cursor`], [`Style`], [`Scroller`]) into Rune's [`rune::grid`] element
//! using [`TermLook`] colors from [`crate::theme`].

use std::rc::Rc;

use heiko_terminal::{
    Cursor,
    CursorShape,
    Line,
    Palette,
    Screen,
    Scroller,
    Style,
    TextRun,
    Underline,
};
use rune::{Color, El, GridRow, ScrollSpec, Shape, Span, TextStyle, col, grid};

use crate::theme::{TermLook, Theme, Weight, radius, rgb, sp, text_style};

/// Converts a single [`Line`] into a Rune [`GridRow`] at `cols` width.
///
/// Narrow ASCII/BMP single-cell runs are placed into the row's base text with
/// styled [`Span`]s; wide characters (CJK, emoji) and multi-codepoint cells
/// are pinned at their exact column via [`GridRow::cell`] so later columns
/// never drift.
pub fn build_grid_row(
    line: &Line,
    cols: u16,
    base_style: TextStyle,
    cell_w: f32,
    cell_h: f32,
    palette: &Palette,
    cursor: Option<Cursor>,
) -> GridRow {
    let mut text = String::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut fills: Vec<(u16, u16, Color)> = Vec::new();
    let mut pinned: Vec<(u16, u16, String, TextStyle, Color)> = Vec::new();
    let mut over = Shape::new();
    let mut cur_col: u16 = 0;

    let mut runs: Vec<&TextRun> = line.runs.iter().collect();
    runs.sort_by_key(|r| r.col);

    for run in runs {
        if run.cells == 0 {
            continue;
        }
        let col_start = run.col;
        let col_end = col_start.saturating_add(run.cells);
        if cols > 0 && col_start >= cols {
            break;
        }
        let clamped_end = if cols > 0 { col_end.min(cols) } else { col_end };
        let visible_cells = clamped_end.saturating_sub(col_start);
        if visible_cells == 0 {
            continue;
        }

        let (fg_rgb, bg_rgb) = palette.colors(&run.style);
        let mut fg = rgb(fg_rgb);
        if run.style.faint {
            fg = fg.alpha(0.55);
        }
        if run.style.invisible {
            fg = Color::TRANSPARENT;
        }
        if let Some(bg) = bg_rgb {
            fills.push((col_start, clamped_end, rgb(bg)));
        }

        // Pad gap before this run with spaces.
        while cur_col < col_start {
            text.push(' ');
            cur_col += 1;
        }

        // Overlap guard: if a malformed snapshot has overlapping runs, skip
        // columns already emitted.
        if cur_col > col_start {
            continue;
        }

        let char_count = run.text.chars().count();
        let is_simple = !run.text.is_empty()
            && char_count == usize::from(run.cells)
            && run.text.chars().all(|c| !c.is_control());

        let run_style = apply_run_style(base_style, &run.style);

        if is_simple {
            let start_byte = text.len();
            for ch in run.text.chars().take(usize::from(visible_cells)) {
                text.push(ch);
            }
            let end_byte = text.len();
            cur_col = clamped_end;
            if start_byte < end_byte {
                let mut sp_item = Span::new(start_byte, end_byte).color(fg);
                if run.style.bold {
                    sp_item = sp_item.weight(Weight::SEMIBOLD.0);
                }
                if run.style.italic {
                    sp_item = sp_item.italic();
                }
                if run.style.underline != Underline::None {
                    sp_item = sp_item.underline(fg);
                }
                spans.push(sp_item);
            }
        } else {
            // Wide character, combining sequence, or empty-text run: reserve
            // spaces in the base line and pin the glyph at its exact column.
            for _ in 0..visible_cells {
                text.push(' ');
            }
            cur_col = clamped_end;
            if !run.text.is_empty() && !run.style.invisible {
                pinned.push((
                    col_start,
                    visible_cells,
                    run.text.clone(),
                    run_style,
                    fg,
                ));
            }
        }

        if run.style.strikethrough && !run.style.invisible {
            let x = f32::from(col_start) * cell_w;
            let w = f32::from(visible_cells) * cell_w;
            let y = (cell_h * 0.5).round();
            over = over.rect([x, y, w, 1.0], fg);
        }
        if run.style.overline && !run.style.invisible {
            let x = f32::from(col_start) * cell_w;
            let w = f32::from(visible_cells) * cell_w;
            over = over.rect([x, 0.0, w, 1.0], fg);
        }
    }

    if let Some(cur) = cursor
        && cur.visible
        && (cols == 0 || cur.col < cols)
    {
        let c = rgb(palette.cursor);
        let x = f32::from(cur.col) * cell_w;
        over = draw_cursor(over, cur.shape, x, cell_w, cell_h, c);
    }

    let mut row = GridRow::new(text, spans, base_style)
        .wraps(line.wrapped)
        .byte_order(true);
    for (start, end, c) in fills {
        row = row.fill(start, end, c);
    }
    for (col_idx, width, glyph, st, c) in pinned {
        row = row.cell(col_idx, width, glyph, st, c);
    }
    if !over.is_empty() {
        row = row.shape(over);
    }
    row
}

fn apply_run_style(mut style: TextStyle, s: &Style) -> TextStyle {
    if s.bold {
        style.weight = Weight::SEMIBOLD.0;
    }
    if s.italic {
        style = style.italic();
    }
    style
}

fn draw_cursor(
    shape: Shape,
    kind: CursorShape,
    x: f32,
    cell_w: f32,
    cell_h: f32,
    c: Color,
) -> Shape {
    match kind {
        CursorShape::Block => {
            shape.rect([x, 0.0, cell_w, cell_h], c.alpha(0.35))
        }
        CursorShape::BlockHollow => shape
            .rect([x, 0.0, cell_w, 1.0], c)
            .rect([x, (cell_h - 1.0).max(0.0), cell_w, 1.0], c)
            .rect([x, 0.0, 1.0, cell_h], c)
            .rect([(x + cell_w - 1.0).max(x), 0.0, 1.0, cell_h], c),
        CursorShape::Bar => shape.rect([x, 0.0, 2.0, cell_h], c),
        CursorShape::Underline => {
            shape.rect([x, (cell_h - 2.0).max(0.0), cell_w, 2.0], c)
        }
    }
}

/// Renders a [`Screen`] snapshot as a fixed-grid monospace Rune [`El`].
pub fn terminal_grid(screen: &Screen, look: &TermLook) -> El {
    let cell_w = look.cell_width();
    let cell_h = look.cell_height();
    let base_style = text_style(look.text).lh(cell_h);
    let cols = screen.cols.max(1);
    let row_count = screen.lines.len();

    let rows: Vec<Rc<GridRow>> = screen
        .lines
        .iter()
        .enumerate()
        .map(|(row_idx, line)| {
            let row_cursor = screen
                .cursor
                .filter(|c| c.visible && usize::from(c.row) == row_idx);
            Rc::new(build_grid_row(
                line,
                screen.cols,
                base_style,
                cell_w,
                cell_h,
                &look.palette,
                row_cursor,
            ))
        })
        .collect();

    let grid_w = f32::from(cols) * cell_w;
    let grid_h = (row_count.max(1) as f32) * cell_h;

    let mut g = grid(cols, cell_w, cell_h, rows)
        .size(grid_w, grid_h)
        .fill(rgb(look.palette.background));

    if let Some(cur) = screen.cursor
        && cur.visible
        && usize::from(cur.row) < row_count
    {
        g = g.grid_caret(cur.col, cur.row);
    }
    g
}

/// Renders a [`Screen`] inside a bordered, scrollable flat-printed terminal frame.
///
/// When `scroller` is provided, uses `scroller.visible()` to bound the viewport
/// height (falling back to `look.rows`).
pub fn terminal_panel(
    screen: &Screen,
    scroller: Option<&Scroller>,
    look: &TermLook,
    _t: &Theme,
) -> El {
    let max_rows = scroller
        .map(|s| s.visible())
        .filter(|&v| v > 0)
        .unwrap_or(look.rows.max(1));
    let shown_rows = screen.lines.len().clamp(1, max_rows);
    let viewport_h = shown_rows as f32 * look.cell_height() + sp(4.0);

    col()
        .w_full()
        .min_w(0.0)
        .h(viewport_h)
        .padding(sp(2.0))
        .fill(rgb(look.palette.background))
        .border(1.0, look.border)
        .radius(radius::BOX)
        .clip_rounded(radius::BOX)
        .scroll(ScrollSpec::default())
        .scroll_xy()
        .child(terminal_grid(screen, look))
}

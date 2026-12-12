//! Shared flat-printed components built from [`crate::theme`] and [`crate::pieces`].

use rune::{Color, Cursor, El, Shape, canvas, col, el, row, spacer, text};

pub use crate::{assets::State, pieces::*};
use crate::{
    assets::{Icon, icon},
    theme::{
        IconSize,
        Theme,
        Type,
        Weight,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};

/// A section header with title and optional right-aligned metadata.
pub fn section_header(
    title: impl Into<String>,
    meta: Option<String>,
    t: &Theme,
) -> El {
    let mut r = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(sp(3.0))
        .pb(sp(1.5))
        .child(
            text(title)
                .font(text_style(Type::SECTION))
                .color(t.text)
                .shrink(),
        )
        .child(spacer());
    if let Some(meta) = meta {
        r = r.child(
            text(meta)
                .font(text_style(Type::CAPTION))
                .color(t.dim)
                .shrink(),
        );
    }
    r
}

/// Text in the monospace face at `style`'s size.
pub fn mono(content: impl Into<String>, style: Type, c: Color) -> El {
    text(content).font(text_style(style.mono())).color(c)
}

/// Text in `style` and color `c`.
pub fn text_el(content: impl Into<String>, style: Type, c: Color) -> El {
    text(content).font(text_style(style)).color(c)
}

/// Small quiet label over a group inside a section.
pub fn heading(label: &str, t: &Theme) -> El {
    text(label).font(text_style(Type::LABEL)).color(t.dim)
}

/// A screen's title at `style`'s size in semibold.
pub fn title(content: impl Into<String>, style: Type, t: &Theme) -> El {
    text(content)
        .font(text_style_weighted(style.leading(1.25), Weight::SEMIBOLD))
        .color(t.text)
}

/// A field's label above an input.
pub fn label(content: &str, t: &Theme) -> El {
    text(content).font(text_style(Type::SMALL)).color(t.dim)
}

/// A secondary worded action (underlined on hover/emphasis).
pub fn link_action(label: impl Into<String>, t: &Theme) -> El {
    row()
        .center_y()
        .gap(sp(1.5))
        .cursor(Cursor::Pointer)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border_strong)
        .child(
            text(label)
                .font(text_style(Type::CONTROL))
                .color(t.text)
                .truncate()
                .shrink(),
        )
}

/// A quiet navigation link in small print.
pub fn link(label: impl Into<String>, t: &Theme) -> El {
    row().center_y().cursor(Cursor::Pointer).child(
        text(label)
            .font(text_style_weighted(Type::CAPTION, Weight::MEDIUM))
            .color(t.text_soft)
            .truncate()
            .shrink(),
    )
}

/// One segment of a [`seg_control`].
pub fn segment(label: impl Into<String>, picked: bool, t: &Theme) -> El {
    let mut s = row()
        .center()
        .h(size::SEGMENT)
        .min_w(size::SEGMENT_MIN)
        .px(sp(3.0))
        .cursor(Cursor::Pointer)
        .child(
            text(label)
                .font(text_style(Type::CONTROL))
                .color(if picked { t.text } else { t.text_soft }),
        );
    s = if picked {
        s.fill(t.raised)
    } else {
        s.hover_fill(t.card)
    };
    s
}

/// Frame of a segmented control holding [`segment`]s side by side.
pub fn seg_control(segments: impl IntoIterator<Item = El>, t: &Theme) -> El {
    row()
        .border(1.0, t.border_strong)
        .radius(radius::SEGMENTED)
        .clip_rounded(radius::SEGMENTED)
        .children(segments)
}

/// A view or run tab.
pub fn tab(label: impl Into<String>, on: bool, t: &Theme) -> El {
    let mut el = row()
        .center_y()
        .gap(sp(1.5))
        .h(size::TAB)
        .px(sp(2.0))
        .radius(radius::CONTROL)
        .cursor(Cursor::Pointer)
        .child(
            text(label)
                .font(text_style(Type::CONTROL))
                .color(if on { t.text } else { t.dim })
                .truncate()
                .shrink(),
        );
    el = if on {
        el.fill(t.card)
    } else {
        el.hover_fill(t.card)
    };
    el
}

/// A name in mono over a violet rule, with optional leading icon.
pub fn chip(
    glyph: Option<Icon>,
    content: impl Into<String>,
    style: Type,
    c: Color,
    t: &Theme,
) -> El {
    let mut r = row()
        .center_y()
        .gap(sp(1.5))
        .pb(size::LINE)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.accent_text);
    if let Some(g) = glyph {
        r = r.child(icon(g, IconSize::COMPACT, c));
    }
    r.child(mono(content, style, c))
}

/// A short value in mono inside a crisp outline.
pub fn tag(content: impl Into<String>, style: Type, c: Color, t: &Theme) -> El {
    row()
        .center_y()
        .px(sp(1.75))
        .py(sp(0.5))
        .border(1.0, t.border_strong)
        .radius(radius::TAG)
        .child(mono(content, style, c))
}

/// Number of discrete segments in a flat-printed [`bar`].
pub const BARS: usize = 20;

/// A share rendered as 20 discrete bars of `height` pt.
pub fn bar(share: f32, height: f32, fill: Color, track: Color) -> El {
    let share = share.clamp(0.0, 1.0);
    let lit = (share * BARS as f32).round() as usize;
    let lit = if share > 0.0 { lit.max(1) } else { 0 };
    row()
        .w_full()
        .min_w(0.0)
        .h(height)
        .gap(sp(0.75))
        .children((0..BARS).map(|n| {
            el().grow(1.0)
                .min_w(0.0)
                .h_full()
                .radius(radius::BAR)
                .fill(if n < lit { fill } else { track })
        }))
}

/// A card container (`feed_card(false, Hang::Flush, t)`).
pub fn card(t: &Theme) -> El {
    feed_card(false, Hang::Flush, t)
}

/// A padded panel on a task screen (`steps` of padding on card fill + border).
pub fn panel(steps: f32, t: &Theme) -> El {
    col()
        .min_w(0.0)
        .padding(sp(steps))
        .fill(t.card)
        .border(1.0, t.border_strong)
        .radius(radius::LARGE)
}

/// The darker well container holding code or structured output.
pub fn band(t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .gap(sp(2.0))
        .px(sp(3.5))
        .py(sp(3.0))
        .fill(t.well)
        .border(1.0, t.border_strong)
        .radius(radius::BOX)
}

/// A labelled numeric stat.
pub fn stat(lbl: &str, value: impl Into<String>, t: &Theme) -> El {
    col()
        .gap(sp(1.0))
        .child(text(lbl).font(text_style(Type::LABEL)).color(t.dim))
        .child(mono(value, Type::LEAD, t.text))
}

/// A notice banner with icon and text; danger notices use red wash + border.
pub fn notice(
    glyph: Icon,
    content: impl Into<String>,
    tone: Color,
    style: Type,
    t: &Theme,
) -> El {
    let bad = tone == t.red;
    row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(2.5))
        .px(sp(3.5))
        .py(sp(2.5))
        .fill(if bad { t.red_soft } else { t.card })
        .border(1.0, if bad { t.red_border } else { t.border_strong })
        .radius(radius::BOX)
        .child(icon(glyph, IconSize::LARGE, tone))
        .child(
            text(content)
                .font(text_style(style))
                .color(if bad { t.red } else { t.text_soft })
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// Centered empty state message.
pub fn empty(content: impl Into<String>, t: &Theme) -> El {
    row()
        .w_full()
        .justify_center()
        .py(sp(12.0))
        .child(text(content).font(text_style(Type::BODY)).color(t.dim))
}

/// Flat-printed on/off switch.
pub fn switch(on: bool, t: &Theme) -> El {
    let track = row()
        .size(size::SWITCH_W, size::SWITCH_H)
        .center_y()
        .px(sp(0.5))
        .radius(radius::CONTROL)
        .cursor(Cursor::Pointer)
        .role("switch")
        .checked(on);
    let track = if on {
        track
            .fill(t.roles.primary)
            .border(1.0, t.roles.primary)
            .justify_end()
    } else {
        track
            .fill(t.raised)
            .border(1.0, t.border_strong)
            .justify_start()
    };
    track.child(
        el().size(size::SWITCH_THUMB, size::SWITCH_THUMB)
            .radius(radius::KEY)
            .fill(if on { t.roles.on_primary } else { t.dim }),
    )
}

/// Flat-printed checkbox (18 pt, or 20 pt on touch screens).
pub fn checkbox(checked: bool, large: bool, t: &Theme) -> El {
    let side = if large {
        size::CHECKBOX_TOUCH
    } else {
        size::CHECKBOX
    };
    let box_el = row()
        .size(side, side)
        .center()
        .radius(radius::SMALL)
        .cursor(Cursor::Pointer)
        .role("checkbox")
        .checked(checked);
    if checked {
        box_el.fill(t.roles.primary).child(icon(
            Icon::Check,
            if large {
                IconSize::BASE
            } else {
                IconSize::SMALL
            },
            t.roles.on_primary,
        ))
    } else {
        box_el.fill(t.card).border(1.0, t.border_strong)
    }
}

/// Flat-printed left-rule strip in `accent_color` with zero background fill (ADR 0057).
pub fn left_rule_strip(accent_color: Color, body: El, _t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .pl(sp(3.5))
        .border_sides([0.0, 0.0, 0.0, 2.0], accent_color)
        .child(body)
}

/// Quiet zone around a QR code, in modules (ISO/IEC 18004 standard: 4 modules).
pub const QR_QUIET_MODULES: usize = 4;

/// Encodes `data` into a square QR module matrix `(width, dark_modules)`.
/// Returns `None` if `data` exceeds QR capacity.
pub fn qr_matrix(data: &str) -> Option<(usize, Vec<bool>)> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    let width = code.width();
    let dark = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();
    Some((width, dark))
}

/// Renders `data` as a crisp vector QR code using [`qrcode::QrCode`] and Rune [`Shape`].
///
/// Includes a 4-module quiet zone on every side. Total rendered size is
/// `(matrix_width + 8) * module_px` points square. Returns `None` if `data` does not fit
/// a QR code or `module_px` is not positive and finite.
pub fn qr_code(data: &str, module_px: f32, fg: Color, bg: Color) -> Option<El> {
    if !module_px.is_finite() || module_px <= 0.0 {
        return None;
    }
    let (width, dark) = qr_matrix(data)?;
    let total_modules = width + QR_QUIET_MODULES * 2;
    let total_px = total_modules as f32 * module_px;
    let offset = QR_QUIET_MODULES as f32 * module_px;

    let mut shape = Shape::new().rect([0.0, 0.0, total_px, total_px], bg);
    for (idx, is_dark) in dark.into_iter().enumerate() {
        if !is_dark {
            continue;
        }
        let x = offset + (idx % width) as f32 * module_px;
        let y = offset + (idx / width) as f32 * module_px;
        shape = shape.rect([x, y, module_px, module_px], fg);
    }

    Some(
        canvas(shape)
            .size(total_px, total_px)
            .fill(bg)
            .label("QR code"),
    )
}

/// [`qr_code`] on a crisp white plate with rounded corners and border so any camera reads it.
pub fn printed_qr_code(data: &str, module_px: f32, t: &Theme) -> Option<El> {
    Some(
        row()
            .radius(radius::BOX)
            .border(1.0, t.border_strong)
            .clip_rounded(radius::BOX)
            .child(qr_code(data, module_px, Color::BLACK, Color::WHITE)?),
    )
}

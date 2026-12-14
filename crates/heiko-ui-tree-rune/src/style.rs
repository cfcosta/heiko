//! Design token conversions from `heiko_ui_data::theme` into Rune primitives.

use heiko_ui_data::{
    assets::Icon,
    theme::{
        Color as DataColor,
        Face,
        IconSize,
        Palette,
        ToolKind,
        Type,
        Weight,
        radius,
        size,
    },
};
pub use heiko_ui_kit_rune::{
    pieces::tool_kind_icon,
    theme::{color as to_rune_color, sp},
};
use heiko_ui_plugin::tree::{State, StepState, Tone};
use rune::{
    Color,
    El,
    Span,
    col,
    color::srgb_decode,
    el,
    rich,
    row,
    text,
    tok::{Family, TextStyle},
};

/// Converts a `heiko_terminal::Rgb` to Rune's linear sRGB [`Color`].
#[inline]
pub fn rgb_to_rune_color(rgb: heiko_terminal::Rgb) -> Color {
    Color {
        r: srgb_decode(f32::from(rgb.r) / 255.0),
        g: srgb_decode(f32::from(rgb.g) / 255.0),
        b: srgb_decode(f32::from(rgb.b) / 255.0),
        a: 1.0,
    }
}

/// Converts a type token using Rune's default OpenType features for monospace.
#[inline]
pub fn to_text_style(ty: Type) -> TextStyle {
    let weight = ty.weight.unwrap_or(Weight::NORMAL).0;
    let mut style = TextStyle::new(ty.size, weight);
    if ty.face == Face::Mono {
        style = style.mono();
    } else {
        style = style.family(Family::Sans);
    }
    if let Some(lh) = ty.line_height {
        style = style.lh(ty.size * lh);
    }
    style
}

/// The color a tree [`Tone`] writes in, a neutral one in `quiet`.
#[inline]
pub fn tone_color(tone: Tone, quiet: Color, palette: &Palette) -> Color {
    match tone {
        Tone::Neutral => quiet,
        other => to_rune_color(palette.tone(other.into())),
    }
}

/// What a [`State`] is called for assistive labels.
pub fn state_name(state: State) -> &'static str {
    match state {
        State::Working => "working",
        State::Done => "done",
        State::Met => "met",
        State::Stopped => "stopped",
        State::Ask => "ask",
        State::Ready => "ready",
        State::Flagged => "flagged",
        State::Held => "held",
        State::Goal => "goal",
        State::Idle => "idle",
    }
}

/// Compact geometric symbol representing a [`State`] when drawn as a text glyph.
pub fn state_symbol(state: State) -> &'static str {
    match state {
        State::Working => "◐",
        State::Done | State::Idle | State::Met => "✓",
        State::Stopped => "✕",
        State::Ask => "?",
        State::Ready => "↓",
        State::Flagged => "⚑",
        State::Held => "‖",
        State::Goal => "▣",
    }
}

/// The color a [`State`] mark is painted in.
pub fn state_color(state: State, palette: &Palette) -> Color {
    match state {
        State::Working | State::Met => to_rune_color(palette.roles.live),
        State::Done | State::Idle => to_rune_color(palette.dim),
        State::Stopped | State::Flagged => to_rune_color(palette.red),
        State::Ask | State::Ready | State::Held | State::Goal => {
            to_rune_color(palette.roles.waiting)
        }
    }
}

/// Draws a status mark for `state`.
pub fn status_mark(state: State, palette: &Palette) -> El {
    let color = state_color(state, palette);
    if state == State::Working {
        return heiko_ui_kit_rune::pieces::working_spinner(
            IconSize::BASE.0,
            color,
        );
    }
    el().size(IconSize::BASE.0, IconSize::BASE.0)
        .center()
        .child(
            text(state_symbol(state))
                .font(to_text_style(Type::GLYPH))
                .color(color),
        )
}

/// Compact glyph for a named [`Icon`].
pub fn icon_symbol(icon: Icon) -> &'static str {
    match icon {
        Icon::Check => "✓",
        Icon::Spinner => "◐",
        Icon::Blocked | Icon::Close | Icon::Failed => "✕",
        Icon::Warning => "!",
        Icon::Plug => "⚡",
        Icon::Chevron => "›",
        Icon::Back => "‹",
        Icon::Down => "⌄",
        Icon::Up => "⌃",
        Icon::Plus => "+",
        Icon::Stop => "■",
        Icon::Pause => "‖",
        Icon::Question => "?",
        Icon::Arrow => "→",
        Icon::External => "↗",
        Icon::Land | Icon::Landable => "↓",
        Icon::Push => "↑",
        Icon::Search => "⌕",
        Icon::Settings => "⚙",
        Icon::Terminal => ">_",
        Icon::Goal | Icon::Target => "▣",
        Icon::Shield => "⛨",
        Icon::Spark => "✦",
        Icon::Clock => "◷",
        Icon::Note | Icon::Memory => "▤",
        Icon::File | Icon::Text => "▭",
        Icon::Folder => "▣",
        Icon::Branch | Icon::Fork | Icon::Merge => "⎇",
        Icon::Info => "i",
        _ => "•",
    }
}

/// Draws a named icon glyph in `color`.
pub fn icon_el(icon: Icon, size_px: f32, color: Color) -> El {
    if icon == Icon::Spinner {
        return heiko_ui_kit_rune::pieces::working_spinner(size_px, color);
    }
    el().size(size_px, size_px).center().child(
        text(icon_symbol(icon))
            .font(to_text_style(Type::GLYPH))
            .color(color),
    )
}

/// Draws a step's leading icon (ADR 0060).
pub fn step_mark(
    kind: Option<ToolKind>,
    icon_name: Option<&str>,
    state: StepState,
    palette: &Palette,
) -> El {
    match state {
        StepState::Done => {
            let glyph = icon_name
                .and_then(Icon::named)
                .unwrap_or_else(|| tool_kind_icon(kind));
            icon_el(glyph, IconSize::BASE.0, to_rune_color(palette.dim))
        }
        StepState::Running => status_mark(State::Working, palette),
        StepState::Failed => status_mark(State::Stopped, palette),
        StepState::Waits => status_mark(State::Ask, palette),
        StepState::Stopped => {
            icon_el(Icon::Stop, IconSize::BASE.0, to_rune_color(palette.dim))
        }
    }
}

/// Draws a red error line for invalid pieces or missing icons.
pub fn error_line(message: impl Into<String>, palette: &Palette) -> El {
    el().w_full()
        .min_w(0.0)
        .px(sp(2.0))
        .py(sp(1.0))
        .fill(to_rune_color(palette.red_soft))
        .border(1.0, to_rune_color(palette.red_border))
        .radius(radius::SMALL)
        .child(text_wrapped(
            message,
            Type::PATH,
            to_rune_color(palette.red),
        ))
}

pub(crate) fn full_col() -> El {
    col().w_full().min_w(0.0)
}

pub(crate) fn full_row() -> El {
    row().w_full().min_w(0.0)
}

pub(crate) fn text_styled(
    content: impl Into<String>,
    ty: Type,
    color: Color,
) -> El {
    text(content).font(to_text_style(ty)).color(color)
}

pub(crate) fn text_wrapped(
    content: impl Into<String>,
    ty: Type,
    color: Color,
) -> El {
    text_styled(content, ty, color).wrap_anywhere().shrink()
}

pub(crate) fn text_truncated(
    content: impl Into<String>,
    ty: Type,
    color: Color,
) -> El {
    text_styled(content, ty, color).truncate().shrink()
}

pub(crate) fn rich_or_text(
    content: impl Into<String>,
    spans: Vec<Span>,
    ty: Type,
    color: Color,
) -> El {
    let base = if spans.is_empty() {
        text(content)
    } else {
        rich(content, spans)
    };
    base.font(to_text_style(ty)).color(color)
}

pub(crate) fn bottom_rule(element: El, color: DataColor) -> El {
    element.border_sides([0.0, 0.0, size::LINE, 0.0], to_rune_color(color))
}

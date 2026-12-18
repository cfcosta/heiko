//! Design token conversions from `heiko_ui_data::theme` into Rune primitives.

use heiko_ui_data::theme::{
    Color as DataColor,
    Face,
    Palette,
    Type,
    Weight,
    size,
};
pub use heiko_ui_kit_rune::theme::{color as to_rune_color, sp};
use heiko_ui_plugin::tree::{State, Tone};
use rune::{
    Color,
    El,
    Span,
    col,
    rich,
    row,
    text,
    tok::{Family, TextStyle},
};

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
        State::Working | State::Met | State::Ready => {
            to_rune_color(palette.roles.live)
        }
        State::Done | State::Idle => to_rune_color(palette.dim),
        State::Stopped | State::Flagged => to_rune_color(palette.red),
        State::Ask | State::Held | State::Goal => {
            to_rune_color(palette.roles.waiting)
        }
    }
}

pub(crate) fn title_type(compact: bool) -> Type {
    let size = if compact {
        Type::PHONE_TITLE.size
    } else {
        24.0
    };
    Type::PAGE_TITLE.sized(size)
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

pub(crate) fn text_styled_weighted(
    content: impl Into<String>,
    ty: Type,
    weight: Weight,
    color: Color,
) -> El {
    let mut style = to_text_style(ty);
    style.weight = weight.0;
    text(content).font(style).color(color)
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

//! Design token conversions from `heiko_ui_data::theme` into Rune primitives.

use heiko_ui_data::{
    assets::Icon,
    theme::{
        Color as DataColor,
        Face,
        IconSize,
        Palette,
        REM,
        ToolKind,
        Type,
        Weight,
        sp_rems,
    },
};
use heiko_ui_plugin::tree::{State, StepState, Tone};
use rune::{
    Color,
    El,
    color::srgb_decode,
    el,
    text,
    tok::{Family, TextStyle},
};

/// Spacing step in logical points (at the boards' 16 px rem).
#[inline]
pub fn sp(steps: f32) -> f32 {
    sp_rems(steps) * REM
}

/// Converts a `heiko_ui_data::theme::Color` (`0xRRGGBBAA` in sRGB) to Rune's linear sRGB [`Color`].
#[inline]
pub fn to_rune_color(c: DataColor) -> Color {
    Color {
        r: srgb_decode(f32::from(c.red()) / 255.0),
        g: srgb_decode(f32::from(c.green()) / 255.0),
        b: srgb_decode(f32::from(c.blue()) / 255.0),
        a: f32::from(c.alpha()) / 255.0,
    }
}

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

/// Converts a `heiko_ui_data::theme::Type` into a Rune [`TextStyle`].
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

/// Default icon for a [`ToolKind`].
pub fn tool_kind_icon(kind: Option<ToolKind>) -> Icon {
    match kind {
        Some(ToolKind::Look) => Icon::File,
        Some(ToolKind::Search) => Icon::Search,
        Some(ToolKind::Change) => Icon::Pencil,
        Some(ToolKind::Run) => Icon::Terminal,
        Some(ToolKind::Reach) => Icon::External,
        Some(ToolKind::People) => Icon::Chat,
        None => Icon::Spark,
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
        .radius(heiko_ui_data::theme::radius::SMALL)
        .child(
            text(message)
                .font(to_text_style(Type::PATH))
                .color(to_rune_color(palette.red))
                .wrap_anywhere()
                .shrink(),
        )
}

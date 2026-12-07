//! Heiko's flat-printed design language (ADR 0057 / ADR 0075) for Rune.
//!
//! Converts the toolkit-agnostic tokens in [`heiko_ui_data::theme`] into
//! Rune [`Color`], [`TextStyle`], point spacing, shadows, and a configured
//! [`rune_kit::Kit`].
//!
//! Hard rules from ADR 0057 / ADR 0075:
//! - Blue-black grounds, crisp thin borders, flat surfaces.
//! - No amber/orange/yellow background fills (yellow is text-only).
//! - Agents are purple; primary actions are blue/violet (`Palette::HEIKO.accent`).

use heiko_ui_data::theme as data;
pub use heiko_ui_data::theme::{
    Accent,
    Face,
    IconSize,
    MONO,
    NARROW_MAX_PX,
    PHONE_MAX_PX,
    REM,
    SANS,
    Tone,
    ToolKind,
    Type,
    UNIT,
    Weight,
    control,
    radius,
    size,
    sp_rems,
    weight,
};
use rune::{Color, Family, Shadow, TextStyle, color::srgb_decode};

/// Converts a [`data::Color`] (`0xRRGGBBAA` sRGB) to Rune's linear sRGB [`Color`].
pub fn color(c: data::Color) -> Color {
    let ch = |byte: u8| srgb_decode(f32::from(byte) / 255.0);
    Color {
        r: ch(c.red()),
        g: ch(c.green()),
        b: ch(c.blue()),
        a: f32::from(c.alpha()) / 255.0,
    }
}

/// Converts a 24-bit [`heiko_terminal::Rgb`] to an opaque Rune [`Color`].
pub fn rgb(c: heiko_terminal::Rgb) -> Color {
    let ch = |byte: u8| srgb_decode(f32::from(byte) / 255.0);
    Color {
        r: ch(c.r),
        g: ch(c.g),
        b: ch(c.b),
        a: 1.0,
    }
}

/// `steps` steps of spacing ([`UNIT`]), in logical points (`sp_rems(steps) * 16.0`).
/// `sp(2.0)` is 8.0 pt.
pub const fn sp(steps: f32) -> f32 {
    data::sp_rems(steps) * REM
}

/// Converts a [`Type`] token to a Rune [`TextStyle`].
///
/// Monospace text disables ligatures (`'liga' 0, 'calt' 0`) so operators like
/// `->` and `::` remain literal characters.
pub fn text_style(style: Type) -> TextStyle {
    let weight = style.weight.map_or(Weight::NORMAL.0, |w| w.0);
    let mut ts = TextStyle::new(style.size, weight);
    if let Some(lh) = style.line_height {
        ts = ts.lh(style.size * lh);
    }
    match style.face {
        Face::Inherited => ts.family(Family::Sans),
        Face::Mono => ts.family(Family::Mono).features("'liga' 0, 'calt' 0"),
    }
}

/// Converts a [`Type`] token to a Rune [`TextStyle`] with an explicit [`Weight`].
pub fn text_style_weighted(style: Type, w: Weight) -> TextStyle {
    TextStyle {
        weight: w.0,
        ..text_style(style)
    }
}

/// Monospace [`TextStyle`] with ligatures disabled.
pub const fn mono_style(size: f32, w: Weight) -> TextStyle {
    TextStyle::new(size, w.0)
        .family(Family::Mono)
        .features("'liga' 0, 'calt' 0")
}

/// One color per role ([`data::RoleColors`]), in Rune [`Color`].
pub type Roles = data::RoleColors<Color>;

/// Syntax highlight colors ([`data::SyntaxColors`]), in Rune [`Color`].
pub type SyntaxLook = data::SyntaxColors<Color>;

/// Terminal appearance inside a command card, in Rune colors.
#[derive(Debug, Clone)]
pub struct TermLook {
    /// The colors programs pick, and the screen's ground and text.
    pub palette: heiko_terminal::Palette,
    /// Around the screen.
    pub border: Color,
    /// Under the strip on top of the screen.
    pub divider: Color,
    /// The strip's text.
    pub label: Color,
    /// Behind the selected tab of the strip.
    pub tab: Color,
    /// The text the terminal is set in.
    pub text: Type,
    /// A row's height, as a multiple of the text size.
    pub leading: f32,
    /// Rows a closed screen shows at most.
    pub rows: usize,
}

const fn term_rgb(c: data::Color) -> heiko_terminal::Rgb {
    heiko_terminal::Rgb {
        r: c.red(),
        g: c.green(),
        b: c.blue(),
    }
}

impl TermLook {
    pub fn from_data(look: &data::TermLook) -> Self {
        Self {
            palette: heiko_terminal::Palette {
                ansi: look.ansi.map(term_rgb),
                foreground: term_rgb(look.foreground),
                background: term_rgb(look.background),
                cursor: term_rgb(look.cursor),
                selection: term_rgb(look.selection),
                scrollbar: term_rgb(look.scrollbar),
            },
            border: color(look.border),
            divider: color(look.divider),
            label: color(look.label),
            tab: color(look.tab),
            text: look.text,
            leading: look.leading,
            rows: look.rows,
        }
    }

    /// Cell height in logical points (`text.size * leading`).
    pub fn cell_height(&self) -> f32 {
        self.text.size * self.leading
    }

    /// Approximate monospace cell width in logical points for JetBrains Mono (~0.6em).
    pub fn cell_width(&self) -> f32 {
        (self.text.size * 0.6).max(1.0)
    }
}

/// The interface's colors: [`Theme::heiko`].
#[derive(Debug, Clone)]
pub struct Theme {
    pub bg: Color,
    pub panel: Color,
    pub card: Color,
    pub well: Color,
    pub raised: Color,
    pub selected: Color,
    pub border: Color,
    pub border_strong: Color,
    pub rule: Color,
    pub hairline: Color,
    pub offset: Color,
    pub text: Color,
    pub bright: Color,
    pub text_soft: Color,
    pub muted: Color,
    pub dim: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub accent_soft: Color,
    pub accent_border: Color,
    pub blue: Color,
    pub blue_soft: Color,
    pub blue_border: Color,
    pub green: Color,
    pub green_soft: Color,
    pub red: Color,
    pub red_soft: Color,
    pub red_border: Color,
    pub added_text: Color,
    pub removed_text: Color,
    pub scrim: Color,
    pub backdrop: Color,
    pub border_soft: Color,
    pub slate: Color,
    pub bar_idle: Color,
    pub change: Color,
    pub info_surface: Color,
    pub info_panel: Color,
    pub danger_surface: Color,
    pub danger_edge: Color,
    pub match_wash: Color,
    pub added_wash: Color,
    pub removed_wash: Color,
    pub key_on_primary: Color,
    pub primary_hover: Color,
    pub shadow: Color,
    pub marks: [Color; 6],
    pub term: TermLook,
    pub syntax: SyntaxLook,
    pub roles: Roles,
}

impl Theme {
    /// Heiko's flat-printed dark theme (ADR 0075).
    pub fn heiko() -> Self {
        Self::from_palette(&data::Palette::HEIKO)
    }

    /// Builds a Rune [`Theme`] from any [`data::Palette`].
    pub fn from_palette(p: &data::Palette) -> Self {
        Self {
            bg: color(p.bg),
            panel: color(p.panel),
            card: color(p.card),
            well: color(p.well),
            raised: color(p.raised),
            selected: color(p.selected),
            border: color(p.border),
            border_strong: color(p.border_strong),
            rule: color(p.rule),
            hairline: color(p.hairline),
            offset: color(p.offset),
            text: color(p.text),
            bright: color(p.bright),
            text_soft: color(p.text_soft),
            muted: color(p.muted),
            dim: color(p.dim),
            accent: color(p.accent),
            accent_text: color(p.accent_text),
            accent_soft: color(p.accent_soft),
            accent_border: color(p.accent_border),
            blue: color(p.blue),
            blue_soft: color(p.blue_soft),
            blue_border: color(p.blue_border),
            green: color(p.green),
            green_soft: color(p.green_soft),
            red: color(p.red),
            red_soft: color(p.red_soft),
            red_border: color(p.red_border),
            added_text: color(p.added_text),
            removed_text: color(p.removed_text),
            scrim: color(p.scrim),
            backdrop: color(p.backdrop),
            border_soft: color(p.border_soft),
            slate: color(p.slate),
            bar_idle: color(p.bar_idle),
            change: color(p.change),
            info_surface: color(p.info_surface),
            info_panel: color(p.info_panel),
            danger_surface: color(p.danger_surface),
            danger_edge: color(p.danger_edge),
            match_wash: color(p.match_wash),
            added_wash: color(p.added_wash),
            removed_wash: color(p.removed_wash),
            key_on_primary: color(p.key_on_primary),
            primary_hover: color(p.primary_hover),
            shadow: color(p.shadow),
            marks: p.marks.map(color),
            term: TermLook::from_data(&p.term),
            syntax: p.syntax.map(color),
            roles: p.roles.map(color),
        }
    }

    /// Deterministic repository mark color by name.
    pub fn mark(&self, name: &str) -> Color {
        self.marks[data::mark_slot(name, self.marks.len())]
    }

    /// Text color for a semantic [`Tone`].
    pub fn tone(&self, tone: Tone) -> Color {
        match tone {
            Tone::Info | Tone::Warn => self.accent_text,
            Tone::Danger => self.red,
            Tone::Good => self.green,
            Tone::Quiet => self.muted,
        }
    }
}

/// Soft shadow under a floating menu or dialog.
pub fn shadow_menu(t: &Theme) -> Shadow {
    Shadow {
        y: 16.0,
        blur: 40.0,
        color: t.shadow,
        ..Shadow::default()
    }
}

/// Crisp 1 pt inset ring in `c`.
pub fn shadow_ring(c: Color) -> Shadow {
    Shadow {
        spread: 1.0,
        color: c,
        inset: true,
        ..Shadow::default()
    }
}

/// Builds a [`rune_kit::Kit`] configured with Heiko's flat-printed dark palette
/// (no amber/orange/yellow fills; purple agents; violet primary actions; crisp borders).
pub fn heiko_kit() -> rune_kit::Kit {
    kit_from_theme(&Theme::heiko())
}

/// Builds a [`rune_kit::Kit`] from a [`Theme`].
pub fn kit_from_theme(t: &Theme) -> rune_kit::Kit {
    let mut kit = rune_kit::Kit::neutral(true);
    let ring = |c: Color| Shadow {
        spread: 1.0,
        color: c,
        inset: true,
        ..Shadow::default()
    };

    kit.dark = true;
    kit.c = rune_kit::Palette {
        page: t.panel,
        bg_base: t.card,
        bg_deep: t.well,
        layer_01: t.bg,
        layer_02: t.card,
        layer_03: t.raised,
        layer_04: t.border_strong,
        bg_inverse: t.text,
        bg_contrast: t.accent,
        bg_button_neutral: t.card,
        bg_icon_button_contrast: t.accent,
        bg_accent: t.accent,
        submit_highlight: Color::TRANSPARENT,
        submit_hover: t.primary_hover.alpha(0.35),
        submit_fg: t.roles.on_primary,
        submit_icon: t.roles.on_primary,

        text_base: t.text,
        text_muted: t.text_soft,
        text_faint: t.dim,
        text_inverse: t.bg,
        text_contrast: t.roles.on_primary,
        text_accent: t.accent_text,

        icon_base: t.text,
        icon_muted: t.text_soft,
        icon_faint: t.dim,
        icon_inverse: t.bg,
        icon_contrast: t.roles.on_primary,
        icon_accent: t.accent_text,

        border_muted: t.border,
        border_base: t.border,
        border_strong: t.border_strong,
        border_focus: t.accent_text,

        hover: t.raised.alpha(0.6),
        pressed: t.raised,
        contrast_hover: t.primary_hover.alpha(0.35),
        contrast_pressed: t.primary_hover.alpha(0.55),
        scrim: t.scrim,
        depth_top: Color::TRANSPARENT,
        depth_bottom: Color::TRANSPARENT,
        white: Color::WHITE,
        black: Color::BLACK,
        knob: t.dim,
        knob_on: t.roles.on_primary,

        success: rune_kit::StateColors {
            bg: t.green_soft,
            fg: t.green,
            border: t.border_strong,
            icon: t.green,
        },
        // Hard rule: no amber/orange/yellow fills — warning uses neutral card/violet wash.
        warning: rune_kit::StateColors {
            bg: t.blue_soft,
            fg: t.accent_text,
            border: t.accent_border,
            icon: t.accent_text,
        },
        danger: rune_kit::StateColors {
            bg: t.red_soft,
            fg: t.red,
            border: t.red_border,
            icon: t.red,
        },
        info: rune_kit::StateColors {
            bg: t.info_surface,
            fg: t.accent_text,
            border: t.border_strong,
            icon: t.roles.code,
        },

        surface_base: t.bg,
        surface_weak: t.well,
        surface_hover: t.raised,
        surface_raised: t.raised,
        surface_raised_base: t.card,
        surface_raised_hover: t.raised,
        surface_float: t.raised,
        surface_disabled: t.bg,
        border_weak: t.border,
        border_hover: t.border_strong,
        border_active: t.accent_text,
        border_disabled: t.border,
        text_strong: t.bright,
        text_weak: t.muted,
        text_invert_strong: t.roles.on_primary,
        icon_weaker: t.dim,
        std_border: t.border_strong,
        std_icon: t.text_soft,
        std_icon_invert: t.roles.on_primary,
        std_icon_strong: t.text,
        std_text: t.text,
    };

    let mut elev = rune_kit::Elevation::default();
    elev.raised = vec![ring(t.border_strong)];
    elev.floating = vec![shadow_menu(t), ring(t.border_strong)];
    elev.overlay = vec![shadow_menu(t), ring(t.border_strong)];
    elev.button_neutral = vec![ring(t.border_strong)];
    elev.elements = vec![ring(t.border)];
    elev.md = vec![shadow_menu(t)];
    kit.elevation = elev.with_input(vec![ring(t.border_strong)]);

    kit.ty = rune_kit::Type {
        ui: text_style(Type::BASE),
        ui_medium: text_style(Type::CONTROL),
        ui_compact: text_style(Type::SMALL),
        small: text_style(Type::CAPTION),
        small_medium: text_style(Type::LABEL),
        body: text_style(Type::BODY),
        body_medium: text_style(Type::ENTRY),
        text_small: text_style(Type::SMALL),
        text_small_medium: text_style(Type::CONTROL),
        text_xsmall: text_style(Type::CAPTION),
        text_xsmall_medium: text_style(Type::LABEL),
        mono: text_style(Type::CODE),
    };

    kit.radius = rune_kit::Radius {
        xs: radius::SMALL,
        sm: radius::TAG,
        md: radius::CONTROL,
        lg: radius::BOX,
        xl: radius::LARGE,
    };

    kit.roles.link = Some(t.roles.link);
    kit.roles.code = Some(t.roles.code);
    kit
}

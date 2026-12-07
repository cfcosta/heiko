//! The design language as GPUI takes it: every color, type size,
//! radius, spacing step and control size the interface uses. Screens
//! and components take their values from here and never write their
//! own. The values themselves are plain data in
//! [`heiko_ui_data::theme`], which other renderers read too, so
//! changing the look is a change to that file.
//!
//! - Colors are fields of [`Theme`], read from the app's global.
//! - Type is a [`Type`]: size, weight, line height and face, set with
//!   [`Design::typeset`].
//! - Spacing is counted in steps of [`UNIT`] with [`sp`]: `sp(2.)` is two
//!   steps. Changing the unit makes the whole interface denser or looser.
//! - Corners come from [`radius`], icons from [`IconSize`], and the
//!   heights of buttons and fields from [`control`].
//!
//! The look is calm and dense (ADR 0075): a blue-black ground, one
//! rounded panel that holds the content, thin borders, and color kept
//! for meaning. Violet is an action or something that waits on the
//! person, lime is running or ready, pink is refused or stopped, and
//! cyan is what a tool wrote.

use gpui::{
    App,
    FontWeight,
    Global,
    Hsla,
    Pixels,
    Rems,
    Styled,
    px,
    relative,
    rems,
};
use heiko_ui_data::theme as data;
pub use heiko_ui_data::theme::{
    Accent,
    Face,
    IconSize,
    MONO,
    REM,
    SANS,
    Tone,
    ToolKind,
    Type,
    UNIT,
};

/// The code face, as a run of text takes it: with no ligatures, so `->`
/// and `::` stay the characters a tool wrote.
pub fn mono_font() -> gpui::Font {
    gpui::Font {
        features: gpui::FontFeatures::disable_ligatures(),
        ..gpui::font(MONO)
    }
}

/// Below this width the window gets the one-column phone layout.
pub const PHONE_MAX: Pixels = px(data::PHONE_MAX_PX);
/// Below this width the desktop layout drops the inspector.
pub const NARROW_MAX: Pixels = px(data::NARROW_MAX_PX);

/// The interface's colors: [`Theme::heiko`].
#[derive(Debug, Clone)]
pub struct Theme {
    /// The content panel's ground, behind the chat and every screen.
    pub bg: Hsla,
    /// The window's own ground: the sidebar, and around the panel.
    pub panel: Hsla,
    /// Cards, the composer, a selected row.
    pub card: Hsla,
    /// Behind code inside a card, darker than the card.
    pub well: Hsla,
    pub raised: Hsla,
    pub selected: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    /// The heavy rule under a section's title.
    pub rule: Hsla,
    /// The thin rule between rows, and the offset behind a stamp.
    pub hairline: Hsla,
    /// The hard offset printed behind the primary action and a selected
    /// option.
    pub offset: Hsla,
    pub text: Hsla,
    /// Titles in the display face, big figures and the wordmark.
    pub bright: Hsla,
    pub text_soft: Hsla,
    pub muted: Hsla,
    pub dim: Hsla,
    pub accent: Hsla,
    /// The accent as text and small marks, light enough to read on the
    /// ground.
    pub accent_text: Hsla,
    pub accent_soft: Hsla,
    pub accent_border: Hsla,
    pub blue: Hsla,
    pub blue_soft: Hsla,
    pub blue_border: Hsla,
    pub green: Hsla,
    pub green_soft: Hsla,
    pub red: Hsla,
    pub red_soft: Hsla,
    pub red_border: Hsla,
    pub added_text: Hsla,
    pub removed_text: Hsla,
    pub scrim: Hsla,
    /// Around the app when it is drawn in a frame (phone preview, fixed
    /// size).
    pub backdrop: Hsla,
    /// A quiet border, softer than [`Self::border`] on raised surfaces.
    pub border_soft: Hsla,
    /// A neutral blue-grey for secondary series in charts.
    pub slate: Hsla,
    /// Bars in a chart that were not picked.
    pub bar_idle: Hsla,
    /// Change ids, in the magenta jj writes them in.
    pub change: Hsla,
    /// Behind a plugin's badge and other small info marks.
    pub info_surface: Hsla,
    /// Behind an informational panel, such as the run plan.
    pub info_panel: Hsla,
    /// Behind and around the body of a blocked call.
    pub danger_surface: Hsla,
    pub danger_edge: Hsla,
    /// Behind what a search matched, inside its line.
    pub match_wash: Hsla,
    /// Behind an added line of a diff.
    pub added_wash: Hsla,
    /// Behind a removed line of a diff.
    pub removed_wash: Hsla,
    /// Around a key hint that sits on the primary action.
    pub key_on_primary: Hsla,
    /// The primary action's fill under the pointer.
    pub primary_hover: Hsla,
    /// The soft shadow under a menu.
    pub shadow: Hsla,
    /// The colors a repository's mark can take.
    pub marks: [Hsla; 6],
    /// A command's terminal, drawn inside its card.
    pub term: TermLook,
    /// How code is colored, by what each part of it is.
    pub syntax: SyntaxLook,
    /// The colors things take by what they are: a running run, a cost,
    /// a tool. A palette's own hues, spread over the interface.
    pub roles: Roles,
}

/// One color per role, so a palette shows all its hues instead of one
/// accent everywhere ([`data::RoleColors`]).
pub type Roles = data::RoleColors<Hsla>;

/// How code is colored (`syntax`): one color per kind of part
/// ([`data::SyntaxColors`]).
pub type SyntaxLook = data::SyntaxColors<Hsla>;

/// How a `bash` card's terminal looks: a darker ground of its own, and
/// the programs' own colors from a Ghostty-like palette, not remapped to
/// the theme's.
#[derive(Debug, Clone)]
pub struct TermLook {
    /// The colors programs pick, and the screen's ground and text.
    pub palette: heiko_terminal::Palette,
    /// Around the screen.
    pub border: Hsla,
    /// Under the strip on top of the screen.
    pub divider: Hsla,
    /// The strip's text.
    pub label: Hsla,
    /// Behind the selected tab of the strip.
    pub tab: Hsla,
    /// The text the terminal is set in.
    pub text: Type,
    /// A row's height, in the text's sizes.
    pub leading: f32,
    /// Rows a closed screen shows at most.
    pub rows: usize,
}

const fn term_rgb(color: data::Color) -> heiko_terminal::Rgb {
    heiko_terminal::Rgb {
        r: color.red(),
        g: color.green(),
        b: color.blue(),
    }
}

impl TermLook {
    fn from_data(look: &data::TermLook) -> Self {
        Self {
            palette: heiko_terminal::Palette {
                ansi: look.ansi.map(term_rgb),
                foreground: term_rgb(look.foreground),
                background: term_rgb(look.background),
                cursor: term_rgb(look.cursor),
                selection: term_rgb(look.selection),
                scrollbar: term_rgb(look.scrollbar),
            },
            border: hsla(look.border),
            divider: hsla(look.divider),
            label: hsla(look.label),
            tab: hsla(look.tab),
            text: look.text,
            leading: look.leading,
            rows: look.rows,
        }
    }
}

/// A palette's color as GPUI paints it.
pub fn hsla(color: data::Color) -> Hsla {
    gpui::rgba(color.hex()).into()
}

impl Theme {
    /// heiko's own look (ADR 0075): blue-black grounds, violet for
    /// actions, lime for running, pink for refused, cyan for tools.
    pub fn heiko() -> Self {
        Self::from_palette(&data::Palette::HEIKO)
    }

    /// The theme that paints `p`'s colors.
    pub fn from_palette(p: &data::Palette) -> Self {
        Self {
            bg: hsla(p.bg),
            panel: hsla(p.panel),
            card: hsla(p.card),
            well: hsla(p.well),
            raised: hsla(p.raised),
            selected: hsla(p.selected),
            border: hsla(p.border),
            border_strong: hsla(p.border_strong),
            rule: hsla(p.rule),
            hairline: hsla(p.hairline),
            offset: hsla(p.offset),
            text: hsla(p.text),
            bright: hsla(p.bright),
            text_soft: hsla(p.text_soft),
            muted: hsla(p.muted),
            dim: hsla(p.dim),
            accent: hsla(p.accent),
            accent_text: hsla(p.accent_text),
            accent_soft: hsla(p.accent_soft),
            accent_border: hsla(p.accent_border),
            blue: hsla(p.blue),
            blue_soft: hsla(p.blue_soft),
            blue_border: hsla(p.blue_border),
            green: hsla(p.green),
            green_soft: hsla(p.green_soft),
            red: hsla(p.red),
            red_soft: hsla(p.red_soft),
            red_border: hsla(p.red_border),
            added_text: hsla(p.added_text),
            removed_text: hsla(p.removed_text),
            scrim: hsla(p.scrim),
            backdrop: hsla(p.backdrop),
            border_soft: hsla(p.border_soft),
            slate: hsla(p.slate),
            bar_idle: hsla(p.bar_idle),
            change: hsla(p.change),
            info_surface: hsla(p.info_surface),
            info_panel: hsla(p.info_panel),
            danger_surface: hsla(p.danger_surface),
            danger_edge: hsla(p.danger_edge),
            match_wash: hsla(p.match_wash),
            added_wash: hsla(p.added_wash),
            removed_wash: hsla(p.removed_wash),
            key_on_primary: hsla(p.key_on_primary),
            primary_hover: hsla(p.primary_hover),
            shadow: hsla(p.shadow),
            marks: p.marks.map(hsla),
            term: TermLook::from_data(&p.term),
            syntax: p.syntax.map(hsla),
            roles: p.roles.map(hsla),
        }
    }

    /// A repository's mark color, by its name, so it keeps its color
    /// whatever else is listed.
    pub fn mark(&self, name: &str) -> Hsla {
        self.marks[data::mark_slot(name, self.marks.len())]
    }

    /// The color a tone is written in.
    pub fn tone(&self, tone: Tone) -> Hsla {
        match tone {
            Tone::Info => self.accent_text,
            Tone::Warn => self.accent_text,
            Tone::Danger => self.red,
            Tone::Good => self.green,
            Tone::Quiet => self.muted,
        }
    }
}

/// The bands that stand for a phone's own bars, above and below the
/// app: black, whatever the theme.
pub fn system_bar() -> Hsla {
    gpui::black()
}

impl Global for Theme {}

/// The app's theme. [`crate::init`] sets it.
pub fn theme(cx: &App) -> &Theme {
    cx.global::<Theme>()
}

/// `steps` steps of spacing ([`UNIT`]): `sp(2.)` is half a rem, 8 px at
/// the default rem size. Spacing is in rems, so it grows with the zoom.
pub const fn sp(steps: f32) -> Rems {
    rems(data::sp_rems(steps))
}

/// A weight as GPUI sets it.
pub const fn font_weight(weight: data::Weight) -> FontWeight {
    FontWeight(weight.0)
}

/// Font weights, by what they are for ([`data::weight`]).
pub mod weight {
    use gpui::FontWeight;
    use heiko_ui_data::theme::weight as data;

    use super::font_weight;

    /// Text that sits inside something heavier and should not be.
    pub const REGULAR: FontWeight = font_weight(data::REGULAR);
    /// Names and labels that should stand out a little: the current
    /// crumb, a row's title.
    pub const EMPHASIS: FontWeight = font_weight(data::EMPHASIS);
    /// Titles, headings and primary buttons.
    pub const STRONG: FontWeight = font_weight(data::STRONG);
}

/// A length in px of the boards as rems, which grow with the zoom.
const fn of(px: f32) -> Rems {
    rems(px / REM)
}

/// Corner radii ([`data::radius`]), in rems.
pub mod radius {
    use gpui::Rems;
    use heiko_ui_data::theme::radius as px;

    use super::of;

    pub const BAR: Rems = of(px::BAR);
    pub const SMALL: Rems = of(px::SMALL);
    pub const TAG: Rems = of(px::TAG);
    pub const CONTROL: Rems = of(px::CONTROL);
    pub const BOX: Rems = of(px::BOX);
    pub const LARGE: Rems = of(px::LARGE);
    pub const CARD: Rems = of(px::CARD);
    pub const TILE: Rems = of(px::TILE);
    pub const BUBBLE: Rems = of(px::BUBBLE);
    pub const SHEET: Rems = of(px::SHEET);
    pub const DEVICE: Rems = of(px::DEVICE);
    pub const SELECTED: Rems = of(px::SELECTED);
    pub const BRAND_BAR: Rems = of(px::BRAND_BAR);
    pub const DOT: Rems = of(px::DOT);
    pub const KEY: Rems = of(px::KEY);
    pub const SEGMENTED: Rems = of(px::SEGMENTED);
    pub const FULL: Rems = of(px::FULL);
}

/// The heights of controls ([`data::control`]), in rems.
pub mod control {
    use gpui::Rems;
    use heiko_ui_data::theme::control as px;

    use super::of;

    /// Buttons in headers and lists.
    pub const SMALL: Rems = of(px::SMALL);
    /// Rows you can tap, and small fields.
    pub const MEDIUM: Rems = of(px::MEDIUM);
    /// Big buttons and fields; the smallest touch target on a phone.
    pub const LARGE: Rems = of(px::LARGE);
}

/// The fixed sizes of the pieces ([`data::size`]), in rems.
pub mod size {
    use gpui::Rems;
    use heiko_ui_data::theme::size as px;

    use super::of;

    /// Nothing: a child that may shrink to no width.
    pub const NONE: Rems = of(px::NONE);
    /// A border, a rule, the feed's line.
    pub const LINE: Rems = of(px::LINE);
    /// The sidebar's width.
    pub const SIDEBAR: Rems = of(px::SIDEBAR);
    /// The project switcher's menu.
    pub const MENU: Rems = of(px::MENU);
    /// The brand's row and the switcher's row.
    pub const BRAND_ROW: Rems = of(px::BRAND_ROW);
    /// The brand's mark.
    pub const BRAND_MARK: Rems = of(px::BRAND_MARK);
    pub const BRAND_BAR_W: Rems = of(px::BRAND_BAR_W);
    pub const BRAND_BAR_H: Rems = of(px::BRAND_BAR_H);
    /// A project's square.
    pub const SQUARE: Rems = of(px::SQUARE);
    /// A small rounded square holding a step's number.
    pub const STEP: Rems = of(px::STEP);
    /// The person's avatar.
    pub const AVATAR: Rems = of(px::AVATAR);
    /// Its push down, so it sits on a message's first line.
    pub const AVATAR_DROP: Rems = of(px::AVATAR_DROP);
    /// Who made an issue.
    pub const MAKER: Rems = of(px::MAKER);
    /// The dot of something that waits.
    pub const DOT: Rems = of(px::DOT);
    /// An icon button, and one on a phone.
    pub const ICON_BUTTON: Rems = of(px::ICON_BUTTON);
    pub const ICON_BUTTON_TOUCH: Rems = of(px::ICON_BUTTON_TOUCH);
    /// A sidebar row, and one in a menu.
    pub const ROW: Rems = of(px::ROW);
    pub const MENU_ROW: Rems = of(px::MENU_ROW);
    /// Buttons: small, base, medium, and a phone's answer.
    pub const BUTTON_SMALL: Rems = of(px::BUTTON_SMALL);
    pub const BUTTON: Rems = of(px::BUTTON);
    pub const BUTTON_MEDIUM: Rems = of(px::BUTTON_MEDIUM);
    pub const BUTTON_TOUCH: Rems = of(px::BUTTON_TOUCH);
    /// A badge.
    pub const BADGE: Rems = of(px::BADGE);
    pub const BADGE_MIN: Rems = of(px::BADGE_MIN);
    /// A pill, one in a table, and one on an issue's card.
    pub const PILL: Rems = of(px::PILL);
    pub const PILL_TABLE: Rems = of(px::PILL_TABLE);
    pub const PILL_SMALL: Rems = of(px::PILL_SMALL);
    /// A tab, and one on a phone.
    pub const TAB: Rems = of(px::TAB);
    pub const TAB_TOUCH: Rems = of(px::TAB_TOUCH);
    /// One choice of a segmented control.
    pub const SEGMENT: Rems = of(px::SEGMENT);
    pub const SEGMENT_MIN: Rems = of(px::SEGMENT_MIN);
    /// The content panel's top bar.
    pub const TOP_BAR: Rems = of(px::TOP_BAR);
    /// The least height of the new-run composer's field.
    pub const COMPOSER_NEW: Rems = of(px::COMPOSER_NEW);
    /// The chat's column, and a page's.
    pub const THREAD: Rems = of(px::THREAD);
    pub const PAGE: Rems = of(px::PAGE);
    /// An issue's description: about 64 characters.
    pub const DESCRIPTION: Rems = of(px::DESCRIPTION);
    /// The inbox's list, at its narrowest and widest.
    pub const LIST: Rems = of(px::LIST);
    /// The least room what the inbox's open item shows takes beside
    /// the list: with less, it goes under the list.
    pub const INBOX_DETAIL: Rems = of(px::INBOX_DETAIL);
    pub const LIST_MAX: Rems = of(px::LIST_MAX);
    /// The properties panel, at its narrowest and widest.
    pub const PROPS: Rems = of(px::PROPS);
    pub const PROPS_MAX: Rems = of(px::PROPS_MAX);
    /// A property's name column and its row.
    pub const PROP_NAME: Rems = of(px::PROP_NAME);
    pub const PROP_ROW: Rems = of(px::PROP_ROW);
    /// A repository's row.
    pub const REPO_ROW: Rems = of(px::REPO_ROW);
    /// The least a note's title keeps beside its kind, links and age:
    /// with less, as on a phone, they go under it.
    pub const NOTE_TITLE: Rems = of(px::NOTE_TITLE);
    /// A feed row, its icon's box, and what hangs under it.
    pub const FEED_ROW: Rems = of(px::FEED_ROW);
    /// A feed row in a card, as a call's calls are (`.card .ev`).
    pub const FEED_ROW_IN_CARD: Rems = of(px::FEED_ROW_IN_CARD);
    pub const FEED_ICON: Rems = of(px::FEED_ICON);
    pub const FEED_INDENT: Rems = of(px::FEED_INDENT);
    pub const FEED_INDENT_PHONE: Rems = of(px::FEED_INDENT_PHONE);
    /// Where the feed's line runs, and how far from its ends.
    pub const FEED_LINE: Rems = of(px::FEED_LINE);
    pub const FEED_LINE_INSET: Rems = of(px::FEED_LINE_INSET);
    /// A file's head in a card.
    pub const FILE_HEAD: Rems = of(px::FILE_HEAD);
    /// A line of code in a card, and its number's or sign's column.
    pub const CODE_LINE: Rems = of(px::CODE_LINE);
    pub const MATCH_GUTTER: Rems = of(px::MATCH_GUTTER);
    pub const DIFF_GUTTER: Rems = of(px::DIFF_GUTTER);
    /// A line of output.
    pub const OUTPUT_LINE: Rems = of(px::OUTPUT_LINE);
    /// A card's foot.
    pub const CARD_FOOT: Rems = of(px::CARD_FOOT);
    /// The room a refusal's reason asks for before it wraps.
    pub const REASON: Rems = of(px::REASON);
    /// The violation meter.
    pub const METER: Rems = of(px::METER);
    /// An end card's line before its actions wrap under it.
    pub const END_LINE: Rems = of(px::END_LINE);
    /// The widest an issue's card is beside an inbox item.
    pub const MOVE_CARD: Rems = of(px::MOVE_CARD);
    /// The first row of an end card for several repositories. The
    /// boards draw it as tall as its line over its buttons (22 + 10 + 30
    /// and 16 of padding), with both in its middle.
    pub const END_HEAD: Rems = of(px::END_HEAD);
    /// A bar of a measure, and of a calm one.
    pub const BARS: Rems = of(px::BARS);
    pub const BARS_CALM: Rems = of(px::BARS_CALM);
    /// A label under a row of bars.
    pub const BARS_LABEL: Rems = of(px::BARS_LABEL);
    /// A change's row, and one repository's of an end card.
    pub const CHANGE_ROW: Rems = of(px::CHANGE_ROW);
    /// A table's heading, row and group row.
    pub const TABLE_HEAD: Rems = of(px::TABLE_HEAD);
    pub const TABLE_ROW: Rems = of(px::TABLE_ROW);
    pub const TABLE_GROUP: Rems = of(px::TABLE_GROUP);
    /// A rule's row: its name, thresholds and state columns.
    pub const RULE_NAME: Rems = of(px::RULE_NAME);
    pub const RULE_BARS: Rems = of(px::RULE_BARS);
    pub const RULE_STATE: Rems = of(px::RULE_STATE);
    /// A state with its count.
    pub const STATE: Rems = of(px::STATE);
    /// A setting's row.
    pub const SETTING_ROW: Rems = of(px::SETTING_ROW);
    /// The search field.
    pub const SEARCH: Rems = of(px::SEARCH);
    pub const SEARCH_HEIGHT: Rems = of(px::SEARCH_HEIGHT);
    /// A column of the issues board, and an empty one's box.
    pub const BOARD_COLUMN: Rems = of(px::BOARD_COLUMN);
    pub const EMPTY_COLUMN: Rems = of(px::EMPTY_COLUMN);
    /// The phone's top bar, its touch targets and its bottom bar.
    pub const PHONE_TOP: Rems = of(px::PHONE_TOP);
    pub const TOUCH: Rems = of(px::TOUCH);
    pub const PHONE_NAV: Rems = of(px::PHONE_NAV);
    /// A switch's track and thumb.
    pub const SWITCH_W: Rems = of(px::SWITCH_W);
    pub const SWITCH_H: Rems = of(px::SWITCH_H);
    pub const SWITCH_THUMB: Rems = of(px::SWITCH_THUMB);
    /// A checkbox, and one on a phone.
    pub const CHECKBOX: Rems = of(px::CHECKBOX);
    pub const CHECKBOX_TOUCH: Rems = of(px::CHECKBOX_TOUCH);
    /// A dialog's box.
    pub const DIALOG: Rems = of(px::DIALOG);
    /// A status tile on a phone.
    pub const TILE: Rems = of(px::TILE);
    /// One tick of a strip of kinds.
    pub const TICK: Rems = of(px::TICK);
    /// The badge of the phone's bottom bar: down from the top, and right
    /// of the middle.
    pub const NAV_BADGE_TOP: Rems = of(px::NAV_BADGE_TOP);
    pub const NAV_BADGE_LEFT: Rems = of(px::NAV_BADGE_LEFT);
    /// The longest line of a screen's subtitle.
    pub const SUBTITLE: Rems = of(px::SUBTITLE);
    /// The least room a row of bars takes beside other things.
    pub const BARS_MIN: Rems = of(px::BARS_MIN);
    /// The least room a text field takes beside other things.
    pub const FIELD_MIN: Rems = of(px::FIELD_MIN);
    /// The most room a step's receipt takes of its row.
    pub const RECEIPT: Rems = of(px::RECEIPT);
    /// How far under the window's top a plugin's dialog opens.
    pub const DIALOG_TOP: Rems = of(px::DIALOG_TOP);
    /// The room a graph's node has for its label, centred on its point.
    pub const GRAPH_NODE: Rems = of(px::GRAPH_NODE);
    /// How tall what scrolls is before it does, unless it says.
    pub const SCROLL: Rems = of(px::SCROLL);
}

/// Shadows. The look has two: the soft one under a menu, and the thin
/// ring inside a selected item.
pub mod shadow {
    use gpui::{BoxShadow, Hsla, px};

    use super::Theme;

    /// Under a menu or a dialog.
    pub fn menu(t: &Theme) -> Vec<BoxShadow> {
        vec![BoxShadow::new(px(0.), px(16.), t.shadow).blur_radius(px(40.))]
    }

    /// A 1 px ring in `color` inside an element's edge, taking no room.
    pub fn ring(color: Hsla) -> Vec<BoxShadow> {
        vec![
            BoxShadow::new(px(0.), px(0.), color)
                .spread_radius(px(1.))
                .inset(),
        ]
    }
}

/// Setting design values on any element.
pub trait Design: Styled + Sized {
    /// Sets the text's size, and its weight, line height and face when
    /// the style has them.
    fn typeset(mut self, style: Type) -> Self {
        self = self.text_size(rems(style.size / REM));
        if let Some(weight) = style.weight {
            self = self.font_weight(font_weight(weight));
        }
        if let Some(line_height) = style.line_height {
            self = self.line_height(relative(line_height));
        }
        match style.face {
            Face::Inherited => self,
            Face::Mono => self
                .font_family(MONO)
                .font_features(gpui::FontFeatures::disable_ligatures()),
        }
    }

    /// Sets a line height as a multiple of the size.
    fn leading(self, line_height: f32) -> Self {
        self.line_height(relative(line_height))
    }
}

impl<T: Styled + Sized> Design for T {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kit paints the palette's colors as GPUI's own `rgb` and `rgba`
    /// read the same hex.
    #[test]
    fn palette_colors_paint_as_gpui_reads_their_hex() {
        let opaque = data::Color::rgb(0x6d5df0);
        assert_eq!(hsla(opaque), Hsla::from(gpui::rgb(0x6d5df0)));
        let wash = data::Color::rgba(0x86d5_e633);
        assert_eq!(hsla(wash), Hsla::from(gpui::rgba(0x86d5_e633)));
        let t = Theme::heiko();
        assert_eq!(t.bg, hsla(data::Palette::HEIKO.bg));
        assert_eq!(t.roles.code, hsla(data::Palette::HEIKO.roles.code));
        assert_eq!(
            t.term.palette.background,
            term_rgb(data::TermLook::HEIKO.background)
        );
    }

    /// The kit's lengths are the data's px over the boards' rem.
    #[test]
    fn lengths_are_the_datas_px_in_rems() {
        assert_eq!(sp(2.), rems(0.5));
        assert_eq!(radius::BAR, rems(0.09375));
        assert_eq!(radius::FULL, rems(624.9375));
        assert_eq!(control::LARGE, rems(2.75));
        assert_eq!(size::SIDEBAR, rems(244. / 16.));
        assert_eq!(PHONE_MAX, px(720.));
        assert_eq!(weight::STRONG, FontWeight::SEMIBOLD);
        assert_eq!(font_weight(data::Weight::MEDIUM), FontWeight::MEDIUM);
        assert_eq!(font_weight(data::Weight::NORMAL), FontWeight::NORMAL);
    }
}

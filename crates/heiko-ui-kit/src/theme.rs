//! The design language: every color, type size, radius, spacing step and
//! control size the interface uses. Screens and components take their
//! values from here and never write their own, so changing the look is a
//! change to this file.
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
    Rgba,
    Styled,
    px,
    relative,
    rems,
    rgb,
    rgba,
};
pub use heiko_ui_data::theme::{Accent, Tone, ToolKind};

pub const SANS: &str = "Instrument Sans";
pub const MONO: &str = "JetBrains Mono";

/// The code face, as a run of text takes it: with no ligatures, so `->`
/// and `::` stay the characters a tool wrote.
pub fn mono_font() -> gpui::Font {
    gpui::Font {
        features: gpui::FontFeatures::disable_ligatures(),
        ..gpui::font(MONO)
    }
}
/// The reading face of notes.
pub const SERIF: &str = "Newsreader 16pt 16pt";
/// The display face: section titles, a page's title, big figures and the
/// wordmark. It has one weight, and the Japanese glyphs the marks use.
pub const DISPLAY: &str = "RocknRoll One";

/// Below this width the window gets the one-column phone layout.
pub const PHONE_MAX: Pixels = px(720.);
/// Below this width the desktop layout drops the inspector.
pub const NARROW_MAX: Pixels = px(1100.);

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
/// accent everywhere.
#[derive(Debug, Clone)]
pub struct Roles {
    /// A running run, and a call in flight.
    pub live: Hsla,
    /// A run waiting to land or for a person.
    pub waiting: Hsla,
    /// Money.
    pub cost: Hsla,
    /// An agent's name.
    pub agent: Hsla,
    /// The model's name.
    pub model: Hsla,
    /// Memory: its notes and what recalls them.
    pub memory: Hsla,
    /// The constitution's rules.
    pub rules: Hsla,
    /// MCP servers.
    pub mcp: Hsla,
    /// The reasoning effort.
    pub reasoning: Hsla,
    /// A branch or bookmark.
    pub branch: Hsla,
    /// The context meter's fill.
    pub meter: Hsla,
    /// Links.
    pub link: Hsla,
    /// Code inline in prose.
    pub code: Hsla,
    /// The primary action's fill, and the text on it.
    pub primary: Hsla,
    pub on_primary: Hsla,
    /// Tools by their kind ([`ToolKind`]).
    pub look: Hsla,
    pub search: Hsla,
    pub change: Hsla,
    pub run: Hsla,
    pub reach: Hsla,
    pub people: Hsla,
}

impl Roles {
    fn heiko() -> Self {
        let tool = c(rgb(0x86d5e6));
        let violet = c(rgb(0xaaa0ff));
        let soft = c(rgb(0xc8cedc));
        Self {
            live: c(rgb(0xb7e667)),
            waiting: violet,
            cost: soft,
            agent: violet,
            model: soft,
            memory: tool,
            rules: violet,
            mcp: tool,
            reasoning: soft,
            branch: soft,
            meter: violet,
            link: violet,
            code: tool,
            primary: c(rgb(0x6d5df0)),
            on_primary: c(rgb(0xffffff)),
            // A tool's name is in the one color of what a tool wrote,
            // whatever its kind.
            look: tool,
            search: tool,
            change: tool,
            run: tool,
            reach: tool,
            people: tool,
        }
    }

    /// The theme color for a plugin-declared semantic [`Accent`] (ADR 0068).
    pub fn accent(&self, accent: heiko_ui_data::theme::Accent) -> Hsla {
        use heiko_ui_data::theme::Accent;
        match accent {
            Accent::Orange => self.reasoning,
            Accent::Teal => self.memory,
            Accent::Yellow => self.rules,
            Accent::Cyan => self.mcp,
            Accent::Blue => self.look,
            Accent::Sky => self.run,
            Accent::Purple => self.agent,
            Accent::Green => self.branch,
        }
    }

    /// The color a plugin's name is written in, preferring its declared
    /// semantic [`Accent`] when present and falling back to [`Self::plugin`].
    pub fn plugin_with(
        &self,
        name: &str,
        declared: Option<heiko_ui_data::theme::Accent>,
    ) -> Option<Hsla> {
        if let Some(accent) = declared {
            return Some(self.accent(accent));
        }
        self.plugin(name)
    }

    /// The color a plugin's name is written in, where it speaks: a
    /// deterministic accent from the theme's plugin palette for any
    /// non-empty plugin name, treating built-in and user plugins alike.
    pub fn plugin(&self, name: &str) -> Option<Hsla> {
        if name.is_empty() {
            return None;
        }
        let palette = [
            self.reasoning,
            self.memory,
            self.rules,
            self.mcp,
            self.look,
            self.run,
            self.agent,
        ];
        // FNV-1a 64-bit: stable across runs and platforms.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in name.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        Some(palette[(hash as usize) % palette.len()])
    }

    /// The color a tool of `kind` has its name written in.
    pub fn kind(&self, kind: ToolKind) -> Hsla {
        match kind {
            ToolKind::Look => self.look,
            ToolKind::Search => self.search,
            ToolKind::Change => self.change,
            ToolKind::Run => self.run,
            ToolKind::Reach => self.reach,
            ToolKind::People => self.people,
        }
    }
}

/// How code is colored (`syntax`): one color per kind of part, quiet
/// enough to sit in a card; plain code keeps the color it is set in.
#[derive(Debug, Clone)]
pub struct SyntaxLook {
    pub keyword: Hsla,
    pub string: Hsla,
    pub escape: Hsla,
    pub comment: Hsla,
    pub function: Hsla,
    pub ty: Hsla,
    pub number: Hsla,
    pub property: Hsla,
    pub attribute: Hsla,
    pub builtin: Hsla,
    pub punctuation: Hsla,
    pub tag: Hsla,
}

impl SyntaxLook {
    fn heiko() -> Self {
        Self {
            keyword: c(rgb(0xaaa0ff)),
            string: c(rgb(0xa5dba0)),
            escape: c(rgb(0x86d5e6)),
            comment: c(rgb(0x8a92aa)),
            function: c(rgb(0x86d5e6)),
            ty: c(rgb(0x8fc7f0)),
            number: c(rgb(0xf0b890)),
            property: c(rgb(0xc8cedc)),
            attribute: c(rgb(0xd7c58f)),
            builtin: c(rgb(0xff8fb3)),
            punctuation: c(rgb(0x949cb3)),
            tag: c(rgb(0xff8fb3)),
        }
    }

    /// The same colors at `opacity`, for code around a change.
    pub fn faded(&self, opacity: f32) -> Self {
        let f = |color: Hsla| color.opacity(opacity);
        Self {
            keyword: f(self.keyword),
            string: f(self.string),
            escape: f(self.escape),
            comment: f(self.comment),
            function: f(self.function),
            ty: f(self.ty),
            number: f(self.number),
            property: f(self.property),
            attribute: f(self.attribute),
            builtin: f(self.builtin),
            punctuation: f(self.punctuation),
            tag: f(self.tag),
        }
    }

    /// The color of a kind of part.
    pub fn color(&self, kind: crate::syntax::Kind) -> Hsla {
        use crate::syntax::Kind;
        match kind {
            Kind::Keyword => self.keyword,
            Kind::String => self.string,
            Kind::Escape => self.escape,
            Kind::Comment => self.comment,
            Kind::Function => self.function,
            Kind::Type => self.ty,
            Kind::Number | Kind::Constant => self.number,
            Kind::Property => self.property,
            Kind::Attribute => self.attribute,
            Kind::Builtin => self.builtin,
            Kind::Operator | Kind::Punctuation => self.punctuation,
            Kind::Tag => self.tag,
        }
    }
}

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

const fn term_rgb(value: u32) -> heiko_terminal::Rgb {
    heiko_terminal::Rgb {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    }
}

impl TermLook {
    fn heiko() -> Self {
        Self {
            palette: heiko_terminal::Palette {
                ansi: [
                    term_rgb(0x0b0d13),
                    term_rgb(0xff6f9f),
                    term_rgb(0x63d697),
                    term_rgb(0xd7c58f),
                    term_rgb(0x8fc7f0),
                    term_rgb(0xaaa0ff),
                    term_rgb(0x86d5e6),
                    term_rgb(0xc8cedc),
                    term_rgb(0x4a5268),
                    term_rgb(0xff8fb3),
                    term_rgb(0xb7e667),
                    term_rgb(0xe6d7a3),
                    term_rgb(0xa9d6f5),
                    term_rgb(0xc3bcff),
                    term_rgb(0xa8e3ef),
                    term_rgb(0xf3f5fa),
                ],
                foreground: term_rgb(0xc8cedc),
                background: term_rgb(0x0a0c12),
                cursor: term_rgb(0xf3f5fa),
                selection: term_rgb(0x2f2a66),
                scrollbar: term_rgb(0x2a3145),
            },
            border: c(rgb(0x2a3145)),
            divider: c(rgb(0x1d2230)),
            label: c(rgb(0x949cb3)),
            tab: c(rgb(0x1b2030)),
            text: Type::CAPTION.mono(),
            leading: 1.5,
            rows: 12,
        }
    }
}

fn c(color: Rgba) -> Hsla {
    color.into()
}

impl Theme {
    /// heiko's own look (ADR 0075): blue-black grounds, violet for
    /// actions, lime for running, pink for refused, cyan for tools.
    pub fn heiko() -> Self {
        Self {
            bg: c(rgb(0x0e1118)),
            panel: c(rgb(0x080a10)),
            card: c(rgb(0x141823)),
            well: c(rgb(0x0a0c12)),
            raised: c(rgb(0x1b2030)),
            selected: c(rgb(0x141823)),
            border: c(rgb(0x1d2230)),
            border_strong: c(rgb(0x2a3145)),
            rule: c(rgb(0x2a3145)),
            hairline: c(rgb(0x1d2230)),
            offset: c(rgba(0x00000000)),
            text: c(rgb(0xf3f5fa)),
            bright: c(rgb(0xf3f5fa)),
            text_soft: c(rgb(0xc8cedc)),
            muted: c(rgb(0xaeb5c8)),
            dim: c(rgb(0x949cb3)),
            accent: c(rgb(0x6d5df0)),
            accent_text: c(rgb(0xaaa0ff)),
            accent_soft: c(rgba(0x7b6cf23d)),
            accent_border: c(rgba(0x7b6cf280)),
            blue: c(rgb(0xaaa0ff)),
            blue_soft: c(rgba(0x7b6cf214)),
            blue_border: c(rgb(0x2a3145)),
            green: c(rgb(0xb7e667)),
            green_soft: c(rgba(0x63d6971c)),
            red: c(rgb(0xff6f9f)),
            red_soft: c(rgba(0xff6f9f12)),
            red_border: c(rgba(0xff6f9f5c)),
            added_text: c(rgb(0x63d697)),
            removed_text: c(rgb(0xff6f9f)),
            scrim: c(rgba(0x04050899)),
            backdrop: c(rgb(0x05060a)),
            border_soft: c(rgb(0x1d2230)),
            slate: c(rgb(0x5d6580)),
            bar_idle: c(rgb(0x2a3145)),
            change: c(rgb(0xaaa0ff)),
            info_surface: c(rgb(0x141823)),
            info_panel: c(rgb(0x141823)),
            danger_surface: c(rgba(0xff6f9f12)),
            danger_edge: c(rgba(0xff6f9f5c)),
            match_wash: c(rgba(0x86d5e633)),
            added_wash: c(rgba(0x63d6971c)),
            removed_wash: c(rgba(0xff6f9f1a)),
            key_on_primary: c(rgba(0xffffff47)),
            primary_hover: c(rgb(0x7b6cf2)),
            shadow: c(rgba(0x0000008c)),
            marks: [
                c(rgb(0x7b6cf2)),
                c(rgb(0x3f8fa0)),
                c(rgb(0x5f8f2a)),
                c(rgb(0xc04a78)),
                c(rgb(0x2f9a68)),
                c(rgb(0x5a6fd0)),
            ],
            term: TermLook::heiko(),
            syntax: SyntaxLook::heiko(),
            roles: Roles::heiko(),
        }
    }

    /// A repository's mark color, by its name, so it keeps its color
    /// whatever else is listed.
    pub fn mark(&self, name: &str) -> Hsla {
        let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        self.marks[hash as usize % self.marks.len()]
    }

    /// The hard offset behind something outlined in `color`, such as a
    /// slip: the same hue, much darker.
    pub fn under(&self, color: Hsla) -> Hsla {
        Hsla {
            h: color.h,
            s: color.s * 0.7,
            l: color.l * 0.32,
            a: color.a,
        }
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

/// One step of spacing. Every gap, padding and margin is a number of
/// these.
pub const UNIT: f32 = 4.;
/// The px of one rem at the text size the boards are drawn at.
pub const REM: f32 = 16.;

/// `steps` steps of spacing: `sp(2.)` is half a rem, 8 px at the
/// default rem size. Spacing is in rems, so it grows with the zoom.
pub const fn sp(steps: f32) -> Rems {
    rems(UNIT * steps / 16.)
}

/// The face a text style is set in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    /// The face of what holds the text: [`SANS`], unless set otherwise.
    Inherited,
    /// [`MONO`]: code, paths, ids, counts and times.
    Mono,
    /// [`DISPLAY`]: titles and big figures.
    Display,
}

/// A text style: size, and optionally weight, line height and face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Type {
    pub size: f32,
    pub weight: Option<FontWeight>,
    /// A multiple of the size.
    pub line_height: Option<f32>,
    pub face: Face,
}

impl Type {
    const fn new(size: f32) -> Self {
        Self {
            size,
            weight: None,
            line_height: None,
            face: Face::Inherited,
        }
    }

    const fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = Some(weight);
        self
    }

    const fn monospace(mut self) -> Self {
        self.face = Face::Mono;
        self
    }

    /// Small print: counters, tags, table headings.
    pub const MICRO: Self = Self::new(11.);
    /// Secondary lines: details, metadata, captions.
    pub const CAPTION: Self = Self::new(12.);
    /// Code and diffs in a block.
    pub const CODE: Self = Self::new(12.5).monospace();
    /// The desktop's base size, and supporting text.
    pub const SMALL: Self = Self::new(13.);
    /// Text in forms and task screens.
    pub const BODY: Self = Self::new(14.);
    /// The phone's base size.
    pub const PHONE: Self = Self::new(14.5);
    /// The paragraph under a big title.
    pub const LEAD: Self = Self::new(15.);
    /// A run's name in its header; a phone's task bar.
    pub const SUBTITLE: Self = Self::new(16.);
    /// The phone's screen titles.
    pub const TITLE: Self = Self::new(17.);
    /// A desktop screen's title.
    pub const HEADING: Self = Self::new(20.);
    /// A task screen's title on a phone.
    pub const HEADLINE: Self = Self::new(22.);
    /// A task screen's title on a desktop.
    pub const DISPLAY: Self = Self::new(28.);
    /// A note's title in the reader, on a phone.
    pub const READING_TITLE_COMPACT: Self = Self::new(26.);
    /// A note's title in the reader.
    pub const READING_TITLE: Self = Self::new(34.);
    /// A note's text in the reader, on a phone.
    pub const READING_COMPACT: Self = Self::new(16.);
    /// A note's text in the reader.
    pub const READING: Self = Self::new(18.);
    /// A code to read out and type, on a phone.
    pub const CODE_LARGE: Self = Self::new(26.).monospace();
    /// A code to read out and type, on a desktop.
    pub const CODE_HERO: Self = Self::new(40.).monospace();
    /// One character of a code, in its own cell, during onboarding.
    pub const CODE_CELL: Self = Self::new(30.).monospace();
    /// Onboarding's headline under the handshake.
    pub const HERO: Self = Self::new(44.).weight(FontWeight::MEDIUM);
    /// The welcome's headline.
    pub const HERO_LARGE: Self = Self::new(48.).weight(FontWeight::MEDIUM);
    /// Onboarding's headline over a form.
    pub const HERO_MEDIUM: Self = Self::new(40.).weight(FontWeight::MEDIUM);
    /// Onboarding's headline over a list.
    pub const HERO_SMALL: Self = Self::new(36.).weight(FontWeight::MEDIUM);
    /// What the agent said, in the chat.
    pub const PROSE: Self = Self::new(16.5).leading(1.62);
    /// A section's title on a screen.
    pub const SECTION: Self =
        Self::new(16.).weight(FontWeight::SEMIBOLD).leading(1.3);
    /// A page's or an issue's title.
    pub const PAGE_TITLE: Self =
        Self::new(26.).weight(FontWeight::SEMIBOLD).leading(1.25);
    /// A measured number set large: a probability, a count.
    pub const FIGURE: Self = Self::new(22.)
        .weight(FontWeight::MEDIUM)
        .monospace()
        .leading(1.);

    /// What everything on a desktop is set in unless it says otherwise
    /// (`.app`): 13 px on a line of one and a half.
    pub const BASE: Self = Self::new(13.).leading(1.5);
    /// The same on a phone (`.ph`): 14 px.
    pub const BASE_PHONE: Self = Self::new(14.).leading(1.5);
    /// A tool's name, and a word of the composer's sentence.
    pub const TOOL: Self = Self::new(12.5)
        .weight(FontWeight::MEDIUM)
        .monospace()
        .leading(1.4);
    /// A path or a command beside a tool's name.
    pub const PATH: Self = Self::new(12.5).monospace().leading(1.4);
    /// An id in its name tag.
    pub const NAME: Self = Self::new(12.5)
        .weight(FontWeight::MEDIUM)
        .monospace()
        .leading(1.);
    /// A count in a badge, and a key in a key hint.
    pub const COUNT: Self = Self::new(11.)
        .weight(FontWeight::MEDIUM)
        .monospace()
        .leading(1.);
    /// A number that is data: an id, a count of lines, a time.
    pub const NUM: Self = Self::new(12.).monospace();
    /// The sign on an icon button.
    pub const GLYPH: Self = Self::new(13.)
        .weight(FontWeight::MEDIUM)
        .monospace()
        .leading(1.);
    /// A row of the sidebar, a button, a tab, a crumb.
    pub const CONTROL: Self = Self::new(13.).weight(FontWeight::MEDIUM);
    /// A pill, a small button, a section's label, a table's heading.
    pub const LABEL: Self = Self::new(12.).weight(FontWeight::MEDIUM);
    /// A row's own line: an issue's title on a card, a rule, a note.
    pub const ENTRY: Self = Self::new(14.5);
    /// What the person wrote, in the chat.
    pub const MESSAGE: Self = Self::new(15.5).leading(1.5);
    /// An issue's description under its title.
    pub const DESCRIPTION: Self = Self::new(15.5).leading(1.6);
    /// What a run asks the person.
    pub const QUESTION: Self = Self::new(16.5).leading(1.5);
    /// The composer's text.
    pub const COMPOSER: Self = Self::new(16.);
    /// The new-run composer's text.
    pub const COMPOSER_LARGE: Self = Self::new(20.).leading(1.4);
    /// heiko's name beside its mark.
    pub const BRAND: Self = Self::new(15.).weight(FontWeight::SEMIBOLD);
    /// A project's letter in its square.
    pub const SQUARE: Self = Self::new(11.).weight(FontWeight::SEMIBOLD);
    /// The person's letter in an avatar or a maker mark.
    pub const INITIAL: Self = Self::new(10.).weight(FontWeight::SEMIBOLD);
    /// A label of the phone's bottom bar.
    pub const NAV: Self = Self::new(11.).weight(FontWeight::MEDIUM);
    /// A page's title on a phone.
    pub const PHONE_TITLE: Self = Self::new(21.);
    /// A phone's top bar: the project, the open thing.
    pub const PHONE_BAR: Self = Self::new(15.);

    /// This style at another size: for text that scales with what holds
    /// it, as the wordmark does.
    pub const fn sized(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// This style in the mono face.
    pub const fn mono(self) -> Self {
        self.monospace()
    }

    /// This style in the display face, which has one weight.
    pub const fn display(mut self) -> Self {
        self.face = Face::Display;
        self
    }

    /// This style at another weight.
    pub const fn weighted(self, weight: FontWeight) -> Self {
        self.weight(weight)
    }

    /// This style with a line height, as a multiple of the size.
    pub const fn leading(mut self, line_height: f32) -> Self {
        self.line_height = Some(line_height);
        self
    }
}

/// Font weights, by what they are for.
pub mod weight {
    use gpui::FontWeight;

    /// Text that sits inside something heavier and should not be.
    pub const REGULAR: FontWeight = FontWeight::NORMAL;
    /// Names and labels that should stand out a little: the current
    /// crumb, a row's title.
    pub const EMPHASIS: FontWeight = FontWeight::MEDIUM;
    /// Titles, headings and primary buttons.
    pub const STRONG: FontWeight = FontWeight::SEMIBOLD;
}

/// Corner radii. The content panel and its cards are rounded a little,
/// controls a little less, and status marks are rounded squares.
pub mod radius {
    use gpui::{Rems, rems};

    /// Thin bars and meters: 1.5 px.
    pub const HAIRLINE: Rems = rems(0.09375);
    /// The tops of chart bars: 1.5 px.
    pub const BAR: Rems = rems(0.09375);
    /// Checkboxes, badges, small chips: 5 px.
    pub const SMALL: Rems = rems(0.3125);
    /// Name tags, pills and icon marks: 6 px.
    pub const TAG: Rems = rems(0.375);
    /// Buttons, inline chips, list rows: 6 px.
    pub const CONTROL: Rems = rems(0.375);
    /// Fields, cards inside the chat, boxes: 8 px.
    pub const BOX: Rems = rems(0.5);
    /// Cards that stand on their own, and the content panel: 10 px.
    pub const LARGE: Rems = rems(0.625);
    /// Panels on task screens: 10 px.
    pub const CARD: Rems = rems(0.625);
    /// The phone's run cards: 10 px.
    pub const TILE: Rems = rems(0.625);
    /// The composer and a message: 12 px.
    pub const BUBBLE: Rems = rems(0.75);
    /// The tops of bottom sheets: 14 px.
    pub const SHEET: Rems = rems(0.875);
    /// The phone preview's frame: 24 px.
    pub const DEVICE: Rems = rems(1.5);
    /// The selected row of the sidebar: 6 px.
    pub const SELECTED: Rems = rems(0.375);
    /// The bars of the brand mark: 1 px.
    pub const BRAND_BAR: Rems = rems(0.0625);
    /// The attention dot: 2.5 px.
    pub const DOT: Rems = rems(0.15625);
    /// A key hint: 4 px.
    pub const KEY: Rems = rems(0.25);
    /// A segmented control and a search field: 8 px.
    pub const SEGMENTED: Rems = rems(0.5);
    /// Fully round, for dots and rings.
    pub const FULL: Rems = rems(624.9375);
}

/// Icon sizes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconSize(pub f32);

impl IconSize {
    pub const TINY: Self = Self(11.);
    pub const SMALL: Self = Self(12.);
    pub const COMPACT: Self = Self(13.);
    pub const BASE: Self = Self(14.);
    pub const MEDIUM: Self = Self(15.);
    pub const LARGE: Self = Self(16.);
    pub const XLARGE: Self = Self(18.);
    pub const HUGE: Self = Self(20.);
}

/// The heights of controls.
pub mod control {
    use gpui::{Rems, rems};

    /// Buttons in headers and lists.
    pub const SMALL: Rems = rems(1.875);
    /// Rows you can tap, and small fields.
    pub const MEDIUM: Rems = rems(2.25);
    /// Big buttons and fields; the smallest touch target on a phone.
    pub const LARGE: Rems = rems(2.75);
}

/// The fixed sizes of the pieces, as the boards of ADR 0075 draw them
/// (`docs/design/0075/heiko.css`). Each is the px value there, in rems.
pub mod size {
    use gpui::{Rems, rems};

    const fn of(px: f32) -> Rems {
        rems(px / 16.)
    }

    /// Nothing: a child that may shrink to no width.
    pub const NONE: Rems = of(0.);
    /// A border, a rule, the feed's line.
    pub const LINE: Rems = of(1.);
    /// The sidebar's width.
    pub const SIDEBAR: Rems = of(244.);
    /// The project switcher's menu.
    pub const MENU: Rems = of(264.);
    /// The brand's row and the switcher's row.
    pub const BRAND_ROW: Rems = of(30.);
    /// The brand's mark.
    pub const BRAND_MARK: Rems = of(22.);
    pub const BRAND_BAR_W: Rems = of(10.);
    pub const BRAND_BAR_H: Rems = of(2.5);
    /// A project's square.
    pub const SQUARE: Rems = of(20.);
    /// A small rounded square holding a step's number.
    pub const STEP: Rems = of(24.);
    /// The square of a call made inside a step.
    pub const SUB_STEP: Rems = of(18.);
    /// The person's avatar.
    pub const AVATAR: Rems = of(20.);
    /// Its push down, so it sits on a message's first line.
    pub const AVATAR_DROP: Rems = of(11.);
    /// Who made an issue.
    pub const MAKER: Rems = of(18.);
    /// The dot of something that waits.
    pub const DOT: Rems = of(8.);
    /// An icon button, and one on a phone.
    pub const ICON_BUTTON: Rems = of(26.);
    pub const ICON_BUTTON_TOUCH: Rems = of(40.);
    /// A sidebar row, and one in a menu.
    pub const ROW: Rems = of(28.);
    pub const MENU_ROW: Rems = of(32.);
    /// Buttons: small, base, medium, and a phone's answer.
    pub const BUTTON_SMALL: Rems = of(24.);
    pub const BUTTON: Rems = of(28.);
    pub const BUTTON_MEDIUM: Rems = of(30.);
    pub const BUTTON_TOUCH: Rems = of(44.);
    /// A badge.
    pub const BADGE: Rems = of(18.);
    pub const BADGE_MIN: Rems = of(20.);
    /// A pill, one in a table, and one on an issue's card.
    pub const PILL: Rems = of(24.);
    pub const PILL_TABLE: Rems = of(22.);
    pub const PILL_SMALL: Rems = of(20.);
    /// A tab, and one on a phone.
    pub const TAB: Rems = of(26.);
    pub const TAB_TOUCH: Rems = of(32.);
    /// One choice of a segmented control.
    pub const SEGMENT: Rems = of(28.);
    pub const SEGMENT_MIN: Rems = of(34.);
    /// The content panel's top bar.
    pub const TOP_BAR: Rems = of(44.);
    /// The least height of the new-run composer's field.
    pub const COMPOSER_NEW: Rems = of(112.);
    /// The chat's column, and a page's.
    pub const THREAD: Rems = of(720.);
    pub const PAGE: Rems = of(1000.);
    /// An issue's description: about 64 characters.
    pub const DESCRIPTION: Rems = of(656.);
    /// The inbox's list, at its narrowest and widest.
    pub const LIST: Rems = of(340.);
    /// The least room what the inbox's open item shows takes beside
    /// the list: with less, it goes under the list.
    pub const INBOX_DETAIL: Rems = of(480.);
    pub const LIST_MAX: Rems = of(380.);
    /// The properties panel, at its narrowest and widest.
    pub const PROPS: Rems = of(280.);
    pub const PROPS_MAX: Rems = of(320.);
    /// A property's name column and its row.
    pub const PROP_NAME: Rems = of(92.);
    pub const PROP_ROW: Rems = of(32.);
    /// A repository's row.
    pub const REPO_ROW: Rems = of(30.);
    /// A feed row, its icon's box, and what hangs under it.
    pub const FEED_ROW: Rems = of(30.);
    pub const FEED_ICON: Rems = of(20.);
    pub const FEED_INDENT: Rems = of(32.);
    pub const FEED_INDENT_PHONE: Rems = of(30.);
    /// Where the feed's line runs, and how far from its ends.
    pub const FEED_LINE: Rems = of(9.5);
    pub const FEED_LINE_INSET: Rems = of(8.);
    /// A file's head in a card.
    pub const FILE_HEAD: Rems = of(30.);
    /// A line of code in a card, and its number's or sign's column.
    pub const CODE_LINE: Rems = of(24.);
    pub const MATCH_GUTTER: Rems = of(46.);
    pub const DIFF_GUTTER: Rems = of(30.);
    /// A line of output.
    pub const OUTPUT_LINE: Rems = of(22.);
    /// A card's foot.
    pub const CARD_FOOT: Rems = of(36.);
    /// The room a refusal's reason asks for before it wraps.
    pub const REASON: Rems = of(260.);
    /// The violation meter.
    pub const METER: Rems = of(220.);
    /// An end card's line before its actions wrap under it.
    pub const END_LINE: Rems = of(220.);
    /// The widest an issue's card is beside an inbox item.
    pub const MOVE_CARD: Rems = of(420.);
    /// The first row of an end card for several repositories. The
    /// boards draw it as tall as its line over its buttons (22 + 10 + 30
    /// and 16 of padding), with both in its middle.
    pub const END_HEAD: Rems = of(78.);
    /// A bar of a measure, and of a calm one.
    pub const BARS: Rems = of(12.);
    pub const BARS_CALM: Rems = of(8.);
    /// A label under a row of bars.
    pub const BARS_LABEL: Rems = of(16.);
    /// A change's row, and one repository's of an end card.
    pub const CHANGE_ROW: Rems = of(44.);
    /// A table's heading, row and group row.
    pub const TABLE_HEAD: Rems = of(36.);
    pub const TABLE_ROW: Rems = of(52.);
    pub const TABLE_GROUP: Rems = of(40.);
    /// A rule's row: its name, thresholds and state columns.
    pub const RULE_NAME: Rems = of(40.);
    pub const RULE_BARS: Rems = of(240.);
    pub const RULE_STATE: Rems = of(48.);
    /// A state with its count.
    pub const STATE: Rems = of(22.);
    /// A setting's row.
    pub const SETTING_ROW: Rems = of(54.);
    /// The search field.
    pub const SEARCH: Rems = of(320.);
    pub const SEARCH_HEIGHT: Rems = of(34.);
    /// A column of the issues board, and an empty one's box.
    pub const BOARD_COLUMN: Rems = of(190.);
    pub const EMPTY_COLUMN: Rems = of(72.);
    /// The phone's top bar, its touch targets and its bottom bar.
    pub const PHONE_TOP: Rems = of(52.);
    pub const TOUCH: Rems = of(44.);
    pub const PHONE_NAV: Rems = of(64.);
    /// A switch's track and thumb.
    pub const SWITCH_W: Rems = of(34.);
    pub const SWITCH_H: Rems = of(20.);
    pub const SWITCH_THUMB: Rems = of(14.);
    /// A checkbox, and one on a phone.
    pub const CHECKBOX: Rems = of(18.);
    pub const CHECKBOX_TOUCH: Rems = of(20.);
    /// A dialog's box.
    pub const DIALOG: Rems = of(440.);
    /// A status tile on a phone.
    pub const TILE: Rems = of(56.);
    /// Where the line through a column of step squares runs.
    pub const SPINE: Rems = of(11.5);
    /// One tick of a strip of kinds.
    pub const TICK: Rems = of(4.);
    /// The badge of the phone's bottom bar: down from the top, and right
    /// of the middle.
    pub const NAV_BADGE_TOP: Rems = of(8.);
    pub const NAV_BADGE_LEFT: Rems = of(8.);
    /// The longest line of a screen's subtitle.
    pub const SUBTITLE: Rems = of(760.);
    /// A name's column in a list of names and values.
    pub const KEY_COLUMN: Rems = of(128.);
    /// The least room a row of bars takes beside other things.
    pub const BARS_MIN: Rems = of(96.);
    /// The least room a text field takes beside other things.
    pub const FIELD_MIN: Rems = of(192.);
    /// The most room a step's receipt takes of its row.
    pub const RECEIPT: Rems = of(160.);
    /// How far under the window's top a plugin's dialog opens.
    pub const DIALOG_TOP: Rems = of(72.);
    /// The room a graph's node has for its label, centred on its point.
    pub const GRAPH_NODE: Rems = of(120.);
    /// How tall what scrolls is before it does, unless it says.
    pub const SCROLL: Rems = of(384.);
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
        self = self.text_size(rems(style.size / 16.));
        if let Some(weight) = style.weight {
            self = self.font_weight(weight);
        }
        if let Some(line_height) = style.line_height {
            self = self.line_height(relative(line_height));
        }
        match style.face {
            Face::Inherited => self,
            Face::Mono => self
                .font_family(MONO)
                .font_features(gpui::FontFeatures::disable_ligatures()),
            Face::Display => self.font_family(DISPLAY),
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

    #[test]
    fn the_type_scale_grows_and_codes_are_mono() {
        let scale = [
            Type::MICRO,
            Type::CAPTION,
            Type::CODE,
            Type::SMALL,
            Type::BODY,
            Type::PHONE,
            Type::LEAD,
            Type::SUBTITLE,
            Type::TITLE,
            Type::HEADING,
            Type::HEADLINE,
            Type::DISPLAY,
        ];
        assert!(scale.windows(2).all(|pair| pair[0].size < pair[1].size));
        for code in [Type::CODE, Type::CODE_LARGE, Type::CODE_HERO] {
            assert_eq!(code.face, Face::Mono);
        }
        assert_eq!(Type::BODY.mono().face, Face::Mono);
        assert_eq!(Type::BODY.face, Face::Inherited);
    }

    #[test]
    fn titles_are_in_the_reading_face_and_figures_in_the_code_face() {
        for style in [Type::SECTION, Type::PAGE_TITLE] {
            assert_eq!(style.face, Face::Inherited);
            assert_eq!(style.weight, Some(FontWeight::SEMIBOLD));
        }
        assert_eq!(Type::FIGURE.face, Face::Mono);
        const { assert!(Type::SECTION.size < Type::PAGE_TITLE.size) };
        const { assert!(Type::BODY.size < Type::PROSE.size) };
    }

    #[test]
    fn corners_are_rounded_and_grow_with_what_they_hold() {
        let scale = [
            radius::HAIRLINE,
            radius::SMALL,
            radius::CONTROL,
            radius::BOX,
            radius::LARGE,
            radius::BUBBLE,
            radius::SHEET,
            radius::DEVICE,
        ];
        assert!(scale.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert_eq!(radius::TAG, radius::CONTROL);
        assert_eq!(radius::SELECTED, radius::CONTROL);
        assert_eq!(radius::CARD, radius::LARGE);
    }

    /// WCAG relative luminance of an opaque color.
    fn luminance(color: Hsla) -> f32 {
        let rgb: Rgba = color.into();
        let lin = |v: f32| {
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(rgb.r) + 0.7152 * lin(rgb.g) + 0.0722 * lin(rgb.b)
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let (hi, lo) = {
            let (a, b) = (luminance(a), luminance(b));
            if a > b { (a, b) } else { (b, a) }
        };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn every_ink_can_be_read_on_every_ground() {
        let t = Theme::heiko();
        let grounds = [t.bg, t.panel, t.card, t.raised, t.well];
        let inks = [
            t.text,
            t.bright,
            t.text_soft,
            t.muted,
            t.dim,
            t.accent_text,
            t.green,
            t.red,
            t.roles.code,
            t.roles.live,
            t.added_text,
            t.syntax.comment,
        ];
        for ground in grounds {
            for ink in inks {
                assert!(
                    contrast(ink, ground) >= 4.5,
                    "{ink:?} on {ground:?} is {:.2}:1",
                    contrast(ink, ground)
                );
            }
        }
        // The primary action's own text, on its fill.
        assert!(contrast(t.roles.on_primary, t.roles.primary) >= 4.5);
    }

    #[test]
    fn the_grounds_step_up_from_the_window_to_a_raised_surface() {
        let t = Theme::heiko();
        let steps = [t.panel, t.well, t.bg, t.card, t.raised];
        assert!(
            steps
                .windows(2)
                .all(|pair| luminance(pair[0]) < luminance(pair[1]))
        );
        assert!(luminance(t.border) < luminance(t.border_strong));
    }

    #[test]
    fn roles_plugin_colors_any_non_empty_plugin_deterministically() {
        let t = Theme::heiko();
        assert_eq!(t.roles.plugin(""), None);
        let a = t.roles.plugin("custom-user-plugin").unwrap();
        assert_eq!(t.roles.plugin("custom-user-plugin"), Some(a));
        let palette = [
            t.roles.reasoning,
            t.roles.memory,
            t.roles.rules,
            t.roles.mcp,
            t.roles.look,
            t.roles.run,
            t.roles.agent,
        ];
        assert!(palette.contains(&a));
    }

    #[hegel::test(test_cases = 100)]
    fn roles_plugin_always_maps_non_empty_names_into_palette(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        let t = Theme::heiko();
        let palette = [
            t.roles.reasoning,
            t.roles.memory,
            t.roles.rules,
            t.roles.mcp,
            t.roles.look,
            t.roles.run,
            t.roles.agent,
        ];
        let name: String = tc.draw(gs::text().max_size(64));
        match t.roles.plugin(&name) {
            None => assert!(name.is_empty()),
            Some(color) => {
                assert!(!name.is_empty());
                assert!(palette.contains(&color));
                assert_eq!(t.roles.plugin(&name), Some(color));
            }
        }
    }

    #[test]
    fn roles_plugin_with_prefers_declared_accent_and_falls_back_to_hash() {
        use heiko_ui_data::theme::Accent;
        let t = Theme::heiko();
        for accent in Accent::ALL {
            assert_eq!(Accent::named(accent.name()), Some(accent));
            assert_eq!(
                t.roles.plugin_with("any-plugin", Some(accent)),
                Some(t.roles.accent(accent))
            );
        }
        assert_eq!(Accent::named("neon-pink"), None);
        assert_eq!(
            t.roles.plugin_with("custom-user-plugin", None),
            t.roles.plugin("custom-user-plugin")
        );
        assert_eq!(t.roles.plugin_with("", None), None);
    }

    #[hegel::test(test_cases = 100)]
    fn roles_plugin_with_declared_accent_always_overrides_name_hash(
        tc: hegel::TestCase,
    ) {
        use hegel::{Generator, generators as gs};
        use heiko_ui_data::theme::Accent;
        let t = Theme::heiko();
        let name: String = tc.draw(gs::text().max_size(64));
        let accent = tc.draw(gs::optional(
            gs::sampled_from(Accent::ALL.to_vec()).print_as_debug(),
        ));
        match accent {
            Some(declared) => {
                assert_eq!(
                    t.roles.plugin_with(&name, Some(declared)),
                    Some(t.roles.accent(declared))
                );
            }
            None => {
                assert_eq!(
                    t.roles.plugin_with(&name, None),
                    t.roles.plugin(&name)
                );
            }
        }
    }
}

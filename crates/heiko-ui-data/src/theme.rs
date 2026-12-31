//! The design language as plain values (ADR 0055, ADR 0060, ADR 0075):
//! semantic tones and tool kinds, and every color, type size, radius,
//! spacing step and control size the interface uses. `heiko-ui-kit-rune`
//! builds its Rune theme from these, and any other renderer can too, so
//! both draw from one source.
//!
//! - Colors are [`Color`]s, `0xRRGGBBAA`, gathered in [`Palette::HEIKO`].
//! - Type is a [`Type`]: size, weight, line height and face.
//! - Spacing is counted in steps of [`UNIT`]: [`sp_rems`] turns steps
//!   into rems.
//! - Corners come from [`radius`], icons from [`IconSize`], the heights
//!   of buttons and fields from [`control`], and the fixed sizes of the
//!   pieces from [`size`], all in px at the boards' 16 px rem ([`REM`]).

use serde::{Deserialize, Serialize};

/// How something reads: the color a note, a status or a badge takes.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
pub enum Tone {
    #[default]
    #[n(0)]
    Info,
    #[n(1)]
    Warn,
    #[n(2)]
    Danger,
    #[n(3)]
    Good,
    #[n(4)]
    Quiet,
}

impl Tone {
    /// The tone its Luau name says: `good`, `warn`, `bad` or `danger`,
    /// `info`, `quiet` or `neutral`.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "good" => Self::Good,
            "warn" => Self::Warn,
            "bad" | "danger" => Self::Danger,
            "info" => Self::Info,
            "quiet" | "neutral" => Self::Quiet,
            _ => return None,
        })
    }

    /// [`Self::named`], falling back to [`Self::Quiet`] when unknown.
    pub fn from_luau_name(name: &str) -> Self {
        Self::named(name).unwrap_or(Self::Quiet)
    }
}

/// Semantic accent token a plugin declares for its name and notes
/// (ADR 0068). Maps onto the theme's curated palette rather than raw
/// colors so light/dark contrast stays consistent.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "snake_case")]
pub enum Accent {
    #[n(0)]
    Orange,
    #[n(1)]
    Teal,
    #[n(2)]
    Yellow,
    #[n(3)]
    Cyan,
    #[n(4)]
    Blue,
    #[n(5)]
    Sky,
    #[n(6)]
    Purple,
    #[n(7)]
    Green,
}

impl Accent {
    pub const ALL: [Self; 8] = [
        Self::Orange,
        Self::Teal,
        Self::Yellow,
        Self::Cyan,
        Self::Blue,
        Self::Sky,
        Self::Purple,
        Self::Green,
    ];

    /// The accent its name says: `teal`, `orange`, etc.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|accent| accent.name() == name)
    }

    /// Its name, as a plugin declares it in `heiko.toml` or `heiko.plugin`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Orange => "orange",
            Self::Teal => "teal",
            Self::Yellow => "yellow",
            Self::Cyan => "cyan",
            Self::Blue => "blue",
            Self::Sky => "sky",
            Self::Purple => "purple",
            Self::Green => "green",
        }
    }
}

/// What a tool does (ADR 0060). It gives the tool's name its color, and
/// its plugin declares it.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Reads what is there: a file, a listing, a change.
    #[n(0)]
    Look,
    /// Looks for something: grep, find, a memory recall.
    #[n(1)]
    Search,
    /// Changes something: a file, a commit, an issue, a note.
    #[n(2)]
    Change,
    /// Runs something: a command, a script.
    #[n(3)]
    Run,
    /// Reaches outside: the web, an MCP server, a forge.
    #[n(4)]
    Reach,
    /// Speaks with someone: the person, or an agent.
    #[n(5)]
    People,
}

impl ToolKind {
    pub const ALL: [Self; 6] = [
        Self::Look,
        Self::Search,
        Self::Change,
        Self::Run,
        Self::Reach,
        Self::People,
    ];

    /// The kind its name says: `change`.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// Its name, as a plugin declares it: `change`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Look => "look",
            Self::Search => "search",
            Self::Change => "change",
            Self::Run => "run",
            Self::Reach => "reach",
            Self::People => "people",
        }
    }

    /// The kind of one of heiko's own tools, by its name; any MCP
    /// tool reaches. A plugin's tool declares its own.
    pub fn of(tool: &str) -> Option<Self> {
        Some(match tool {
            "read" | "ls" | "image" | "artifact_read" | "vcs_status"
            | "vcs_log" | "vcs_show" | "vcs_diff" | "pending_asks"
            | "scheduled" => Self::Look,
            "grep" | "find" => Self::Search,
            "edit" | "write" | "vcs_commit" | "vcs_describe" | "vcs_new"
            | "vcs_restore" | "vcs_undo" | "vcs_resolve" | "artifact_grant"
            | "artifact_prune" | "schedule" | "unschedule" => Self::Change,
            "exec_command" | "write_stdin" | "codemode" => Self::Run,
            "http" | "notify" => Self::Reach,
            "ask" | "agent_send" => Self::People,
            _ if tool.starts_with("mcp__") => Self::Reach,
            _ => return None,
        })
    }
}

/// The reading face.
pub const SANS: &str = "Instrument Sans";
/// The code face: code, paths, ids, counts and times.
pub const MONO: &str = "JetBrains Mono";

/// Below this width, in px, the window gets the one-column phone layout.
pub const PHONE_MAX_PX: f32 = 720.;
/// Below this width, in px, the desktop layout drops the inspector.
pub const NARROW_MAX_PX: f32 = 1100.;

/// One step of spacing, in px. Every gap, padding and margin is a number
/// of these.
pub const UNIT: f32 = 4.;
/// The px of one rem at the text size the boards are drawn at.
pub const REM: f32 = 16.;

/// `steps` steps of spacing, in rems: `sp_rems(2.)` is half a rem, 8 px
/// at the default rem size. Spacing is in rems, so it grows with the zoom.
pub const fn sp_rems(steps: f32) -> f32 {
    UNIT * steps / REM
}

/// A color as `0xRRGGBBAA`: red, green, blue and alpha, a byte each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Color(u32);

impl Color {
    /// An opaque color from `0xRRGGBB`.
    pub const fn rgb(hex: u32) -> Self {
        Self((hex << 8) | 0xff)
    }

    /// A color from `0xRRGGBBAA`.
    pub const fn rgba(hex: u32) -> Self {
        Self(hex)
    }

    /// Its value as `0xRRGGBBAA`.
    pub const fn hex(self) -> u32 {
        self.0
    }

    pub const fn red(self) -> u8 {
        (self.0 >> 24) as u8
    }

    pub const fn green(self) -> u8 {
        (self.0 >> 16) as u8
    }

    pub const fn blue(self) -> u8 {
        (self.0 >> 8) as u8
    }

    pub const fn alpha(self) -> u8 {
        self.0 as u8
    }
}

/// The interface's colors: [`Palette::HEIKO`].
#[derive(Debug, Clone, PartialEq)]
pub struct Palette<C = Color> {
    /// The content panel's ground, behind the chat and every screen.
    pub bg: C,
    /// The window's own ground: the sidebar, and around the panel.
    pub panel: C,
    /// A session beside its thing.
    pub aside: C,
    /// Cards, the composer, a selected row.
    pub card: C,
    /// Behind code inside a card, darker than the card.
    pub well: C,
    pub raised: C,
    pub selected: C,
    pub border: C,
    pub border_strong: C,
    /// The heavy rule under a section's title.
    pub rule: C,
    /// The thin rule between rows, and the offset behind a stamp.
    pub hairline: C,
    /// The hard offset printed behind the primary action and a selected
    /// option.
    pub offset: C,
    pub text: C,
    /// Titles in the display face, big figures and the wordmark.
    pub bright: C,
    pub text_soft: C,
    pub muted: C,
    pub dim: C,
    pub accent: C,
    /// The accent as text and small marks, light enough to read on the
    /// ground.
    pub accent_text: C,
    pub accent_soft: C,
    pub accent_border: C,
    pub blue: C,
    pub blue_soft: C,
    pub blue_border: C,
    pub green: C,
    pub green_soft: C,
    pub red: C,
    pub red_soft: C,
    pub red_border: C,
    pub added_text: C,
    pub removed_text: C,
    pub scrim: C,
    /// Around the app when it is drawn in a frame (phone preview, fixed
    /// size).
    pub backdrop: C,
    /// A quiet border, softer than [`Self::border`] on raised surfaces.
    pub border_soft: C,
    /// A neutral blue-grey for secondary series in charts.
    pub slate: C,
    /// Bars in a chart that were not picked.
    pub bar_idle: C,
    /// Change ids, in the magenta jj writes them in.
    pub change: C,
    /// Behind a plugin's badge and other small info marks.
    pub info_surface: C,
    /// Behind an informational panel, such as the run plan.
    pub info_panel: C,
    /// Behind and around the body of a blocked call.
    pub danger_surface: C,
    pub danger_edge: C,
    /// Behind what a search matched, inside its line.
    pub match_wash: C,
    /// Behind an added line of a diff.
    pub added_wash: C,
    /// Behind a removed line of a diff.
    pub removed_wash: C,
    /// Around a key hint that sits on the primary action.
    pub key_on_primary: C,
    /// The primary action's fill under the pointer.
    pub primary_hover: C,
    /// The soft shadow under a menu.
    pub shadow: C,
    /// The colors a repository's mark can take.
    pub marks: [C; 6],
    /// A command's terminal, drawn inside its card.
    pub term: TermLook,
    /// How code is colored, by what each part of it is.
    pub syntax: SyntaxColors<C>,
    /// The colors things take by what they are: a running run, a cost,
    /// a tool. A palette's own hues, spread over the interface.
    pub roles: RoleColors<C>,
}

impl<C: Copy> Palette<C> {
    /// Converts every palette color through `f`, preserving `term`.
    pub fn map<D>(&self, f: impl Fn(C) -> D) -> Palette<D> {
        Palette {
            bg: f(self.bg),
            panel: f(self.panel),
            aside: f(self.aside),
            card: f(self.card),
            well: f(self.well),
            raised: f(self.raised),
            selected: f(self.selected),
            border: f(self.border),
            border_strong: f(self.border_strong),
            rule: f(self.rule),
            hairline: f(self.hairline),
            offset: f(self.offset),
            text: f(self.text),
            bright: f(self.bright),
            text_soft: f(self.text_soft),
            muted: f(self.muted),
            dim: f(self.dim),
            accent: f(self.accent),
            accent_text: f(self.accent_text),
            accent_soft: f(self.accent_soft),
            accent_border: f(self.accent_border),
            blue: f(self.blue),
            blue_soft: f(self.blue_soft),
            blue_border: f(self.blue_border),
            green: f(self.green),
            green_soft: f(self.green_soft),
            red: f(self.red),
            red_soft: f(self.red_soft),
            red_border: f(self.red_border),
            added_text: f(self.added_text),
            removed_text: f(self.removed_text),
            scrim: f(self.scrim),
            backdrop: f(self.backdrop),
            border_soft: f(self.border_soft),
            slate: f(self.slate),
            bar_idle: f(self.bar_idle),
            change: f(self.change),
            info_surface: f(self.info_surface),
            info_panel: f(self.info_panel),
            danger_surface: f(self.danger_surface),
            danger_edge: f(self.danger_edge),
            match_wash: f(self.match_wash),
            added_wash: f(self.added_wash),
            removed_wash: f(self.removed_wash),
            key_on_primary: f(self.key_on_primary),
            primary_hover: f(self.primary_hover),
            shadow: f(self.shadow),
            marks: self.marks.map(&f),
            term: self.term.clone(),
            syntax: self.syntax.map(&f),
            roles: self.roles.map(&f),
        }
    }

    /// Deterministic repository mark color by name.
    pub fn mark(&self, name: &str) -> C {
        self.marks[mark_slot(name, self.marks.len())]
    }

    /// Text color for a semantic [`Tone`].
    pub fn tone(&self, tone: Tone) -> C {
        match tone {
            Tone::Info | Tone::Warn => self.accent_text,
            Tone::Danger => self.red,
            Tone::Good => self.added_text,
            Tone::Quiet => self.muted,
        }
    }
}

impl Palette {
    /// heiko's own look (ADR 0075): blue-black grounds, violet for
    /// actions, lime for running, pink for refused, cyan for tools.
    pub const HEIKO: Self = Self {
        bg: Color::rgb(0x12151e),
        panel: Color::rgb(0x0b0d13),
        aside: Color::rgb(0x0f121a),
        card: Color::rgb(0x1b1f2b),
        well: Color::rgb(0x0b0d13),
        raised: Color::rgb(0x232838),
        selected: Color::rgb(0x1b1f2b),
        border: Color::rgb(0x222735),
        border_strong: Color::rgb(0x2b3142),
        rule: Color::rgb(0x2b3142),
        hairline: Color::rgb(0x222735),
        offset: Color::rgba(0x00000000),
        text: Color::rgb(0xf1f3f9),
        bright: Color::rgb(0xf1f3f9),
        text_soft: Color::rgb(0xc2c8d6),
        muted: Color::rgb(0x9aa3b6),
        dim: Color::rgb(0x8c95a8),
        accent: Color::rgb(0x6f5ff0),
        accent_text: Color::rgb(0xa99bff),
        accent_soft: Color::rgba(0x7b6cf23d),
        accent_border: Color::rgba(0x7b6cf280),
        blue: Color::rgb(0xa99bff),
        blue_soft: Color::rgba(0x7b6cf214),
        blue_border: Color::rgb(0x2b3142),
        green: Color::rgb(0xb7e667),
        green_soft: Color::rgba(0x63d6971c),
        red: Color::rgb(0xff7f93),
        red_soft: Color::rgba(0xff7f9312),
        red_border: Color::rgba(0xff7f935c),
        added_text: Color::rgb(0x79dca4),
        removed_text: Color::rgb(0xff7f93),
        scrim: Color::rgba(0x04050899),
        backdrop: Color::rgb(0x05060a),
        border_soft: Color::rgb(0x222735),
        slate: Color::rgb(0x5d6580),
        bar_idle: Color::rgb(0x2b3142),
        change: Color::rgb(0xaaa0ff),
        info_surface: Color::rgb(0x1b1f2b),
        info_panel: Color::rgb(0x1b1f2b),
        danger_surface: Color::rgba(0xff7f9312),
        danger_edge: Color::rgba(0xff7f935c),
        match_wash: Color::rgba(0x86d5e633),
        added_wash: Color::rgba(0x63d6971c),
        removed_wash: Color::rgba(0xff7f931a),
        key_on_primary: Color::rgba(0xffffff47),
        primary_hover: Color::rgb(0x6655e6),
        shadow: Color::rgba(0x0000008c),
        marks: [
            Color::rgb(0x7b6cf2),
            Color::rgb(0x3f8fa0),
            Color::rgb(0x5f8f2a),
            Color::rgb(0xc04a78),
            Color::rgb(0x2f9a68),
            Color::rgb(0x5a6fd0),
        ],
        term: TermLook::HEIKO,
        syntax: SyntaxColors::HEIKO,
        roles: RoleColors::HEIKO,
    };
}

/// Which of `marks` colors a repository named `name` takes, so it keeps
/// its color whatever else is listed. `marks` is more than zero.
pub fn mark_slot(name: &str, marks: usize) -> usize {
    let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    hash as usize % marks
}

/// One color per role, so a palette shows all its hues instead of one
/// accent everywhere. Generic over the color, so a renderer keeps its
/// own color type and the same choices.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoleColors<C> {
    /// A running run, and a call in flight.
    pub live: C,
    /// An item waiting for a person.
    pub waiting: C,
    /// An agent's name.
    pub agent: C,
    /// The model's name.
    pub model: C,
    /// Memory: its notes and what recalls them.
    pub memory: C,
    /// The constitution's rules.
    pub rules: C,
    /// MCP servers.
    pub mcp: C,
    /// The reasoning effort.
    pub reasoning: C,
    /// A branch or bookmark.
    pub branch: C,
    /// The context meter's fill.
    pub meter: C,
    /// Links.
    pub link: C,
    /// Code inline in prose.
    pub code: C,
    /// The primary action's fill, and the text on it.
    pub primary: C,
    pub on_primary: C,
    /// Tools by their kind ([`ToolKind`]).
    pub look: C,
    pub search: C,
    pub change: C,
    pub run: C,
    pub reach: C,
    pub people: C,
}

impl RoleColors<Color> {
    const TOOL: Color = Color::rgb(0x86d5e6);
    const VIOLET: Color = Color::rgb(0xaaa0ff);
    const SOFT: Color = Color::rgb(0xc8cedc);

    pub const HEIKO: Self = Self {
        live: Color::rgb(0xb7e667),
        waiting: Self::VIOLET,
        agent: Self::VIOLET,
        model: Self::SOFT,
        memory: Self::TOOL,
        rules: Self::VIOLET,
        mcp: Self::TOOL,
        reasoning: Self::SOFT,
        branch: Self::SOFT,
        meter: Self::VIOLET,
        link: Self::VIOLET,
        code: Self::TOOL,
        primary: Color::rgb(0x6f5ff0),
        on_primary: Color::rgb(0xffffff),
        // A tool's name is in the one color of what a tool wrote,
        // whatever its kind.
        look: Self::TOOL,
        search: Self::TOOL,
        change: Self::TOOL,
        run: Self::TOOL,
        reach: Self::TOOL,
        people: Self::TOOL,
    };
}

impl<C: Copy> RoleColors<C> {
    /// The same roles in another color type.
    pub fn map<D>(&self, f: impl Fn(C) -> D) -> RoleColors<D> {
        RoleColors {
            live: f(self.live),
            waiting: f(self.waiting),
            agent: f(self.agent),
            model: f(self.model),
            memory: f(self.memory),
            rules: f(self.rules),
            mcp: f(self.mcp),
            reasoning: f(self.reasoning),
            branch: f(self.branch),
            meter: f(self.meter),
            link: f(self.link),
            code: f(self.code),
            primary: f(self.primary),
            on_primary: f(self.on_primary),
            look: f(self.look),
            search: f(self.search),
            change: f(self.change),
            run: f(self.run),
            reach: f(self.reach),
            people: f(self.people),
        }
    }

    /// The color for a plugin-declared semantic [`Accent`] (ADR 0068).
    pub fn accent(&self, accent: Accent) -> C {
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
        declared: Option<Accent>,
    ) -> Option<C> {
        if let Some(accent) = declared {
            return Some(self.accent(accent));
        }
        self.plugin(name)
    }

    /// The color a plugin's name is written in, where it speaks: a
    /// deterministic accent from the theme's plugin palette for any
    /// non-empty plugin name, treating built-in and user plugins alike.
    pub fn plugin(&self, name: &str) -> Option<C> {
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
    pub fn kind(&self, kind: ToolKind) -> C {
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

/// How code is colored ([`crate::syntax`]): one color per kind of part,
/// quiet enough to sit in a card; plain code keeps the color it is set
/// in. Generic over the color, as [`RoleColors`] is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyntaxColors<C> {
    pub keyword: C,
    pub string: C,
    pub escape: C,
    pub comment: C,
    pub function: C,
    pub ty: C,
    pub number: C,
    pub property: C,
    pub attribute: C,
    pub builtin: C,
    pub punctuation: C,
    pub tag: C,
}

impl SyntaxColors<Color> {
    pub const HEIKO: Self = Self {
        keyword: Color::rgb(0xaaa0ff),
        string: Color::rgb(0xa5dba0),
        escape: Color::rgb(0x86d5e6),
        comment: Color::rgb(0x8a92aa),
        function: Color::rgb(0x86d5e6),
        ty: Color::rgb(0x8fc7f0),
        number: Color::rgb(0xf0b890),
        property: Color::rgb(0xc8cedc),
        attribute: Color::rgb(0xd7c58f),
        builtin: Color::rgb(0xff8fb3),
        punctuation: Color::rgb(0x949cb3),
        tag: Color::rgb(0xff8fb3),
    };
}

impl<C: Copy> SyntaxColors<C> {
    /// The same colors in another color type, or changed: faded for
    /// code around a change.
    pub fn map<D>(&self, f: impl Fn(C) -> D) -> SyntaxColors<D> {
        SyntaxColors {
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
    pub fn color(&self, kind: crate::syntax::Kind) -> C {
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
#[derive(Debug, Clone, PartialEq)]
pub struct TermLook {
    /// The 16 colors programs pick by number.
    pub ansi: [Color; 16],
    /// The screen's text and ground, the cursor, the selection and the
    /// scrollbar.
    pub foreground: Color,
    pub background: Color,
    pub cursor: Color,
    pub selection: Color,
    pub scrollbar: Color,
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
    /// A row's height, in the text's sizes.
    pub leading: f32,
    /// Rows a closed screen shows at most.
    pub rows: usize,
}

impl TermLook {
    pub const HEIKO: Self = Self {
        ansi: [
            Color::rgb(0x0b0d13),
            Color::rgb(0xff6f9f),
            Color::rgb(0x63d697),
            Color::rgb(0xd7c58f),
            Color::rgb(0x8fc7f0),
            Color::rgb(0xaaa0ff),
            Color::rgb(0x86d5e6),
            Color::rgb(0xc8cedc),
            Color::rgb(0x4a5268),
            Color::rgb(0xff8fb3),
            Color::rgb(0xb7e667),
            Color::rgb(0xe6d7a3),
            Color::rgb(0xa9d6f5),
            Color::rgb(0xc3bcff),
            Color::rgb(0xa8e3ef),
            Color::rgb(0xf3f5fa),
        ],
        foreground: Color::rgb(0xc8cedc),
        background: Color::rgb(0x0a0c12),
        cursor: Color::rgb(0xf3f5fa),
        selection: Color::rgb(0x2f2a66),
        scrollbar: Color::rgb(0x2a3145),
        border: Color::rgb(0x2a3145),
        divider: Color::rgb(0x1d2230),
        label: Color::rgb(0x949cb3),
        tab: Color::rgb(0x1b2030),
        text: Type::CAPTION.mono(),
        leading: 1.5,
        rows: 12,
    };
}

/// A font weight, on CSS's scale of 100 to 900.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Weight(pub f32);

impl Weight {
    pub const NORMAL: Self = Self(400.);
    pub const MEDIUM: Self = Self(500.);
    pub const SEMIBOLD: Self = Self(600.);
}

/// Font weights, by what they are for.
pub mod weight {
    use super::Weight;

    /// Text that sits inside something heavier and should not be.
    pub const REGULAR: Weight = Weight::NORMAL;
    /// Names and labels that should stand out a little: the current
    /// crumb, a row's title.
    pub const EMPHASIS: Weight = Weight::MEDIUM;
    /// Titles, headings and primary buttons.
    pub const STRONG: Weight = Weight::SEMIBOLD;
}

/// The face a text style is set in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    /// The face of what holds the text: [`SANS`], unless set otherwise.
    Inherited,
    /// [`MONO`]: code, paths, ids, counts and times.
    Mono,
}

/// A text style: size in px, and optionally weight, line height and face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Type {
    pub size: f32,
    pub weight: Option<Weight>,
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

    pub const fn weight(mut self, weight: Weight) -> Self {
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
    /// The paragraph under a big title.
    pub const LEAD: Self = Self::new(15.);
    /// A run's name in its header; a phone's task bar.
    pub const SUBTITLE: Self = Self::new(16.);
    /// The phone's screen titles.
    pub const TITLE: Self = Self::new(17.);
    /// A desktop screen's title.
    pub const HEADING: Self = Self::new(20.);
    /// What the agent said, in the chat.
    pub const PROSE: Self = Self::new(16.5).leading(1.62);
    /// A section's title on a screen.
    pub const SECTION: Self =
        Self::new(16.).weight(Weight::SEMIBOLD).leading(1.3);
    /// A page's or an issue's title.
    pub const PAGE_TITLE: Self =
        Self::new(26.).weight(Weight::SEMIBOLD).leading(1.25);
    /// A measured number set large: a probability, a count.
    pub const FIGURE: Self = Self::new(24.)
        .weight(Weight::MEDIUM)
        .monospace()
        .leading(1.);

    /// What everything on a desktop is set in unless it says otherwise
    /// (`.app`): 13 px on a line of one and a half.
    pub const BASE: Self = Self::new(13.).leading(1.5);
    /// The same on a phone (`.ph`): 14 px.
    pub const BASE_PHONE: Self = Self::new(14.).leading(1.5);
    /// A tool's name, and a word of the composer's sentence.
    pub const TOOL: Self = Self::new(12.5)
        .weight(Weight::MEDIUM)
        .monospace()
        .leading(1.4);
    /// A path or a command beside a tool's name.
    pub const PATH: Self = Self::new(12.5).monospace().leading(1.4);
    /// An id in its name tag.
    pub const NAME: Self = Self::new(12.5)
        .weight(Weight::MEDIUM)
        .monospace()
        .leading(1.);
    /// A count in a badge, and a key in a key hint.
    pub const COUNT: Self = Self::new(11.)
        .weight(Weight::MEDIUM)
        .monospace()
        .leading(1.);
    /// A number that is data: an id, a count of lines, a time.
    pub const NUM: Self = Self::new(12.).monospace();
    /// The sign on an icon button.
    pub const GLYPH: Self = Self::new(13.)
        .weight(Weight::MEDIUM)
        .monospace()
        .leading(1.);
    /// A row of the sidebar, a button, a tab, a crumb.
    pub const CONTROL: Self = Self::new(13.).weight(Weight::MEDIUM);
    /// A pill, a small button, a section's label, a table's heading.
    pub const LABEL: Self = Self::new(12.).weight(Weight::MEDIUM);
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
    pub const BRAND: Self = Self::new(15.).weight(Weight::SEMIBOLD);
    /// A workspace's letter in its square.
    pub const SQUARE: Self = Self::new(11.).weight(Weight::SEMIBOLD);
    /// The person's letter in an avatar or a maker mark.
    pub const INITIAL: Self = Self::new(10.).weight(Weight::SEMIBOLD);
    /// A label of the phone's bottom bar.
    pub const NAV: Self = Self::new(11.).weight(Weight::MEDIUM);
    /// A page's title on a phone.
    pub const PHONE_TITLE: Self = Self::new(21.);
    /// A phone's top bar: the workspace, the open thing.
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

    /// This style with a line height, as a multiple of the size.
    pub const fn leading(mut self, line_height: f32) -> Self {
        self.line_height = Some(line_height);
        self
    }
}

/// What apps and agents are told apart by.
pub mod identity {
    use super::Color;

    /// Light enough for dark writing on them. None of them is a state's color.
    pub const COLORS: [Color; 9] = [
        Color::rgb(0x8edb86),
        Color::rgb(0xa99bff),
        Color::rgb(0x74b2ff),
        Color::rgb(0xff93c4),
        Color::rgb(0x5fd3c1),
        Color::rgb(0x9adcf2),
        Color::rgb(0xe7a6ff),
        Color::rgb(0xff8d92),
        Color::rgb(0xb9b3ff),
    ];

    /// What is written on one of the [`COLORS`].
    pub const INK: Color = Color::rgb(0x11131c);
}

/// Corner radii, in px. The content panel and its cards are rounded a
/// little, controls a little less, and status marks are rounded squares.
pub mod radius {
    /// The tops of chart bars.
    pub const BAR: f32 = 1.5;
    /// Checkboxes, badges, small chips.
    pub const SMALL: f32 = 5.;
    /// Name tags, pills and icon marks.
    pub const TAG: f32 = 6.;
    /// Buttons, inline chips, list rows.
    pub const CONTROL: f32 = 6.;
    /// Fields, cards inside the chat, boxes.
    pub const BOX: f32 = 8.;
    /// Cards that stand on their own, and the content panel.
    pub const LARGE: f32 = 12.;
    /// Panels on task screens.
    pub const CARD: f32 = 10.;
    /// The phone's run cards.
    pub const TILE: f32 = 10.;
    /// The tops of bottom sheets.
    pub const SHEET: f32 = 14.;
    /// The phone preview's frame.
    pub const DEVICE: f32 = 24.;
    /// The selected row of the sidebar.
    pub const SELECTED: f32 = 6.;
    /// The bars of the brand mark.
    pub const BRAND_BAR: f32 = 1.;
    /// The attention dot.
    pub const DOT: f32 = 2.5;
    /// A key hint.
    pub const KEY: f32 = 4.;
    /// A segmented control and a search field.
    pub const SEGMENTED: f32 = 8.;
    /// Fully round, for dots and rings.
    pub const FULL: f32 = 9999.;
}

/// Icon sizes, in px.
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
}

/// The heights of controls, in px.
pub mod control {
    /// Buttons in headers and lists.
    pub const SMALL: f32 = 30.;
    /// Rows you can tap, and small fields.
    pub const MEDIUM: f32 = 36.;
    /// Big buttons and fields; the smallest touch target on a phone.
    pub const LARGE: f32 = 44.;
}

/// The fixed sizes of the pieces, in px, as the boards of ADR 0075 draw
/// them (`docs/design/0075/heiko.css`).
pub mod size {
    /// Nothing: a child that may shrink to no width.
    pub const NONE: f32 = 0.;
    /// A border, a rule, the feed's line.
    pub const LINE: f32 = 1.;
    /// The sidebar's width.
    pub const SIDEBAR: f32 = 236.;
    /// The brand's row and the switcher's row.
    pub const BRAND_ROW: f32 = 32.;
    /// The brand's mark.
    pub const BRAND_MARK: f32 = 20.;
    pub const BRAND_BAR_W: f32 = 10.;
    pub const BRAND_BAR_H: f32 = 2.5;
    /// A workspace's square.
    pub const SQUARE: f32 = 20.;
    /// A small rounded square holding a step's number.
    pub const STEP: f32 = 24.;
    /// The person's avatar.
    pub const AVATAR: f32 = 20.;
    /// Its push down, so it sits on a message's first line.
    pub const AVATAR_DROP: f32 = 11.;
    /// Who made an issue.
    pub const MAKER: f32 = 18.;
    /// The dot of something that waits.
    pub const DOT: f32 = 8.;
    /// An icon button, and one on a phone.
    pub const ICON_BUTTON: f32 = 26.;
    pub const ICON_BUTTON_TOUCH: f32 = 40.;
    /// A sidebar row, and one in a menu.
    pub const ROW: f32 = 27.;
    /// Buttons: small, base, medium, and a phone's answer.
    pub const BUTTON_SMALL: f32 = 24.;
    pub const BUTTON: f32 = 28.;
    pub const BUTTON_MEDIUM: f32 = 30.;
    pub const BUTTON_TOUCH: f32 = 44.;
    /// A badge.
    pub const BADGE: f32 = 18.;
    pub const BADGE_MIN: f32 = 20.;
    /// A pill, one in a table, and one on an issue's card.
    pub const PILL: f32 = 24.;
    pub const PILL_TABLE: f32 = 22.;
    pub const PILL_SMALL: f32 = 20.;
    /// A tab, and one on a phone.
    pub const TAB: f32 = 26.;
    pub const TAB_TOUCH: f32 = 32.;
    /// One choice of a segmented control.
    pub const SEGMENT: f32 = 28.;
    pub const SEGMENT_MIN: f32 = 34.;
    /// The content panel's top bar.
    pub const TOP_BAR: f32 = 42.;
    /// The open tabs above the panel, and one of them.
    pub const TAB_STRIP: f32 = 40.;
    pub const TAB_OPEN: f32 = 32.;
    /// The least height of the new-run composer's field.
    pub const COMPOSER_NEW: f32 = 112.;
    /// The chat's column, and a page's.
    pub const THREAD: f32 = 720.;
    pub const PAGE: f32 = 1000.;
    /// An issue's description: about 64 characters.
    pub const DESCRIPTION: f32 = 656.;
    /// The inbox's list, at its narrowest and widest.
    pub const LIST: f32 = 340.;
    /// The least room what the inbox's open item shows takes beside
    /// the list: with less, it goes under the list.
    pub const INBOX_DETAIL: f32 = 480.;
    pub const LIST_MAX: f32 = 380.;
    /// The properties panel, at its narrowest and widest.
    pub const PROPS: f32 = 280.;
    pub const PROPS_MAX: f32 = 320.;
    /// A property's name column and its row.
    pub const PROP_NAME: f32 = 92.;
    pub const PROP_ROW: f32 = 32.;
    /// A repository's row.
    pub const REPO_ROW: f32 = 30.;
    /// The least a note's title keeps beside its kind, links and age:
    /// with less, as on a phone, they go under it.
    pub const NOTE_TITLE: f32 = 200.;
    /// A feed row, its icon's box, and what hangs under it.
    pub const FEED_ROW: f32 = 30.;
    /// A feed row in a card, as a call's calls are (`.card .ev`).
    pub const FEED_ROW_IN_CARD: f32 = 28.;
    pub const FEED_ICON: f32 = 20.;
    pub const FEED_INDENT: f32 = 32.;
    pub const FEED_INDENT_PHONE: f32 = 30.;
    /// Where the feed's line runs, and how far from its ends.
    pub const FEED_LINE: f32 = 9.5;
    pub const FEED_LINE_INSET: f32 = 8.;
    /// A file's head in a card.
    pub const FILE_HEAD: f32 = 30.;
    /// A line of code in a card, and its number's or sign's column.
    pub const CODE_LINE: f32 = 24.;
    pub const MATCH_GUTTER: f32 = 46.;
    pub const DIFF_GUTTER: f32 = 30.;
    /// A line of output.
    pub const OUTPUT_LINE: f32 = 22.;
    /// A card's foot.
    pub const CARD_FOOT: f32 = 36.;
    /// The room a refusal's reason asks for before it wraps.
    pub const REASON: f32 = 260.;
    /// The violation meter.
    pub const METER: f32 = 220.;
    /// An end card's line before its actions wrap under it.
    pub const END_LINE: f32 = 220.;
    /// The widest an issue's card is beside an inbox item.
    pub const MOVE_CARD: f32 = 420.;
    /// The first row of an end card for several repositories. The
    /// boards draw it as tall as its line over its buttons (22 + 10 + 30
    /// and 16 of padding), with both in its middle.
    pub const END_HEAD: f32 = 78.;
    /// A bar of a measure, and of a calm one.
    pub const BARS: f32 = 12.;
    pub const BARS_CALM: f32 = 8.;
    /// A label under a row of bars.
    pub const BARS_LABEL: f32 = 16.;
    /// A change's row, and one repository's of an end card.
    pub const CHANGE_ROW: f32 = 44.;
    /// A table's heading, row and group row.
    pub const TABLE_HEAD: f32 = 36.;
    pub const TABLE_ROW: f32 = 52.;
    pub const TABLE_GROUP: f32 = 40.;
    /// A rule's row: its name, thresholds and state columns.
    pub const RULE_NAME: f32 = 40.;
    pub const RULE_BARS: f32 = 240.;
    pub const RULE_STATE: f32 = 48.;
    /// A state with its count.
    pub const STATE: f32 = 22.;
    /// A setting's row.
    pub const SETTING_ROW: f32 = 54.;
    /// The search field.
    pub const SEARCH: f32 = 320.;
    pub const SEARCH_HEIGHT: f32 = 34.;
    /// A column of the issues board, and an empty one's box.
    pub const BOARD_COLUMN: f32 = 190.;
    pub const EMPTY_COLUMN: f32 = 72.;
    /// The phone's top bar, its touch targets and its bottom bar.
    pub const PHONE_TOP: f32 = 52.;
    pub const TOUCH: f32 = 44.;
    pub const PHONE_NAV: f32 = 64.;
    /// A switch's track and thumb.
    pub const SWITCH_W: f32 = 34.;
    pub const SWITCH_H: f32 = 20.;
    pub const SWITCH_THUMB: f32 = 14.;
    /// A checkbox, and one on a phone.
    pub const CHECKBOX: f32 = 18.;
    pub const CHECKBOX_TOUCH: f32 = 20.;
    /// A dialog's box.
    pub const DIALOG: f32 = 440.;
    /// A status tile on a phone.
    pub const TILE: f32 = 56.;
    /// One tick of a strip of kinds.
    pub const TICK: f32 = 4.;
    /// The badge of the phone's bottom bar: down from the top, and right
    /// of the middle.
    pub const NAV_BADGE_TOP: f32 = 8.;
    pub const NAV_BADGE_LEFT: f32 = 8.;
    /// The longest line of a screen's subtitle.
    pub const SUBTITLE: f32 = 760.;
    /// The least room a row of bars takes beside other things.
    pub const BARS_MIN: f32 = 96.;
    /// The least room a text field takes beside other things.
    pub const FIELD_MIN: f32 = 192.;
    /// The most room a step's receipt takes of its row.
    pub const RECEIPT: f32 = 160.;
    /// How far under the window's top a plugin's dialog opens.
    pub const DIALOG_TOP: f32 = 72.;
    /// The room a graph's node has for its label, centred on its point.
    pub const GRAPH_NODE: f32 = 120.;
    /// How tall what scrolls is before it does, unless it says.
    pub const SCROLL: f32 = 384.;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luau_tone_names_parse_danger_info_and_unknown_cleanly() {
        assert_eq!(Tone::from_luau_name("good"), Tone::Good);
        assert_eq!(Tone::from_luau_name("warn"), Tone::Warn);
        assert_eq!(Tone::from_luau_name("bad"), Tone::Danger);
        assert_eq!(Tone::from_luau_name("danger"), Tone::Danger);
        assert_eq!(Tone::from_luau_name("info"), Tone::Info);
        assert_eq!(Tone::from_luau_name("quiet"), Tone::Quiet);
        assert_eq!(Tone::from_luau_name("neutral"), Tone::Quiet);
        assert_eq!(Tone::named("other"), None);
        assert_eq!(Tone::from_luau_name("other"), Tone::Quiet);
    }

    #[test]
    fn colors_keep_their_channels_and_rgb_is_opaque() {
        let violet = Color::rgb(0xaaa0ff);
        assert_eq!(violet.hex(), 0xaaa0_ffff);
        assert_eq!(
            (violet.red(), violet.green(), violet.blue(), violet.alpha()),
            (0xaa, 0xa0, 0xff, 0xff)
        );
        let wash = Color::rgba(0x86d5_e633);
        assert_eq!(
            (wash.red(), wash.green(), wash.blue(), wash.alpha()),
            (0x86, 0xd5, 0xe6, 0x33)
        );
    }

    #[test]
    fn spacing_is_counted_in_units_of_a_rem() {
        assert_eq!(sp_rems(0.), 0.);
        assert_eq!(sp_rems(2.), 0.5);
        assert_eq!(sp_rems(4.) * REM, 4. * UNIT);
        const { assert!(PHONE_MAX_PX < NARROW_MAX_PX) };
    }

    #[test]
    fn the_type_scale_grows_and_codes_are_mono() {
        let scale = [
            Type::MICRO,
            Type::CAPTION,
            Type::CODE,
            Type::SMALL,
            Type::BODY,
            Type::LEAD,
            Type::SUBTITLE,
            Type::TITLE,
            Type::HEADING,
        ];
        assert!(scale.windows(2).all(|pair| pair[0].size < pair[1].size));
        assert_eq!(Type::CODE.face, Face::Mono);
        assert_eq!(Type::BODY.mono().face, Face::Mono);
        assert_eq!(Type::BODY.face, Face::Inherited);
    }

    #[test]
    fn titles_are_in_the_reading_face_and_figures_in_the_code_face() {
        for style in [Type::SECTION, Type::PAGE_TITLE] {
            assert_eq!(style.face, Face::Inherited);
            assert_eq!(style.weight, Some(Weight::SEMIBOLD));
        }
        assert_eq!(Type::FIGURE.face, Face::Mono);
        const { assert!(Type::SECTION.size < Type::PAGE_TITLE.size) };
        const { assert!(Type::BODY.size < Type::PROSE.size) };
    }

    #[test]
    fn corners_are_rounded_and_grow_with_what_they_hold() {
        use radius::*;
        let scale = [BAR, SMALL, CONTROL, BOX, CARD, LARGE, SHEET, DEVICE];
        assert!(scale.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(TAG, CONTROL);
        assert_eq!(SELECTED, CONTROL);
    }

    /// WCAG relative luminance of an opaque color.
    fn luminance(color: Color) -> f32 {
        let lin = |byte: u8| {
            let v = f32::from(byte) / 255.;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(color.red())
            + 0.7152 * lin(color.green())
            + 0.0722 * lin(color.blue())
    }

    fn contrast(a: Color, b: Color) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn every_ink_can_be_read_on_every_ground() {
        let p = Palette::HEIKO;
        let grounds = [p.bg, p.panel, p.card, p.raised, p.well];
        let inks = [
            p.text,
            p.bright,
            p.text_soft,
            p.muted,
            p.dim,
            p.accent_text,
            p.green,
            p.red,
            p.roles.code,
            p.roles.live,
            p.added_text,
            p.syntax.comment,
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
        // The primary action's own text, on its fill and hover fill.
        assert!(contrast(p.roles.on_primary, p.roles.primary) >= 4.5);
        assert!(contrast(p.roles.on_primary, p.primary_hover) >= 4.5);
    }

    #[test]
    fn the_grounds_step_up_from_the_window_to_a_raised_surface() {
        let p = Palette::HEIKO;
        let steps = [p.well, p.aside, p.bg, p.card, p.raised];
        assert!(
            steps
                .windows(2)
                .all(|pair| luminance(pair[0]) < luminance(pair[1]))
        );
        assert!(luminance(p.border) < luminance(p.border_strong));
    }

    fn plugin_palette(roles: &RoleColors<Color>) -> [Color; 7] {
        [
            roles.reasoning,
            roles.memory,
            roles.rules,
            roles.mcp,
            roles.look,
            roles.run,
            roles.agent,
        ]
    }

    #[test]
    fn roles_plugin_colors_any_non_empty_plugin_deterministically() {
        let roles = RoleColors::HEIKO;
        assert_eq!(roles.plugin(""), None);
        let a = roles.plugin("custom-user-plugin").unwrap();
        assert_eq!(roles.plugin("custom-user-plugin"), Some(a));
        assert!(plugin_palette(&roles).contains(&a));
    }

    #[hegel::test(test_cases = 100)]
    fn roles_plugin_always_maps_non_empty_names_into_palette(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        let roles = RoleColors::HEIKO;
        let name: String = tc.draw(gs::text().max_size(64));
        match roles.plugin(&name) {
            None => assert!(name.is_empty()),
            Some(color) => {
                assert!(!name.is_empty());
                assert!(plugin_palette(&roles).contains(&color));
                assert_eq!(roles.plugin(&name), Some(color));
            }
        }
    }

    #[test]
    fn roles_plugin_with_prefers_declared_accent_and_falls_back_to_hash() {
        let roles = RoleColors::HEIKO;
        for accent in Accent::ALL {
            assert_eq!(Accent::named(accent.name()), Some(accent));
            assert_eq!(
                roles.plugin_with("any-plugin", Some(accent)),
                Some(roles.accent(accent))
            );
        }
        assert_eq!(Accent::named("neon-pink"), None);
        assert_eq!(
            roles.plugin_with("custom-user-plugin", None),
            roles.plugin("custom-user-plugin")
        );
        assert_eq!(roles.plugin_with("", None), None);
    }

    #[hegel::test(test_cases = 100)]
    fn roles_plugin_with_declared_accent_always_overrides_name_hash(
        tc: hegel::TestCase,
    ) {
        use hegel::{Generator, generators as gs};
        let roles = RoleColors::HEIKO;
        let name: String = tc.draw(gs::text().max_size(64));
        let accent = tc.draw(gs::optional(
            gs::sampled_from(Accent::ALL.to_vec()).print_as_debug(),
        ));
        match accent {
            Some(declared) => assert_eq!(
                roles.plugin_with(&name, Some(declared)),
                Some(roles.accent(declared))
            ),
            None => {
                assert_eq!(roles.plugin_with(&name, None), roles.plugin(&name))
            }
        }
    }

    /// A mark's slot depends on the name alone, and is one of the marks.
    #[hegel::test(test_cases = 100)]
    fn a_marks_slot_is_stable_and_in_range(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let name: String = tc.draw(gs::text().max_size(64));
        let marks = tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
        let slot = mark_slot(&name, marks);
        assert!(slot < marks);
        assert_eq!(mark_slot(&name, marks), slot);
    }
}

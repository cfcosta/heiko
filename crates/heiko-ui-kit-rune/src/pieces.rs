//! Flat-printed UI pieces (ADR 0057 / ADR 0075) in Rune.
//!
//! Each builder takes plain data and a [`Theme`] and returns a Rune [`El`].
//! Callers attach keys, press handlers, and layout placement.

use std::ops::Range;

pub use heiko_ui_data::diff::DiffKind;
use rune::{
    Color,
    Cursor,
    Cycle,
    El,
    LoopSpec,
    Span,
    col,
    el,
    rich,
    row,
    spacer,
    text,
};

use crate::{
    assets::{Icon, State, icon, working_comet_icon, working_track_icon},
    theme::{
        IconSize,
        Theme,
        ToolKind,
        Type,
        Weight,
        radius,
        shadow_menu,
        shadow_ring,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};

// ── Buttons ───────────────────────────────────────────────────────────────────

/// How loud a [`btn`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BtnKind {
    /// The one primary action on a surface: filled violet.
    Primary,
    /// Secondary action: outlined on the card fill.
    Secondary,
    /// Quiet action in a bar or row: no box until hovered.
    Ghost,
    /// Destructive action: outlined, label in pink/red.
    Danger,
}

/// How tall a [`btn`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BtnSize {
    /// In a row or card foot: 24 pt.
    Small,
    /// In a bar: 28 pt (30 pt for primary).
    Base,
    /// On an end card or ask: 30 pt.
    Medium,
    /// Touch target on a phone: 44 pt.
    Touch,
}

/// A flat-printed button.
pub fn btn(
    label: impl Into<String>,
    kind: BtnKind,
    sz: BtnSize,
    t: &Theme,
) -> El {
    btn_with(None, label, None, kind, sz, false, t)
}

/// A disabled button that keeps its real action verb (ADR 0057 / ui-deslop).
pub fn btn_disabled(
    label: impl Into<String>,
    kind: BtnKind,
    sz: BtnSize,
    t: &Theme,
) -> El {
    btn_with(None, label, None, kind, sz, true, t)
}

/// A button with optional leading icon, trailing hint/count, and disabled state.
pub fn btn_with(
    leading: Option<El>,
    label: impl Into<String>,
    trailing: Option<El>,
    kind: BtnKind,
    sz: BtnSize,
    disabled: bool,
    t: &Theme,
) -> El {
    button(
        leading,
        label.into(),
        trailing,
        kind,
        sz,
        Caption::Single { disabled },
        t,
    )
}

pub fn btn_wrapping(
    label: impl Into<String>,
    kind: BtnKind,
    sz: BtnSize,
    t: &Theme,
) -> El {
    button(None, label.into(), None, kind, sz, Caption::Wrapping, t)
}

enum Caption {
    Single { disabled: bool },
    Wrapping,
}

fn button(
    leading: Option<El>,
    label: String,
    trailing: Option<El>,
    kind: BtnKind,
    sz: BtnSize,
    caption: Caption,
    t: &Theme,
) -> El {
    let disabled = matches!(caption, Caption::Single { disabled: true });
    let primary = kind == BtnKind::Primary;
    let style = match sz {
        BtnSize::Small => text_style(Type::LABEL),
        BtnSize::Base | BtnSize::Medium => text_style(Type::CONTROL),
        BtnSize::Touch => text_style(Type::CONTROL.sized(Type::LEAD.size)),
    };
    let ink = match kind {
        BtnKind::Primary => t.roles.on_primary,
        BtnKind::Secondary => t.text,
        BtnKind::Ghost => t.text_soft,
        BtnKind::Danger => t.red,
    };

    let mut button = row()
        .role("button")
        .label(label.clone())
        .center_y()
        .gap(sp(1.75))
        .radius(radius::CONTROL)
        .disabled(disabled);

    let height = match sz {
        BtnSize::Small => size::BUTTON_SMALL,
        BtnSize::Base if !primary => size::BUTTON,
        BtnSize::Base | BtnSize::Medium => size::BUTTON_MEDIUM,
        BtnSize::Touch => size::BUTTON_TOUCH,
    };
    button = match sz {
        BtnSize::Small => button.h(height).px(sp(2.0)),
        BtnSize::Base if primary => button.h(height).pl(sp(3.0)).pr(sp(2.5)),
        BtnSize::Base => button.h(height).px(sp(2.5)),
        BtnSize::Medium => button.h(height).px(sp(3.0)),
        BtnSize::Touch => button.h(height).px(sp(3.0)).justify_center(),
    };

    button = match kind {
        BtnKind::Primary => {
            let b = button.fill(t.accent).border(1.0, t.accent);
            if disabled {
                b
            } else {
                b.hover_fill(t.primary_hover).hover_border(t.primary_hover)
            }
        }
        BtnKind::Secondary => {
            let b = button.fill(t.card).border(1.0, t.border_strong);
            if disabled { b } else { b.hover_fill(t.raised) }
        }
        BtnKind::Ghost => {
            let b = button.border(1.0, Color::TRANSPARENT);
            if disabled { b } else { b.hover_fill(t.card) }
        }
        BtnKind::Danger => {
            let b = button.fill(t.card).border(1.0, t.red_border);
            if disabled {
                b
            } else {
                b.hover_fill(t.red_soft)
            }
        }
    };

    if disabled {
        button = button.opacity(0.45).inert();
    } else {
        button = button.cursor(Cursor::Pointer);
    }

    if let Some(lead) = leading {
        button = button.child(lead);
    }
    let label = text(label).font(style).color(ink);
    button = match caption {
        Caption::Single { .. } => button.child(label),
        Caption::Wrapping => button
            .h_fit()
            .min_h(height)
            .min_w(0.)
            .py(sp(1.0))
            .child(label.wrap_anywhere().shrink()),
    };
    if let Some(trail) = trailing {
        button = button.child(trail);
    }
    button
}

// ── Badges & pills ────────────────────────────────────────────────────────────

/// A count badge. `hot` highlights items needing attention in violet wash.
pub fn badge(count: impl Into<String>, hot: bool, t: &Theme) -> El {
    row()
        .center()
        .min_w(size::BADGE_MIN)
        .h(size::BADGE)
        .px(sp(1.5))
        .radius(radius::TAG)
        .fill(if hot { t.accent_soft } else { t.raised })
        .child(text(count).font(text_style(Type::COUNT)).color(if hot {
            t.accent_text
        } else {
            t.dim
        }))
}

fn pill_frame(t: &Theme) -> El {
    row()
        .center_y()
        .max_w(f32::INFINITY)
        .h(size::PILL)
        .px(sp(2.0))
        .border(1.0, t.border_strong)
        .radius(radius::TAG)
        .hover_fill(t.card)
}

fn pill_label(label: impl Into<String>, ty: Type, t: &Theme) -> El {
    text(label)
        .font(text_style(ty))
        .color(t.text_soft)
        .truncate()
        .shrink()
}

/// A word in a crisp outline: a column, kind of note, or filter.
pub fn pill(label: impl Into<String>, t: &Theme) -> El {
    pill_frame(t).child(pill_label(label, Type::LABEL, t))
}

/// A [`pill`] with a status icon before its label.
pub fn state_pill(state: El, label: impl Into<String>, t: &Theme) -> El {
    pill_frame(t).gap(sp(1.0)).child(state).child(pill_label(
        label,
        Type::LABEL,
        t,
    ))
}

/// A [`pill`] set in monospace: a priority or code token.
pub fn mono_pill(label: impl Into<String>, t: &Theme) -> El {
    pill_frame(t).child(pill_label(label, Type::LABEL.mono(), t))
}

/// An ID in its tag (`is-3f2a`, `R2`).
pub fn name_tag(label: impl Into<String>, t: &Theme) -> El {
    row()
        .center_y()
        .px(sp(2.0))
        .py(sp(1.25))
        .border(1.0, t.border_strong)
        .radius(radius::TAG)
        .child(text(label).font(text_style(Type::NAME)).color(t.text_soft))
}

fn kbd_styled(label: impl Into<String>, border: Color, ink: Color) -> El {
    row()
        .center()
        .px(sp(1.25))
        .py(sp(0.5))
        .border(1.0, border)
        .radius(radius::KEY)
        .child(text(label).font(text_style(Type::COUNT)).color(ink))
}

/// A keyboard shortcut cap (`ctrl n`, `↵`).
pub fn kbd(label: impl Into<String>, t: &Theme) -> El {
    kbd_styled(label, t.border_strong, t.dim)
}

/// A [`kbd`] sitting on a primary button.
pub fn kbd_on(label: impl Into<String>, t: &Theme) -> El {
    kbd_styled(label, t.key_on_primary, t.roles.on_primary)
}

/// The person's avatar: a letter in a violet rounded square.
pub fn avatar(letter: impl Into<String>, t: &Theme) -> El {
    row()
        .center()
        .size(size::AVATAR, size::AVATAR)
        .radius(radius::TAG)
        .fill(t.accent)
        .child(
            text(letter)
                .font(text_style(Type::INITIAL))
                .color(t.roles.on_primary),
        )
}

/// Small status dot in `color` (e.g. violet attention, red conflict, or dirty mark).
pub fn status_dot(color: Color, _t: &Theme) -> El {
    el().size(size::DOT, size::DOT)
        .radius(radius::DOT)
        .fill(color)
}

/// Small violet dot indicating something waits on the user.
pub fn attention_dot(t: &Theme) -> El {
    status_dot(t.accent_text, t)
}

// ── Status icons ──────────────────────────────────────────────────────────────

/// Semantic color for a [`State`] mark.
pub fn status_color(state: State, t: &Theme) -> Color {
    match state {
        State::Working | State::Met | State::ReadyToLand => t.green,
        State::Asks | State::Held | State::Cap => t.accent_text,
        State::Failing | State::Limit => t.red,
        State::Flagged => t.text_soft,
        State::Idle | State::Goal => t.dim,
    }
}

/// A 14 pt status mark in its semantic color.
pub fn status_icon(state: State, t: &Theme) -> El {
    status_icon_in(state, status_color(state, t))
}

/// Full-revolution period (seconds) of [`working_spinner`]'s rotating comet arc.
const WORKING_SPIN_PERIOD: f64 = 0.95;

/// Cosine-eased breathing opacity cycle for [`working_spinner`]'s center core
/// (period = 2× the comet revolution so the pulse feels calm and organic).
const WORKING_CORE_STOPS: &[(f32, f32)] = &[
    (0.000, 0.34),
    (0.125, 0.43),
    (0.250, 0.64),
    (0.375, 0.85),
    (0.500, 0.94),
    (0.625, 0.85),
    (0.750, 0.64),
    (0.875, 0.43),
    (1.000, 0.34),
];

const WORKING_CORE_CYCLE: Cycle = Cycle {
    period: 1.9,
    phase: 0.0,
    stops: WORKING_CORE_STOPS,
    still: 0.72,
    fps: Cycle::DISPLAY_RATE,
};

/// Smooth GPU-driven orbital spinner for live activity (`State::Working`).
///
/// Combines a faint circular track ring, a continuously rotating tapered comet
/// arc (`LoopSpec::rotation`), and a softly breathing center core (`Cycle`).
/// Both animated layers satisfy Rune's loop-only GPU fast path (zero view or
/// layout rebuilds per frame) and settle to a calm pose under reduced motion.
pub fn working_spinner(size: f32, c: Color) -> El {
    let core_size = size * (3.2 / 14.0);
    let core_offset = (size - core_size) * 0.5;
    el().size(size, size)
        .pixel_snap(false)
        .child(
            rune::icon(working_track_icon(), size)
                .absolute(0.0, 0.0)
                .color(c)
                .a11y_hidden(),
        )
        .child(
            rune::icon(working_comet_icon(), size)
                .absolute(0.0, 0.0)
                .color(c)
                .looping(LoopSpec::rotation(WORKING_SPIN_PERIOD))
                .a11y_hidden(),
        )
        .child(
            el().absolute(core_offset, core_offset)
                .size(core_size, core_size)
                .radius(core_size * 0.5)
                .fill(c)
                .cycle(WORKING_CORE_CYCLE)
                .a11y_hidden(),
        )
}

/// A 14 pt status mark in a custom color.
pub fn status_icon_in(state: State, c: Color) -> El {
    match state {
        State::Working => working_spinner(IconSize::BASE.0, c),
        other => rune::icon(other.rune_icon(), IconSize::BASE.0).color(c),
    }
}

/// A status icon paired with a non-zero count.
pub fn state_count(state: State, count: usize, t: &Theme) -> El {
    let mut r = row()
        .center_y()
        .gap(sp(1.75))
        .min_h(size::STATE)
        .child(status_icon(state, t));
    if count > 0 {
        r = r.child(
            text(count.to_string())
                .font(text_style(Type::NUM))
                .color(t.text),
        );
    }
    r
}

// ── Feed & tool rows ──────────────────────────────────────────────────────────

/// How far a card hangs in from the feed's vertical spine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hang {
    /// Under a desktop feed row: 32 pt.
    Feed,
    /// Under a phone feed row: 30 pt.
    Phone,
    /// Not in a feed: 0 pt.
    Flush,
}

impl Hang {
    pub const fn left(self) -> f32 {
        match self {
            Self::Feed => size::FEED_INDENT,
            Self::Phone => size::FEED_INDENT_PHONE,
            Self::Flush => size::NONE,
        }
    }

    pub const fn flush(self) -> bool {
        matches!(self, Self::Flush)
    }

    pub const fn button(self) -> BtnSize {
        match self {
            Self::Phone => BtnSize::Touch,
            Self::Feed | Self::Flush => BtnSize::Medium,
        }
    }
}

/// The line icon of a [`ToolKind`], or [`Icon::Spark`] when unknown.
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

/// The line icon of a tool call by its name and optional [`ToolKind`].
pub fn tool_icon(tool: &str, kind: Option<ToolKind>) -> Icon {
    if tool.contains("memory") {
        return Icon::Note;
    }
    if tool.starts_with("vcs_") {
        return Icon::Branch;
    }
    match tool {
        "read" | "image" | "artifact_read" => return Icon::File,
        "ls" => return Icon::Folder,
        "grep" | "find" => return Icon::Search,
        "edit" | "write" => return Icon::Pencil,
        "exec_command" | "write_stdin" => return Icon::Terminal,
        "codemode" => return Icon::Braces,
        "spawn" | "agent_send" | "wait" => return Icon::SubAgent,
        "ask" => return Icon::Question,
        _ => {}
    }
    tool_kind_icon(kind)
}

/// Quiet 14 pt line icon for a [`feed_row`].
pub fn feed_icon(glyph: Icon, t: &Theme) -> El {
    icon(glyph, IconSize::BASE, t.dim)
}

/// The vertical spine line running behind feed icons.
pub fn feed_line(from_top: bool, t: &Theme) -> El {
    let top = if from_top { 0.0 } else { size::FEED_LINE_INSET };
    el().absolute(size::FEED_LINE, top)
        .w(size::LINE)
        .h_full()
        .fill(t.border_strong)
}

/// A turn of the chat: rows, prose, and cards over a vertical spine line.
pub fn feed(children: Vec<El>, t: &Theme) -> El {
    col()
        .min_w(0.0)
        .w_full()
        .gap(sp(3.5))
        .child(feed_line(false, t))
        .children(children)
}

/// Consecutive feed rows with nothing said between them.
pub fn feed_rows(rows: Vec<El>) -> El {
    col().min_w(0.0).w_full().children(rows)
}

/// A row of the feed holding an icon box on the spine, body, and right receipt.
pub fn feed_row_of(glyph: El, body: El, receipt: Option<El>, t: &Theme) -> El {
    let mut r = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(3.0))
        .min_h(size::FEED_ROW)
        .child(
            row()
                .center()
                .size(size::FEED_ICON, size::FEED_ICON)
                .radius(radius::TAG)
                .fill(t.bg)
                .child(glyph),
        )
        .child(row().grow(1.0).min_w(0.0).child(body));
    if let Some(receipt) = receipt {
        r = r.child(
            row()
                .center_y()
                .shrink()
                .min_w(0.0)
                .gap(sp(2.5))
                .child(receipt),
        );
    }
    r
}

/// A tool call as one feed row: icon, tool verb in mono cyan, subject, and receipt.
pub fn feed_row(
    glyph: El,
    tool: impl Into<String>,
    subject: impl Into<String>,
    is_path: bool,
    receipt: Option<El>,
    t: &Theme,
) -> El {
    let style = if is_path {
        text_style(Type::PATH)
    } else {
        text_style(Type::BASE)
    };
    let subject_el = text(subject)
        .font(style)
        .color(t.text_soft)
        .truncate()
        .shrink();
    feed_row_saying(glyph, tool, subject_el, receipt, t)
}

/// A [`feed_row`] whose subject is an arbitrary [`El`].
pub fn feed_row_saying(
    glyph: El,
    tool: impl Into<String>,
    says: El,
    receipt: Option<El>,
    t: &Theme,
) -> El {
    let body = row()
        .center_y()
        .min_w(0.0)
        .w_full()
        .gap(sp(2.25))
        .child(text(tool).font(text_style(Type::TOOL)).color(t.roles.code))
        .child(row().grow(1.0).min_w(0.0).child(says));
    feed_row_of(glyph, body, receipt, t)
}

/// Agent prose indented from the feed spine.
pub fn feed_said(said: El, compact: bool, _t: &Theme) -> El {
    let indent = if compact {
        size::FEED_INDENT_PHONE
    } else {
        size::FEED_INDENT
    };
    col().min_w(0.0).ml(indent).child(said)
}

/// Indented container under a feed row.
pub fn feed_under(hang: Hang) -> El {
    col().min_w(0.0).ml(hang.left())
}

/// Open tool call card hanging from the spine. `refused` uses pink/red framing.
pub fn feed_card(refused: bool, hang: Hang, t: &Theme) -> El {
    let mut card = col()
        .min_w(0.0)
        .ml(hang.left())
        .radius(radius::BOX)
        .clip_rounded(radius::BOX);
    if !hang.flush() {
        card = card.mt(sp(0.5)).mb(sp(1.0));
    }
    if refused {
        card.fill(t.red_soft).border(1.0, t.red_border)
    } else {
        card.fill(t.card).border(1.0, t.border_strong)
    }
}

/// A file header row inside a card, with optional right-aligned receipt.
pub fn file_head(
    path: impl Into<String>,
    receipt: Option<String>,
    first: bool,
    t: &Theme,
) -> El {
    let mut head = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(2.5))
        .min_h(size::FILE_HEAD)
        .px(sp(3.0))
        .fill(t.raised)
        .border_sides([if first { 0.0 } else { 1.0 }, 0.0, 1.0, 0.0], t.border)
        .child(
            text(path)
                .font(text_style(Type::CODE.leading(1.0)))
                .color(t.text_soft)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    if let Some(receipt) = receipt {
        head = head
            .child(text(receipt).font(text_style(Type::CAPTION)).color(t.dim));
    }
    head
}

/// Builds washed [`Span`]s for search match byte ranges, clamping safely to char boundaries.
pub fn wash_spans(
    line: &str,
    ranges: &[Range<usize>],
    ink: Color,
    wash: Color,
) -> Vec<Span> {
    let floor = |at: usize| {
        let mut at = at.min(line.len());
        while !line.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let mut marked: Vec<(usize, usize)> = ranges
        .iter()
        .map(|r| (floor(r.start), floor(r.end)))
        .collect();
    marked.sort_unstable();
    let mut spans = Vec::new();
    let mut at = 0;
    for (start, end) in marked {
        let start = start.max(at);
        if start >= end {
            continue;
        }
        spans.push(Span::new(start, end).color(ink).bg(wash, 1.0));
        at = end;
    }
    spans
}

/// A grep match line: line number gutter + selectable mono text with match wash.
pub fn match_line(
    number: u32,
    line: &str,
    ranges: &[Range<usize>],
    t: &Theme,
) -> El {
    let spans = wash_spans(line, ranges, t.text, t.match_wash);
    let code_style = text_style(Type::CODE).lh(size::CODE_LINE);
    row()
        .w_full()
        .min_w(0.0)
        .min_h(size::CODE_LINE)
        .center_y()
        .child(
            row()
                .w(size::MATCH_GUTTER)
                .pr(sp(3.5))
                .justify_end()
                .child(text(number.to_string()).font(code_style).color(t.dim)),
        )
        .child(
            rich(line.to_owned(), spans)
                .font(code_style)
                .color(t.text)
                .selectable(true)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// A diff line with `+` / `−` / context sign and optional green/pink wash.
pub fn diff_line(kind: DiffKind, line: &str, t: &Theme) -> El {
    let (sign, sign_ink, wash) = match kind {
        DiffKind::Added => ("+", t.added_text, Some(t.added_wash)),
        DiffKind::Removed => ("\u{2212}", t.red, Some(t.removed_wash)),
        DiffKind::Context => ("", t.dim, None),
    };
    let code_style = text_style(Type::CODE).lh(size::CODE_LINE);
    let mut r = row()
        .w_full()
        .min_w(0.0)
        .min_h(size::CODE_LINE)
        .center_y()
        .child(
            row()
                .w(size::DIFF_GUTTER)
                .justify_center()
                .child(text(sign).font(code_style).color(sign_ink)),
        )
        .child(
            text(line.to_owned())
                .font(code_style)
                .color(t.text)
                .selectable(true)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    if let Some(bg) = wash {
        r = r.fill(bg);
    }
    r
}

/// Tone of a command output line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputLook {
    Plain,
    Bad,
    Dim,
}

/// A single truncated mono line of command output.
pub fn output_line(line: &str, look: OutputLook, t: &Theme) -> El {
    let ink = match look {
        OutputLook::Plain => t.text_soft,
        OutputLook::Bad => t.red,
        OutputLook::Dim => t.dim,
    };
    row()
        .w_full()
        .min_w(0.0)
        .min_h(size::OUTPUT_LINE)
        .px(sp(3.5))
        .center_y()
        .child(
            text(line.to_owned())
                .font(text_style(Type::CODE).lh(size::OUTPUT_LINE))
                .color(ink)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// A card footer with facts on the left and actions on the right.
pub fn card_foot(
    facts: Vec<El>,
    actions: Vec<El>,
    refused: bool,
    t: &Theme,
) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(sp(2.0))
        .min_h(size::CARD_FOOT)
        .py(sp(1.0))
        .pr(sp(3.0))
        .pl(sp(3.5))
        .border_sides(
            [1.0, 0.0, 0.0, 0.0],
            if refused { t.red_border } else { t.border },
        )
        .children(facts)
        .child(spacer())
        .child(row().flex_wrap().gap(sp(2.0)).children(actions))
}

fn underlined_link(
    label: impl Into<String>,
    style: rune::TextStyle,
    ink: Color,
    t: &Theme,
) -> El {
    row()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border_strong)
        .cursor(Cursor::Pointer)
        .child(text(label).font(style).color(ink))
}

/// An underlined rule name cited by a refusal.
pub fn rule_link(label: impl Into<String>, t: &Theme) -> El {
    underlined_link(
        label,
        text_style_weighted(Type::BASE.leading(1.3), Weight::MEDIUM),
        t.text,
        t,
    )
}

/// A quiet underlined disclosure link (e.g. `Earlier steps`).
pub fn more_link(label: impl Into<String>, t: &Theme) -> El {
    underlined_link(label, text_style(Type::BASE.leading(1.3)), t.dim, t)
}

/// A refused tool call card: attempted command in a dark well, rule + reason, optional meter.
pub fn refusal_card(
    tried: &str,
    rule_el: El,
    reason: impl Into<String>,
    meter: Option<El>,
    hang: Hang,
    stacked: bool,
    t: &Theme,
) -> El {
    let reason_col = col()
        .items_start()
        .min_w(0.0)
        .grow(1.0)
        .gap(sp(0.5))
        .child(rule_el)
        .child(
            text(reason)
                .font(text_style(Type::BODY))
                .color(t.text)
                .wrap()
                .selectable(true),
        );

    let mut why = if stacked {
        col().gap(sp(3.0)).px(sp(3.5)).pt(sp(2.5)).pb(sp(3.5))
    } else {
        row()
            .flex_wrap()
            .items_end()
            .gap(sp(4.0))
            .px(sp(3.5))
            .pt(sp(3.0))
            .pb(sp(3.5))
    };
    why = why.child(reason_col);
    if let Some(meter_el) = meter {
        why = why.child(if stacked {
            col().min_w(0.0).w_full().child(meter_el)
        } else {
            col().w(size::METER).shrink().child(meter_el)
        });
    }

    feed_card(true, hang, t)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .px(sp(3.0))
                .py(sp(2.25))
                .fill(t.well)
                .border_sides([0.0, 0.0, 1.0, 0.0], t.red_border)
                .child(
                    text(tried.to_owned())
                        .font(text_style(Type::CODE.leading(1.5)))
                        .color(t.text_soft)
                        .selectable(true)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        )
        .child(why)
}

/// A question card waiting on user input.
pub fn ask_card(
    question: impl Into<String>,
    answers: Vec<El>,
    hang: Hang,
    stacked: bool,
    t: &Theme,
) -> El {
    let answer_box = if stacked {
        col().gap(sp(2.0)).children(answers)
    } else {
        row().flex_wrap().gap(sp(2.0)).children(answers)
    };
    let mut card = col()
        .min_w(0.0)
        .ml(hang.left())
        .gap(sp(3.5))
        .padding(sp(4.0))
        .fill(t.blue_soft)
        .border(1.0, t.accent_border)
        .radius(radius::LARGE);
    if !hang.flush() {
        card = card.mt(sp(0.5)).mb(sp(1.0));
    }
    card.child(
        text(question)
            .font(text_style(Type::QUESTION))
            .color(t.text)
            .wrap(),
    )
    .child(answer_box)
}

/// A user's message box in the transcript.
pub fn message_box(content: impl Into<String>, t: &Theme) -> El {
    col()
        .min_w(0.0)
        .px(sp(3.5))
        .py(sp(2.5))
        .fill(t.raised)
        .border(1.0, t.border_strong)
        .radius(radius::LARGE)
        .child(
            text(content)
                .font(text_style(Type::MESSAGE))
                .color(t.text)
                .wrap()
                .selectable(true),
        )
}

/// A user's message row: avatar + [`message_box`].
pub fn you_message(
    letter: impl Into<String>,
    content: impl Into<String>,
    t: &Theme,
) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .items_start()
        .gap(sp(3.0))
        .child(avatar(letter, t).mt(size::AVATAR_DROP))
        .child(message_box(content, t).grow(1.0))
}

/// Added and removed line counts (`+3 −1`).
pub fn change_counts(added: usize, removed: usize, t: &Theme) -> El {
    row()
        .center_y()
        .gap(sp(2.0))
        .child(
            text(format!("+{added}"))
                .font(text_style(Type::NUM))
                .color(t.added_text),
        )
        .child(
            text(format!("\u{2212}{removed}"))
                .font(text_style(Type::NUM))
                .color(t.red),
        )
}

// ── Sidebar ───────────────────────────────────────────────────────────────────

/// The 244 pt sidebar column on the window's ground.
pub fn sidebar(t: &Theme) -> El {
    col()
        .w(size::SIDEBAR)
        .h_full()
        .pt(sp(3.0))
        .pr(sp(2.0))
        .pb(sp(2.5))
        .pl(sp(3.0))
        .fill(t.panel)
}

/// Footer pushed to the bottom of the sidebar.
pub fn side_foot() -> El {
    col().pt(sp(4.0))
}

/// Heiko's mark: violet rounded square holding two horizontal bars.
pub fn brand_mark(t: &Theme) -> El {
    let bar = || {
        el().size(size::BRAND_BAR_W, size::BRAND_BAR_H)
            .radius(radius::BRAND_BAR)
            .fill(t.roles.on_primary)
    };
    col()
        .center()
        .gap(sp(0.75))
        .size(size::BRAND_MARK, size::BRAND_MARK)
        .radius(radius::TAG)
        .fill(t.accent)
        .child(bar())
        .child(bar())
}

/// Heiko's mark and wordmark at the top of the sidebar.
pub fn brand(t: &Theme) -> El {
    row()
        .w_full()
        .center_y()
        .justify_start()
        .gap(sp(2.25))
        .h(size::BRAND_ROW)
        .px(sp(2.5))
        .mb(sp(1.5))
        .child(brand_mark(t))
        .child(text("heiko").font(text_style(Type::BRAND)).color(t.text))
}

/// Visual state of a project square in the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SquareLook {
    Current,
    Dim,
    Waiting,
    Filled,
}

/// A project's initials square.
pub fn project_square(
    letters: impl Into<String>,
    look: SquareLook,
    t: &Theme,
) -> El {
    let (bg, fg) = match look {
        SquareLook::Current => (t.raised, t.text),
        SquareLook::Dim => (t.raised, t.text_soft),
        SquareLook::Waiting => (t.accent_soft, t.accent_text),
        SquareLook::Filled => (t.accent, t.roles.on_primary),
    };
    let mut sq = row()
        .center()
        .size(size::SQUARE, size::SQUARE)
        .radius(radius::TAG)
        .fill(bg)
        .child(text(letters).font(text_style(Type::SQUARE)).color(fg));
    if look == SquareLook::Current {
        sq = sq.box_shadow(shadow_ring(t.accent_text));
    }
    sq
}

/// A sidebar navigation or run row.
pub fn side_row(
    leading: Option<El>,
    label: impl Into<String>,
    trailing: Option<El>,
    selected: bool,
    t: &Theme,
) -> El {
    let ink = if selected { t.text } else { t.text_soft };
    let mut r = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(2.25))
        .h(size::ROW)
        .px(sp(2.0))
        .radius(radius::SELECTED)
        .cursor(Cursor::Pointer);
    r = if selected {
        r.fill(t.card)
    } else {
        r.hover_fill(t.bg)
    };
    if let Some(lead) = leading {
        r = r.child(lead);
    }
    r = r.child(
        text(label)
            .font(text_style(Type::CONTROL))
            .color(ink)
            .truncate()
            .grow(1.0)
            .min_w(0.0),
    );
    if let Some(trail) = trailing {
        r = r.child(trail);
    }
    r
}

/// A touch-sized sidebar row (44 pt) for phone screens.
pub fn touch_row(
    leading: Option<El>,
    label: impl Into<String>,
    trailing: Option<El>,
    selected: bool,
    t: &Theme,
) -> El {
    side_row(leading, label, trailing, selected, t).h(size::TOUCH)
}

/// A menu row (32 pt).
pub fn menu_row(
    leading: Option<El>,
    label: impl Into<String>,
    trailing: Option<El>,
    selected: bool,
    t: &Theme,
) -> El {
    side_row(leading, label, trailing, selected, t).h(size::MENU_ROW)
}

/// Quiet metadata text at the right end of a sidebar row.
pub fn row_meta(label: impl Into<String>, t: &Theme) -> El {
    text(label)
        .font(text_style_weighted(Type::CAPTION, Weight::NORMAL))
        .color(t.dim)
}

/// Violet attention text at the right end of a sidebar row.
pub fn row_need(label: impl Into<String>, t: &Theme) -> El {
    text(label)
        .font(text_style(Type::LABEL))
        .color(t.accent_text)
}

/// A quiet section label in the sidebar (`Runs`, `Project`).
pub fn side_section(label: impl Into<String>, t: &Theme) -> El {
    row()
        .mt(sp(4.5))
        .mb(sp(1.0))
        .px(sp(2.0))
        .child(text(label).font(text_style(Type::LABEL)).color(t.dim))
}

/// Indented fork rows under a parent run in the sidebar.
pub fn side_tree(rows: Vec<El>, t: &Theme) -> El {
    col()
        .ml(sp(3.5))
        .pl(sp(1.75))
        .border_sides([0.0, 0.0, 0.0, 1.0], t.border_strong)
        .children(rows)
}

/// Floating switcher menu box.
pub fn switcher_menu(rows: Vec<El>, t: &Theme) -> El {
    col()
        .w(size::MENU)
        .padding(sp(1.5))
        .fill(t.raised)
        .border(1.0, t.border_strong)
        .radius(radius::LARGE)
        .box_shadow(shadow_menu(t))
        .children(rows)
}

// ── Content panel & layout ────────────────────────────────────────────────────

/// The main rounded content panel beside the sidebar.
pub fn content_panel(t: &Theme) -> El {
    col()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .my(sp(2.0))
        .mr(sp(2.0))
        .fill(t.bg)
        .border(1.0, t.border)
        .radius(radius::LARGE)
        .clip_rounded(radius::LARGE)
}

/// The top bar inside [`content_panel`].
pub fn top_bar(t: &Theme) -> El {
    row()
        .w_full()
        .flex_wrap()
        .center_y()
        .gap(sp(3.0))
        .min_h(size::TOP_BAR)
        .py(sp(1.5))
        .pr(sp(3.5))
        .pl(sp(5.5))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
}

/// Right-aligned action cluster in a top bar.
pub fn bar_actions(actions: Vec<El>) -> El {
    row().flex_wrap().center_y().gap(sp(1.0)).children(actions)
}

/// Breadcrumb trail in a top bar.
pub fn crumbs(leading: Option<El>, path: &[String], t: &Theme) -> El {
    let last = path.len().saturating_sub(1);
    let mut r = row().center_y().min_w(0.0).gap(sp(2.0));
    if let Some(lead) = leading {
        r = r.child(lead);
    }
    let mut trail = row().center_y().min_w(0.0);
    for (i, part) in path.iter().enumerate() {
        let ink = if i == last { t.text } else { t.dim };
        trail = trail.child(
            text(part.clone())
                .font(text_style(Type::CONTROL))
                .color(ink)
                .truncate()
                .shrink(),
        );
        if i < last {
            trail = trail.child(
                text("  /  ").font(text_style(Type::CONTROL)).color(t.dim),
            );
        }
    }
    r.child(trail)
}

/// Centered page column (max 1000 pt).
pub fn page_column() -> El {
    col()
        .w_full()
        .max_w(size::PAGE)
        .pt(sp(5.0))
        .px(sp(6.0))
        .pb(sp(8.0))
}

/// Centered chat column (max 720 pt).
pub fn thread_column() -> El {
    col()
        .grow(1.0)
        .w_full()
        .max_w(size::THREAD)
        .min_w(0.0)
        .gap(sp(5.0))
}

/// Page or issue title.
pub fn page_title(label: impl Into<String>, compact: bool, t: &Theme) -> El {
    let style = if compact {
        Type::PAGE_TITLE.sized(Type::PHONE_TITLE.size)
    } else {
        Type::PAGE_TITLE
    };
    text(label).font(text_style(style)).color(t.text).wrap()
}

/// Issue description paragraph.
pub fn description(label: impl Into<String>, t: &Theme) -> El {
    col().max_w(size::DESCRIPTION).child(
        text(label)
            .font(text_style(Type::DESCRIPTION))
            .color(t.text_soft)
            .wrap(),
    )
}

/// Quiet sub-heading over a group.
pub fn sub_heading(label: impl Into<String>, t: &Theme) -> El {
    text(label).font(text_style(Type::CONTROL)).color(t.dim)
}

/// Section title on a page.
pub fn section_title(label: impl Into<String>, t: &Theme) -> El {
    row()
        .mt(sp(7.5))
        .mb(sp(1.5))
        .child(text(label).font(text_style(Type::SECTION)).color(t.text))
}

/// Right-hand properties panel.
pub fn prop_panel(groups: Vec<El>, t: &Theme) -> El {
    col()
        .grow(1.0)
        .max_w(size::PROPS_MAX)
        .min_w(0.0)
        .gap(sp(5.5))
        .padding(sp(4.5))
        .border_sides([0.0, 0.0, 0.0, 1.0], t.border)
        .children(groups)
}

/// Property row with a 92 pt name column and value.
pub fn prop_row(name: impl Into<String>, value: El, t: &Theme) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .min_h(size::PROP_ROW)
        .child(
            row()
                .w(size::PROP_NAME)
                .child(text(name).font(text_style(Type::BASE)).color(t.dim)),
        )
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .gap(sp(1.75))
                .child(value),
        )
}

// ── Composer ──────────────────────────────────────────────────────────────────

/// Which composer variant is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComposerLook {
    Run,
    New,
    Phone,
}

/// Underlined interactive word in the composer sentence (model, branch, issue).
pub fn word(label: impl Into<String>, t: &Theme) -> El {
    row()
        .pb(size::LINE)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.accent_text)
        .cursor(Cursor::Pointer)
        .child(text(label).font(text_style(Type::TOOL)).color(t.text))
}

/// One fragment of the composer's sentence.
pub enum Phrase {
    Said(String),
    Word(El),
}

/// Wrapping sentence under a composer ("in heiko-agent from main with ...").
pub fn with_sentence(parts: impl IntoIterator<Item = Phrase>, t: &Theme) -> El {
    row()
        .flex_wrap()
        .center_y()
        .min_w(0.0)
        .gap(sp(2.0))
        .children(parts.into_iter().map(|part| match part {
            Phrase::Said(s) => {
                text(s).font(text_style(Type::SMALL)).color(t.dim)
            }
            Phrase::Word(w) => w,
        }))
}

/// Flat-printed composer frame holding input, sentence, icon hints, and submit actions.
pub fn composer_shell(
    input: El,
    sentence: El,
    hints: Vec<El>,
    actions: Vec<El>,
    look: ComposerLook,
    t: &Theme,
) -> El {
    let new = look == ComposerLook::New;
    let mut shell = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(2.5))
        .fill(t.card)
        .border(1.0, t.border_strong)
        .radius(radius::BUBBLE);

    shell = match look {
        ComposerLook::Run => shell
            .mt(sp(5.5))
            .mb(sp(5.0))
            .pt(sp(3.5))
            .pr(sp(3.0))
            .pb(sp(3.0))
            .pl(sp(4.0)),
        ComposerLook::New => shell
            .mb(sp(5.0))
            .pt(sp(4.5))
            .pr(sp(3.5))
            .pb(sp(3.5))
            .pl(sp(5.0)),
        ComposerLook::Phone => shell
            .my(sp(3.0))
            .pt(sp(3.5))
            .pr(sp(3.0))
            .pb(sp(3.0))
            .pl(sp(4.0)),
    };

    let hints_row = row().gap(sp(1.5)).children(hints);
    let mut footer = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(sp(1.5));
    if new {
        footer = footer
            .child(col().w_full().min_w(0.0).mb(sp(2.0)).child(sentence))
            .child(hints_row)
            .child(spacer())
            .children(actions);
    } else {
        footer = footer
            .child(row().min_w(0.0).child(sentence))
            .child(spacer())
            .child(hints_row.mr(sp(2.0)))
            .children(actions);
    }

    shell
        .child(col().w_full().min_w(0.0).child(input))
        .child(footer)
}

#[cfg(test)]
mod tests {
    use rune::{Cx, El, Env, Runtime, row};

    use super::*;

    #[test]
    fn non_hot_badge_renders_raised_pill_fill() {
        fn badge_view(_: &(), _: &mut Cx<()>) -> El {
            let t = Theme::heiko();
            row()
                .items_start()
                .child(badge("3", false, &t).key("badge"))
        }

        let mut rt =
            Runtime::new((), badge_view, (80.0, 40.0), Env::new(true, 1.0));
        crate::assets::register_fonts(&mut rt);
        rt.frame(0.0);
        let (_, _, rgba) = rt
            .capture_subtree_pixels("badge")
            .unwrap()
            .to_rgba()
            .unwrap();
        let opaque = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 200)
            .count();
        assert!(
            opaque * 2 > rgba.len() / 4,
            "non-hot badge should have a filled raised pill background"
        );
    }
}

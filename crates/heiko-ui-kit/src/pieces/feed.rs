//! The chat as a feed: one row for each tool call on the turn's line,
//! cards under the rows that are open, what the agent said between
//! them, and the cards a run ends on.

use std::ops::Range;

use gpui::{
    AnyElement,
    Div,
    Hsla,
    SharedString,
    StyledText,
    TextRun,
    div,
    prelude::*,
};
pub use heiko_ui_data::diff::DiffKind;

use super::{Hang, avatar, probed};
use crate::{
    assets::Icon,
    components::icon,
    select::selectable,
    theme::{Design as _, IconSize, Theme, Type, radius, size, sp, weight},
};

/// A turn of the chat (`.feed`): its rows, prose and cards one under the
/// other, on a thin line that runs down behind the rows' icons.
pub fn feed(children: Vec<AnyElement>, t: &Theme) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .min_w(size::NONE)
        .gap(sp(3.5))
        .child(
            div()
                .absolute()
                .left(size::FEED_LINE)
                .top(size::FEED_LINE_INSET)
                .bottom(size::FEED_LINE_INSET)
                .w(size::LINE)
                .bg(t.border_strong),
        )
        .children(children)
}

/// Rows that follow each other with nothing said between them (`.evs`),
/// and the cards under them.
pub fn feed_rows(rows: Vec<AnyElement>) -> Div {
    div().relative().flex().flex_col().children(rows)
}

/// A row of the feed holding anything (`.ev`): an icon in its box on
/// the line, a body, and a receipt at the right.
pub fn feed_row_of(
    icon: impl IntoElement,
    body: impl IntoElement,
    receipt: Option<AnyElement>,
    t: &Theme,
) -> Div {
    div()
        .relative()
        .flex()
        .items_center()
        .gap(sp(3.))
        .min_h(size::FEED_ROW)
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(size::FEED_ICON)
                .rounded(radius::TAG)
                // The panel's ground, so the line stops at the box.
                .bg(t.bg)
                .text_color(t.dim)
                .child(icon),
        )
        .child(div().flex_1().min_w(size::NONE).child(body))
        .children(receipt.map(|receipt| {
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .gap(sp(2.5))
                .typeset(Type::CAPTION)
                .text_color(t.dim)
                .whitespace_nowrap()
                .child(receipt)
        }))
}

/// A tool call as one row (`.ev`): its icon, the tool's name in the
/// code face and the tool color, its subject cut with an ellipsis, and
/// its receipt (a count, a state, a button). `path` sets the subject in
/// the code face: a path, a pattern, a command (`.ev .path`).
pub fn feed_row(
    icon: impl IntoElement,
    tool: impl Into<SharedString>,
    subject: impl Into<SharedString>,
    path: bool,
    receipt: Option<AnyElement>,
    t: &Theme,
) -> Div {
    let subject = div()
        .truncate()
        .when(path, |subject| subject.typeset(Type::PATH))
        .child(subject.into());
    feed_row_saying(icon, tool, subject, receipt, t)
}

/// A [`feed_row`] whose subject is anything: marked-up words, a
/// plugin's note. It keeps the row's shape: the name in the code face,
/// then what it says, in the quiet color.
pub fn feed_row_saying(
    icon: impl IntoElement,
    tool: impl Into<SharedString>,
    says: impl IntoElement,
    receipt: Option<AnyElement>,
    t: &Theme,
) -> Div {
    let tool = tool.into();
    let body = div()
        .flex()
        .items_baseline()
        .min_w(size::NONE)
        .gap(sp(2.25))
        .child(
            div()
                .flex_shrink_0()
                .typeset(Type::TOOL)
                .text_color(t.roles.code)
                .whitespace_nowrap()
                .child(tool.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w(size::NONE)
                .text_color(t.text_soft)
                .child(says),
        );
    probed(feed_row_of(icon, body, receipt, t), "step", &tool)
}

/// The line icon of a tool's row, from its name and what it does: a
/// note for memory, a file for a read, a folder for a listing, a
/// The line icon of a [`ToolKind`](crate::theme::ToolKind), or
/// [`Icon::Spark`] when none is known.
pub fn tool_kind_icon(kind: Option<crate::theme::ToolKind>) -> Icon {
    match kind {
        Some(crate::theme::ToolKind::Look) => Icon::File,
        Some(crate::theme::ToolKind::Search) => Icon::Search,
        Some(crate::theme::ToolKind::Change) => Icon::Pencil,
        Some(crate::theme::ToolKind::Run) => Icon::Terminal,
        Some(crate::theme::ToolKind::Reach) => Icon::External,
        Some(crate::theme::ToolKind::People) => Icon::Chat,
        None => Icon::Spark,
    }
}

/// The line icon of a tool call (`.ev .i`, ADR 0074): a file for a
/// read, a folder for a listing, a magnifier for a search, a pencil for
/// a change, a terminal for a command, a branch for version control.
pub fn tool_icon(tool: &str, kind: Option<crate::theme::ToolKind>) -> Icon {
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
        // A script that calls tools.
        "codemode" => return Icon::Braces,
        "spawn" | "agent_send" | "wait" => return Icon::SubAgent,
        "ask" => return Icon::Question,
        _ => {}
    }
    tool_kind_icon(kind)
}

/// A line icon for a [`feed_row`], in the quiet color the feed draws
/// them in.
pub fn feed_icon(glyph: Icon, t: &Theme) -> gpui::Svg {
    icon(glyph, IconSize::BASE, t.dim)
}

/// What the agent said between its calls (`.say.in`), in from the line.
/// `code` spans are in the tool color with no box. `compact` is the
/// phone's size.
pub fn feed_prose(text: &str, compact: bool, t: &Theme) -> Div {
    feed_said(crate::prose::rich(text, t.text, t), compact, t)
}

/// [`feed_prose`] for words drawn already: a reply as Markdown.
pub fn feed_said(said: impl IntoElement, compact: bool, t: &Theme) -> Div {
    let words = div().min_w(size::NONE).text_color(t.text);
    if compact {
        words
            .ml(size::FEED_INDENT_PHONE)
            .typeset(Type::PROSE.sized(Type::SUBTITLE.size).leading(1.55))
    } else {
        words.ml(size::FEED_INDENT).typeset(Type::PROSE)
    }
    .child(said)
}

/// The turn's line (`.feed::before`), for a chat drawn one item at a
/// time: put it in a `relative` box around an item and it runs down
/// behind the item's icon. `from_top` starts it at the box's top, to
/// join the item above; else it starts where the first icon does.
pub fn feed_line(from_top: bool, t: &Theme) -> Div {
    div()
        .absolute()
        .left(size::FEED_LINE)
        .top(if from_top {
            size::NONE
        } else {
            size::FEED_LINE_INSET
        })
        .bottom(size::NONE)
        .w(size::LINE)
        .bg(t.border_strong)
}

/// Something under a feed row that is not a card: in from the line as
/// a card is.
pub fn feed_under(hang: Hang) -> Div {
    div().flex().flex_col().min_w(size::NONE).ml(hang.left())
}

/// What a call shows when it is open (`.card`): matches by file, a
/// diff, output. `refused` is the card of a call a rule refused, or one
/// that failed (`.card.no`).
pub fn feed_card(refused: bool, hang: Hang, t: &Theme) -> Div {
    let card = div()
        .flex()
        .flex_col()
        .min_w(size::NONE)
        .ml(hang.left())
        .border_1()
        .rounded(radius::BOX)
        .overflow_hidden();
    let card = if hang.flush() {
        card
    } else {
        card.mt(sp(0.5)).mb(sp(1.))
    };
    if refused {
        card.border_color(t.red_border).bg(t.red_soft)
    } else {
        card.border_color(t.border_strong).bg(t.card)
    }
}

/// The calls a call made, in its card (`.card .evs`): each an ordinary
/// feed row, made [`in_card`].
pub fn card_rows(rows: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w(size::NONE)
        .pt(sp(1.))
        .pb(sp(1.))
        .pl(sp(2.5))
        .pr(sp(3.))
        .children(rows)
}

/// A feed row as a card holds it (`.card .ev`): a little shorter.
pub fn in_card(row: Div) -> Div {
    row.min_h(size::FEED_ROW_IN_CARD)
}

/// A file's name over its lines in a card (`.fh`), with a receipt at
/// the right when it has one. `first` is the card's first; the others
/// have a line over them too.
pub fn file_head(
    path: impl Into<SharedString>,
    receipt: Option<SharedString>,
    first: bool,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(sp(2.5))
        .min_h(size::FILE_HEAD)
        .px(sp(3.))
        .bg(t.raised)
        .border_b_1()
        .border_color(t.border)
        .when(!first, |head| head.border_t_1())
        .typeset(Type::CODE.leading(1.))
        .text_color(t.text_soft)
        .child(
            div()
                .flex_1()
                .min_w(size::NONE)
                .truncate()
                .child(path.into()),
        )
        .children(receipt.map(|receipt| {
            div()
                .flex_shrink_0()
                .font_family(crate::theme::SANS)
                .typeset(Type::CAPTION)
                .text_color(t.dim)
                .child(receipt)
        }))
}

/// `text` in the code face with the byte `ranges` on `wash`. Ranges may
/// overlap, run past the end or cut a character: each is clamped to the
/// text and moved back to where a character starts.
pub(crate) fn washed(
    text: &str,
    ranges: &[Range<usize>],
    ink: Hsla,
    wash: Hsla,
) -> StyledText {
    let run = |len: usize, on: bool| TextRun {
        len,
        font: crate::theme::mono_font(),
        color: ink,
        background_color: on.then_some(wash),
        underline: None,
        strikethrough: None,
    };
    let floor = |at: usize| {
        let mut at = at.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let mut marked: Vec<(usize, usize)> = ranges
        .iter()
        .map(|range| (floor(range.start), floor(range.end)))
        .collect();
    marked.sort_unstable();
    let mut runs = Vec::new();
    let mut at = 0;
    for (start, end) in marked {
        let start = start.max(at);
        if start >= end {
            continue;
        }
        if start > at {
            runs.push(run(start - at, false));
        }
        runs.push(run(end - start, true));
        at = end;
    }
    if at < text.len() {
        runs.push(run(text.len() - at, false));
    }
    if runs.is_empty() {
        StyledText::new(text.to_owned())
    } else {
        StyledText::new(text.to_owned()).with_runs(runs)
    }
}

fn code_line(t: &Theme) -> Div {
    div()
        .flex()
        .w_full()
        .min_h(size::CODE_LINE)
        .typeset(Type::CODE)
        .line_height(size::CODE_LINE)
        .text_color(t.text)
        .whitespace_nowrap()
        .overflow_hidden()
}

/// A line a search found (`.hit`): its number, then the line with what
/// matched on a cyan wash. `ranges` are byte ranges of `text`; ones
/// that overlap, run past the end or cut a character are tolerated.
pub fn match_line(
    number: u32,
    text: &str,
    ranges: &[Range<usize>],
    t: &Theme,
) -> Div {
    code_line(t)
        .child(
            div()
                .w(size::MATCH_GUTTER)
                .flex_shrink_0()
                .pr(sp(3.5))
                .text_right()
                .text_color(t.dim)
                .child(number.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w(size::NONE)
                .overflow_hidden()
                .child(selectable(washed(text, ranges, t.text, t.match_wash))),
        )
}

/// The sign a diff's line starts with, its color, and the wash behind
/// the line.
pub(crate) fn diff_look(
    kind: DiffKind,
    t: &Theme,
) -> (&'static str, Hsla, Option<Hsla>) {
    match kind {
        DiffKind::Added => ("+", t.added_text, Some(t.added_wash)),
        DiffKind::Removed => ("\u{2212}", t.red, Some(t.removed_wash)),
        DiffKind::Context => ("", t.dim, None),
    }
}

/// The 30 px column a diff's line starts with, holding its sign.
pub(crate) fn diff_sign(kind: DiffKind, t: &Theme) -> Div {
    let (sign, ink, _) = diff_look(kind, t);
    div()
        .w(size::DIFF_GUTTER)
        .flex_shrink_0()
        .text_center()
        .text_color(ink)
        .child(sign)
}

/// A line of a diff (`.dl`, `.dl.add`, `.dl.del`): its sign in a 30 px
/// column, then the line, on a green or pink wash when it was added or
/// removed.
pub fn diff_line(kind: DiffKind, text: &str, t: &Theme) -> Div {
    let (_, _, wash) = diff_look(kind, t);
    code_line(t)
        .when_some(wash, |line, wash| line.bg(wash))
        .child(diff_sign(kind, t))
        .child(
            div()
                .flex_1()
                .min_w(size::NONE)
                .overflow_hidden()
                .child(selectable(StyledText::new(text.to_owned()))),
        )
}

/// How a line of output reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputLook {
    /// As the command wrote it (`.ol`).
    Plain,
    /// A failure (`.ol.bad`).
    Bad,
    /// Not the command's own: how many lines were left out (`.ol.dim`).
    Dim,
}

/// A line of a command's output (`.ol`), cut with an ellipsis.
pub fn output_line(text: &str, look: OutputLook, t: &Theme) -> Div {
    div()
        .w_full()
        .min_h(size::OUTPUT_LINE)
        .px(sp(3.5))
        .typeset(Type::CODE)
        .line_height(size::OUTPUT_LINE)
        .text_color(match look {
            OutputLook::Plain => t.text_soft,
            OutputLook::Bad => t.red,
            OutputLook::Dim => t.dim,
        })
        .truncate()
        .child(SharedString::from(text.to_owned()))
}

/// A number that is data (`.num`): an exit code, a duration, an id.
pub fn num(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .typeset(Type::NUM)
        .text_color(t.dim)
        .child(text.into())
}

/// A card's foot (`.card .foot`): what the call returned at the left,
/// actions at the right. `refused` is the foot of a `.card.no`.
pub fn card_foot(
    facts: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    refused: bool,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(sp(3.5))
        .gap_y(sp(2.))
        .min_h(size::CARD_FOOT)
        .py(sp(1.))
        .pr(sp(3.))
        .pl(sp(3.5))
        .border_t_1()
        .border_color(if refused { t.red_border } else { t.border })
        .typeset(Type::SMALL.sized(Type::CODE.size))
        .text_color(t.dim)
        .children(facts)
        .child(
            div()
                .flex()
                .flex_wrap()
                .ml_auto()
                .gap(sp(2.))
                .children(actions),
        )
}

/// An underlined name (`.rule`): the rule a refusal cites.
pub fn rule_link(label: impl Into<SharedString>, t: &Theme) -> Div {
    let label = label.into();
    probed(
        div()
            .flex_shrink_0()
            .border_b_1()
            .border_color(t.border_strong)
            .font_weight(weight::EMPHASIS)
            .leading(1.3)
            .text_color(t.text)
            .cursor_pointer()
            .hover(|link| link.border_color(t.text_soft))
            .child(label.clone()),
        "link",
        &label,
    )
}

/// A quiet underlined word (`.more`): `Earlier steps`.
pub fn more_link(label: impl Into<SharedString>, t: &Theme) -> Div {
    let label = label.into();
    probed(
        div().flex().child(
            div()
                .border_b_1()
                .border_color(t.border_strong)
                .leading(1.3)
                .text_color(t.dim)
                .cursor_pointer()
                .hover(|link| link.text_color(t.text_soft))
                .child(label.clone()),
        ),
        "link",
        &label,
    )
}

/// A call a rule refused (`.card.no`): what was tried, in a well; then
/// the rule and why (`.why`), beside how sure the decider was. `rule`
/// is a [`rule_link`]; `meter` a [`violation_meter`]. `stacked` puts
/// the meter under the reason, as a phone does.
///
/// [`violation_meter`]: super::violation_meter
pub fn refusal_card(
    tried: &str,
    rule: impl IntoElement,
    reason: impl Into<SharedString>,
    meter: Option<AnyElement>,
    hang: Hang,
    stacked: bool,
    t: &Theme,
) -> Div {
    let why = div()
        .flex()
        .gap_x(sp(7.))
        .gap_y(sp(3.))
        .px(sp(3.5))
        .pb(sp(3.5));
    let why = if stacked {
        why.flex_col().pt(sp(2.5))
    } else {
        why.flex_wrap().items_end().pt(sp(3.))
    };
    let reason = div()
        .flex()
        .flex_col()
        .items_start()
        .min_w(size::NONE)
        .gap(sp(0.5))
        .child(rule)
        .child(
            div()
                .typeset(Type::BODY)
                .text_color(t.text)
                .child(reason.into()),
        );
    let reason = if stacked {
        reason
    } else {
        reason.flex_1().flex_basis(size::REASON)
    };
    feed_card(true, hang, t)
        .child(
            div()
                .px(sp(3.))
                .py(sp(2.25))
                .bg(t.well)
                .border_b_1()
                .border_color(t.red_border)
                .typeset(Type::CODE.leading(1.5))
                .text_color(t.text_soft)
                .whitespace_nowrap()
                .overflow_hidden()
                .child(selectable(StyledText::new(tried.to_owned()))),
        )
        .child(why.child(reason).children(meter.map(|meter| {
            let meter = div().min_w(size::NONE).child(meter);
            if stacked {
                meter
            } else {
                meter.w(size::METER).flex_shrink_1()
            }
        })))
}

/// A question the run asks the person (`.ask`): the question, then the
/// answers as buttons. `stacked` puts the answers one under the other,
/// as a phone does.
pub fn ask_card(
    question: impl Into<SharedString>,
    answers: Vec<AnyElement>,
    hang: Hang,
    stacked: bool,
    t: &Theme,
) -> Div {
    let answers = if stacked {
        div().flex().flex_col().gap(sp(2.)).children(answers)
    } else {
        div().flex().flex_wrap().gap(sp(2.)).children(answers)
    };
    let card = div()
        .flex()
        .flex_col()
        .min_w(size::NONE)
        .ml(hang.left())
        .gap(sp(3.5))
        .p(sp(4.))
        .border_1()
        .border_color(t.accent_border)
        .rounded(radius::LARGE)
        .bg(t.blue_soft);
    let card = if hang.flush() {
        card
    } else {
        card.mt(sp(0.5)).mb(sp(1.))
    };
    card.child(
        div()
            .typeset(Type::QUESTION)
            .text_color(t.text)
            .child(question.into()),
    )
    .child(answers)
}

fn end_box(bad: bool, hang: Hang, t: &Theme) -> Div {
    let card = div()
        .min_w(size::NONE)
        .ml(hang.left())
        .border_1()
        .rounded(radius::LARGE);
    let card = if hang.flush() { card } else { card.mt(sp(2.)) };
    if bad {
        card.border_color(t.red_border).bg(t.red_soft)
    } else {
        card.border_color(t.border_strong).bg(t.card)
    }
}

fn end_line(line: SharedString, t: &Theme) -> Div {
    div()
        .flex_1()
        .flex_basis(size::END_LINE)
        .min_w(size::NONE)
        .typeset(Type::ENTRY)
        .font_weight(weight::EMPHASIS)
        .text_color(t.text)
        .child(line)
}

fn end_actions(actions: Vec<AnyElement>) -> Div {
    div().flex().flex_wrap().gap(sp(2.)).children(actions)
}

/// The card a run ends on (`.endc`): what happened, what to do next,
/// and under them `details` in the code face: the changes that landed,
/// a branch. `bad` is an end that went wrong (`.endc.bad`).
pub fn end_card(
    line: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    details: Vec<SharedString>,
    bad: bool,
    hang: Hang,
    t: &Theme,
) -> Div {
    let line = line.into();
    probed(
        end_box(bad, hang, t)
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(sp(3.))
            .gap_y(sp(2.5))
            .py(sp(3.))
            .pr(sp(3.))
            .pl(sp(4.))
            .child(end_line(line.clone(), t))
            .child(end_actions(actions))
            .when(!details.is_empty(), |card| {
                card.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(sp(1.))
                        .pt(sp(1.))
                        .typeset(Type::CODE.leading(1.5))
                        .text_color(t.text_soft)
                        .children(details.into_iter().map(|detail| {
                            div().min_w(size::NONE).truncate().child(detail)
                        })),
                )
            }),
        "end",
        &line,
    )
}

/// One repository of an [`end_card_multi`] (`.endc.multi .rp`): its
/// name, what the run changed in it, and its own action.
pub fn end_repo_row(
    name: impl Into<SharedString>,
    changed: Option<(usize, usize)>,
    action: Option<AnyElement>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(sp(3.))
        .gap_y(sp(2.5))
        .font_weight(weight::EMPHASIS)
        .text_color(t.text)
        .child(icon(Icon::Branch, IconSize::BASE, t.text))
        .child(
            div()
                .flex_1()
                .min_w(size::NONE)
                .truncate()
                .child(name.into()),
        )
        .children(
            changed.map(|(added, removed)| {
                super::change_counts(added, removed, t)
            }),
        )
        .children(action)
}

/// The end card of a run that worked in more than one repository
/// (`.endc.multi`): one row for all of them, then a row for each
/// ([`end_repo_row`]), split by lines.
pub fn end_card_multi(
    line: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    repos: Vec<Div>,
    hang: Hang,
    t: &Theme,
) -> Div {
    let line = line.into();
    let row = |content: Div, first: bool| {
        content
            .min_h(if first {
                size::END_HEAD
            } else {
                size::CHANGE_ROW
            })
            .py(sp(2.))
            .pr(sp(3.))
            .pl(sp(4.))
            .when(!first, |row| row.border_t_1().border_color(t.border))
    };
    probed(
        end_box(false, hang, t)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(row(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(sp(3.))
                    .gap_y(sp(2.5))
                    .child(end_line(line.clone(), t))
                    .child(end_actions(actions)),
                true,
            ))
            .children(repos.into_iter().map(|repo| row(repo, false))),
        "end",
        &line,
    )
}

/// What the person wrote, in its box (`.you`).
pub fn message_box(t: &Theme) -> Div {
    div()
        .min_w(size::NONE)
        .px(sp(3.5))
        .py(sp(2.5))
        .bg(t.raised)
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::LARGE)
        .typeset(Type::MESSAGE)
        .text_color(t.text)
}

/// A message of the person's in the chat (`.cm`): their avatar on the
/// feed's line, then what they wrote.
pub fn you_message(
    letter: impl Into<SharedString>,
    text: impl Into<SharedString>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .items_start()
        .gap(sp(3.))
        .child(avatar(letter, t).mt(size::AVATAR_DROP))
        .child(message_box(t).flex_1().child(text.into()))
}

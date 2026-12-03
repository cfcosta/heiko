//! Lists and rows: the inbox's items, a table's rows, notes, changes,
//! servers, rules and settings.

use gpui::{AnyElement, Div, Entity, SharedString, div, prelude::*};

use super::{BarsLook, badge, bar_labels, bars, name_tag, pill, probed};
use crate::{
    input::TextInput,
    markdown::Align,
    theme::{Design as _, Theme, Type, radius, shadow, size, sp, weight},
};

/// The list beside what its open item shows (`.list`): the inbox.
pub fn list_pane(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_grow_1()
        .flex_shrink_1()
        .flex_basis(size::LIST)
        .max_w(size::LIST_MAX)
        .min_w(size::NONE)
        .border_r_1()
        .border_color(t.border)
}

/// How an [`item_row`] is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ItemLook {
    /// The open one (`.item.on`): on the card's fill, in a thin ring.
    pub selected: bool,
    /// Already answered (`.item.was`): its name and line go quiet.
    pub answered: bool,
    /// Its line is bad news (`.item p.red`).
    pub alert: bool,
    /// On a phone (`.ph .item`): more room, larger text.
    pub touch: bool,
    /// Every other row of a phone's list, from the first. The board's
    /// rows are 73.5 px, which a browser draws 74 and 73 in turn; gpui
    /// rounds every length, so the list gives these rows the pixel.
    pub tall: bool,
}

/// An item of the inbox or of a list of runs (`.item`): its icon, its
/// name, a time when it has one, and its last line under them, cut with
/// an ellipsis.
pub fn item_row(
    icon: impl IntoElement,
    name: impl Into<SharedString>,
    time: Option<SharedString>,
    line: impl Into<SharedString>,
    look: ItemLook,
    t: &Theme,
) -> Div {
    item_row_of(icon, name, time, line.into(), look, t)
}

/// An [`item_row`] whose last line is anything: what a plugin draws of
/// an agent. It is kept to one line and cut at the row's edge.
pub fn item_row_of(
    icon: impl IntoElement,
    name: impl Into<SharedString>,
    time: Option<SharedString>,
    line: impl IntoElement,
    look: ItemLook,
    t: &Theme,
) -> Div {
    let name = name.into();
    // The board's two 13 px lines are 19.5 px each, gpui's 19: the gap
    // takes the pixel the lines lose, so an item is 65 px as there. A
    // phone's item is 73.5 px there: 73 here, and 74 when `tall`.
    let row = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w(size::NONE)
        .gap(sp(match (look.touch, look.tall) {
            (true, true) => 0.75,
            (true, false) => 0.5,
            (false, _) => 0.75,
        }))
        .border_b_1()
        .border_color(t.border)
        .cursor_pointer();
    let row = if look.touch {
        row.pt(sp(3.25)).px(sp(4.)).pb(sp(3.5))
    } else {
        row.pt(sp(2.75)).pr(sp(4.)).pb(sp(3.)).pl(sp(3.5))
    };
    let row = if look.selected {
        row.bg(t.card).shadow(shadow::ring(t.border_strong))
    } else {
        row.hover(|row| row.bg(t.card))
    };
    let name_ink = if look.answered { t.dim } else { t.text };
    let line_ink = match (look.answered, look.alert) {
        (true, _) => t.dim,
        (false, true) => t.red,
        (false, false) => t.text_soft,
    };
    probed(
        row.child(
            div()
                .flex()
                .items_center()
                .gap(sp(2.5))
                .child(icon)
                .child(
                    div()
                        .flex_1()
                        .min_w(size::NONE)
                        .truncate()
                        .typeset(if look.touch {
                            Type::CONTROL.sized(Type::LEAD.size)
                        } else {
                            Type::CONTROL
                        })
                        .text_color(name_ink)
                        .child(name.clone()),
                )
                .children(time.map(|time| {
                    div()
                        .flex_shrink_0()
                        .typeset(Type::CAPTION)
                        .text_color(t.dim)
                        .child(time)
                })),
        )
        .child(
            div()
                // Under the name, past the icon's column and its gap.
                .pl(sp(6.))
                .min_w(size::NONE)
                .truncate()
                .typeset(if look.touch { Type::BODY } else { Type::SMALL })
                .text_color(line_ink)
                .child(line),
        ),
        "item",
        &name,
    )
}

/// One cell of a table's row: `n` of `count`, sharing the width by
/// `weights`, lined up as `align` says; the last column is at the right
/// unless `align` says where it goes.
fn table_cell(
    n: usize,
    count: usize,
    align: &[Align],
    weights: &[f32],
    content: AnyElement,
) -> Div {
    let weight = weights.get(n).copied().unwrap_or(1.).max(0.1);
    let cell = div()
        .flex()
        .items_center()
        .flex_grow(weight)
        .flex_shrink_1()
        .flex_basis(size::NONE)
        .min_w(size::NONE)
        .pl(sp(if n == 0 { 6. } else { 3. }))
        .pr(sp(if n + 1 == count { 5. } else { 3. }));
    let (cell, left) = match align.get(n) {
        Some(Align::Right) => (cell.justify_end().text_right(), false),
        Some(Align::Center) => (cell.justify_center().text_center(), false),
        Some(Align::Left) => (cell, true),
        None if n + 1 == count && n > 0 => {
            (cell.justify_end().text_right(), false)
        }
        None => (cell, true),
    };
    // A cell read from the left holds its content at its whole width:
    // what is set to shrink in it (a column of lines that may wrap)
    // then wraps at the cell's edge instead of folding to nothing.
    let content = div().min_w(size::NONE).child(content);
    cell.child(if left { content.flex_1() } else { content })
}

/// A table's heading row (`.tbl th`): small quiet names over a line.
pub fn table_head(
    cells: Vec<AnyElement>,
    align: &[Align],
    weights: &[f32],
    t: &Theme,
) -> Div {
    let count = cells.len();
    div()
        .flex()
        .w_full()
        .min_h(size::TABLE_HEAD)
        .border_b_1()
        .border_color(t.border)
        .typeset(Type::LABEL)
        .text_color(t.dim)
        .children(
            cells.into_iter().enumerate().map(|(n, content)| {
                table_cell(n, count, align, weights, content)
            }),
        )
}

/// A table's row (`.tbl td`): 52 px over a line.
pub fn table_row(
    cells: Vec<AnyElement>,
    align: &[Align],
    weights: &[f32],
    t: &Theme,
) -> Div {
    let count = cells.len();
    div()
        .flex()
        .w_full()
        .min_h(size::TABLE_ROW)
        .border_b_1()
        .border_color(t.border)
        .typeset(Type::BODY)
        .text_color(t.text)
        .children(
            cells.into_iter().enumerate().map(|(n, content)| {
                table_cell(n, count, align, weights, content)
            }),
        )
}

/// The row that names a group of a table's rows (`.tbl tr.grp`): a
/// column of the issues board, and how many issues are in it.
pub fn table_group_row(
    label: impl Into<SharedString>,
    count: Option<SharedString>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .items_center()
        .w_full()
        .gap(sp(2.))
        .min_h(size::TABLE_GROUP)
        .pl(sp(6.))
        .pr(sp(5.))
        .bg(t.card)
        .border_b_1()
        .border_color(t.border)
        .typeset(Type::CONTROL)
        .text_color(t.text)
        .child(label.into())
        .children(count.map(|count| badge(count, false, t)))
}

/// Things side by side in a table's cell (`.tbl td .cell`): an icon and
/// a name, a count and a button.
pub fn cell_row(children: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .min_w(size::NONE)
        .gap(sp(2.))
        .children(children)
}

/// A note of memory (`.note`): its title, its kind, how many notes link
/// to it, its age, and its first line under them. A kind, an age or a
/// line that is empty is left out.
pub fn note_row(
    title: impl Into<SharedString>,
    kind: impl Into<SharedString>,
    links: Option<SharedString>,
    age: impl Into<SharedString>,
    line: impl Into<SharedString>,
    t: &Theme,
) -> Div {
    let title = title.into();
    let kind: SharedString = kind.into();
    let age: SharedString = age.into();
    let line: SharedString = line.into();
    let num = |text: SharedString| {
        div()
            .flex_shrink_0()
            .typeset(Type::NUM)
            .text_color(t.dim)
            .child(text)
    };
    probed(
        div()
            .flex()
            .flex_col()
            .min_w(size::NONE)
            .max_w_full()
            .gap(sp(1.))
            .py(sp(3.5))
            .border_b_1()
            .border_color(t.border)
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(sp(4.))
                    .gap_y(sp(1.))
                    .child(
                        div()
                            .flex_grow_1()
                            .flex_shrink_1()
                            .flex_basis(size::NOTE_TITLE)
                            .min_w(size::NONE)
                            // One endless word is cut at the row's edge.
                            .overflow_hidden()
                            .typeset(Type::ENTRY)
                            .font_weight(weight::EMPHASIS)
                            .text_color(t.text)
                            .child(title.clone()),
                    )
                    // Kind, links and age go under the title as one.
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(sp(4.))
                            .children(
                                Some(kind)
                                    .filter(|kind| !kind.is_empty())
                                    .map(|kind| pill(kind, t)),
                            )
                            .children(links.map(num))
                            .children(
                                Some(age).filter(|age| !age.is_empty()).map(num),
                            ),
                    ),
            )
            .children(
                Some(line)
                    .filter(|line| !line.is_empty())
                    .map(|line| {
                        div()
                            .min_w(size::NONE)
                            .overflow_hidden()
                            .text_color(t.text_soft)
                            .child(line)
                    }),
            ),
        "note",
        &title,
    )
}

/// A change or an issue in a list (`.chg`): its id (left out when
/// empty), its title, and something at its end. `first` is the list's first row; the others
/// sit under a line. `mono` sets the title in the code face, for a
/// change's own description. A `named` id is in its tag (`.name`), as
/// a rule's `R6` is.
pub fn change_row(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    first: bool,
    mono: bool,
    named: bool,
    t: &Theme,
) -> Div {
    let title = title.into();
    let id: SharedString = id.into();
    probed(
        div()
            .flex()
            .items_center()
            // Beside other pieces in a row it is no wider than the row:
            // what ends it is cut at its edge.
            .min_w(size::NONE)
            .max_w_full()
            .gap(sp(3.))
            .min_h(size::CHANGE_ROW)
            .py(sp(1.5))
            .pr(sp(3.))
            .pl(sp(4.))
            .text_color(t.text)
            .cursor_pointer()
            .hover(|row| row.bg(t.raised))
            .when(!first, |row| row.border_t_1().border_color(t.border))
            .children(Some(id).filter(|id| !id.is_empty()).map(|id| {
                if named {
                    return name_tag(id, t);
                }
                div()
                    .flex_shrink_0()
                    .typeset(Type::CODE.leading(1.))
                    .text_color(t.dim)
                    .whitespace_nowrap()
                    .child(id)
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(size::NONE)
                    // One endless word is cut at the row's edge.
                    .overflow_hidden()
                    .typeset(if mono {
                        Type::PATH.sized(Type::SMALL.size)
                    } else {
                        Type::ENTRY
                    })
                    .child(title.clone()),
            )
            .children(trailing),
        "change",
        &title,
    )
}

/// An MCP server (`.srv`): its state, name and command, the actions on
/// it at the right, and under them whatever it has to show: its tools,
/// its entry, its error.
pub fn server_row(
    state: impl IntoElement,
    name: impl Into<SharedString>,
    command: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    body: Vec<AnyElement>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(sp(2.5))
        .py(sp(4.5))
        .border_b_1()
        .border_color(t.border)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(sp(2.5))
                .gap_y(sp(2.))
                .child(state)
                .child(
                    div()
                        .typeset(Type::ENTRY)
                        .font_weight(weight::EMPHASIS)
                        .text_color(t.text)
                        .child(name.into()),
                )
                .child(
                    div()
                        .min_w(size::NONE)
                        .truncate()
                        .typeset(Type::PATH)
                        .text_color(t.text_soft)
                        .child(command.into()),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .ml_auto()
                        .min_w(size::NONE)
                        .max_w_full()
                        .gap(sp(1.5))
                        .children(actions),
                ),
        )
        .children(body)
}

/// Things side by side under a server's head (`.tools2`): its tools,
/// then a setting at the right.
pub fn tools_row(children: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(sp(1.5))
        .children(children)
}

/// A tool's name in an outline (`.tool`).
pub fn tool_chip(name: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .px(sp(1.75))
        .py(sp(0.5))
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::TAG)
        .typeset(Type::CODE.leading(1.5))
        .text_color(t.roles.code)
        .whitespace_nowrap()
        .child(name.into())
}

/// A server's entry, as it is written in its file (`.json`).
pub fn json_block(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .px(sp(3.5))
        .py(sp(3.))
        .bg(t.well)
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::BOX)
        .overflow_hidden()
        .typeset(Type::CODE.leading(1.6))
        .text_color(t.text_soft)
        .child(text.into())
}

/// What went wrong, as the tool wrote it (`.err`).
pub fn error_line(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .min_w(size::NONE)
        .typeset(Type::CODE.leading(1.5))
        .text_color(t.red)
        .child(text.into())
}

/// A rule's two thresholds (`.thr`): two marks on a calm row of
/// `total` bars, and their values under them.
pub fn thresholds(
    total: usize,
    marks: &[usize],
    labels: &[(usize, SharedString)],
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(sp(1.5))
        .child(bars(0, total, BarsLook::Calm, marks, t))
        .child(bar_labels(total, labels, true, t))
}

/// A rule of the constitution (`.crule`): its name in a tag, what it
/// says, what it checks and the last thing it caught, its
/// [`thresholds`], its state, and the actions on it.
#[allow(clippy::too_many_arguments)]
pub fn rule_row(
    name: impl Into<SharedString>,
    says: impl Into<SharedString>,
    checks: impl Into<SharedString>,
    caught: Option<SharedString>,
    thresholds: impl IntoElement,
    state: impl IntoElement,
    actions: Vec<AnyElement>,
    t: &Theme,
) -> Div {
    let says = says.into();
    let detail = |text: SharedString, ink| {
        div()
            .min_w(size::NONE)
            .truncate()
            .typeset(Type::PATH)
            .text_color(ink)
            .child(text)
    };
    probed(
        div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(sp(4.5))
            .py(sp(4.))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .justify_center()
                    .w(size::RULE_NAME)
                    .flex_shrink_0()
                    .child(name_tag(name, t)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .flex_basis(size::END_LINE)
                    .min_w(size::NONE)
                    .gap(sp(1.5))
                    .child(
                        div()
                            .typeset(Type::ENTRY)
                            .font_weight(weight::EMPHASIS)
                            .text_color(t.text)
                            .child(says.clone()),
                    )
                    .child(detail(checks.into(), t.dim))
                    .children(caught.map(|caught| detail(caught, t.red))),
            )
            .child(
                div()
                    .w(size::RULE_BARS)
                    .max_w_full()
                    .flex_shrink_1()
                    .min_w(size::NONE)
                    .child(thresholds),
            )
            .child(
                div()
                    .flex()
                    .w(size::RULE_STATE)
                    .flex_shrink_0()
                    .child(state),
            )
            // Its actions wrap, and one wider than the row is cut at
            // its edge.
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .min_w(size::NONE)
                    .max_w_full()
                    .overflow_hidden()
                    .gap(sp(1.))
                    .children(actions),
            ),
        "rule",
        &says,
    )
}

/// A setting (`.set`): what it decides, and its control at the right.
pub fn setting_row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(sp(4.))
        .gap_y(sp(2.))
        .min_h(size::SETTING_ROW)
        .border_b_1()
        .border_color(t.border)
        .typeset(Type::ENTRY)
        .text_color(t.text)
        .child(div().min_w(size::NONE).child(label.into()))
        .child(control)
}

/// A field's box holding anything (`.search`): an editor, or what one
/// holds where it cannot be edited.
pub fn search_box(content: impl IntoElement, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .w(size::SEARCH)
        .max_w_full()
        .h(size::SEARCH_HEIGHT)
        .px(sp(3.))
        .bg(t.card)
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::SEGMENTED)
        .typeset(Type::SMALL)
        .text_color(t.text)
        .child(content)
}

/// The field a list is searched with (`.search`).
pub fn search_field(input: &Entity<TextInput>, t: &Theme) -> Div {
    search_box(input.clone(), t)
}

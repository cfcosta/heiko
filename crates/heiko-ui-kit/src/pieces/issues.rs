//! The issues board: a column, an issue's card, an empty column.

use gpui::{AnyElement, Div, SharedString, div, prelude::*};

use super::{badge, probed, small_pill};
use crate::theme::{Design as _, REM, Theme, Type, radius, size, sp, weight};

/// The room around the board's columns, and between two of them.
const AROUND: f32 = 5.;
const BETWEEN: f32 = 3.;

/// Whether `columns` columns fit side by side in `width` px: a board too
/// narrow for them shows one column at a time.
pub fn board_fits(columns: usize, width: f32) -> bool {
    let columns = columns.max(1) as f32;
    let needed = size::BOARD_COLUMN.0 * columns
        + sp(BETWEEN).0 * (columns - 1.)
        + sp(AROUND).0 * 2.;
    needed * REM <= width
}

/// The board's columns side by side (`.kan`), sharing the width; they
/// wrap when it is too narrow for all of them. `compact` is the phone's
/// one column of cards (`.ph .kan`).
pub fn board_columns(columns: Vec<AnyElement>, compact: bool) -> Div {
    if compact {
        div()
            .flex()
            .flex_col()
            .gap(sp(2.5))
            .px(sp(4.))
            .py(sp(3.5))
            .children(columns)
    } else {
        div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(sp(BETWEEN))
            .p(sp(AROUND))
            .children(columns)
    }
}

/// A column of the board (`.kcol`): its name and count, then its cards.
pub fn board_column(
    name: impl Into<SharedString>,
    count: impl Into<SharedString>,
    cards: Vec<AnyElement>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .flex_basis(size::BOARD_COLUMN)
        .min_w(size::BOARD_COLUMN)
        .max_w_full()
        .gap(sp(2.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(sp(2.))
                .mb(sp(1.))
                .px(sp(1.))
                .typeset(Type::CONTROL)
                .text_color(t.text)
                .child(name.into())
                .child(badge(count, false, t)),
        )
        .children(cards)
}

/// A run on an issue's card (`.kc .foot > span`): its status icon and
/// its name.
pub fn issue_run(icon: impl IntoElement, name: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(sp(2.))
        .child(icon)
        .child(div().min_w(size::NONE).truncate().child(name.into()))
}

/// A card of the board holding anything (`.kc`): the card's fill in a
/// thin border, what it holds one under the other.
pub fn issue_card_of(children: Vec<AnyElement>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w(size::NONE)
        .gap(sp(2.5))
        .py(sp(3.))
        .pr(sp(3.))
        .pl(sp(3.5))
        .bg(t.card)
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::LARGE)
        .children(children)
}

/// An issue's title on its card (`.kc .tt`).
pub fn issue_title(title: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .typeset(Type::ENTRY.leading(1.4))
        .text_color(t.text)
        .child(title.into())
}

/// An issue on the board (`.kc`): its id, who made it and its priority;
/// its title; then its runs, or the action that starts one, at the
/// right.
pub fn issue_card(
    id: impl Into<SharedString>,
    maker: impl IntoElement,
    priority: impl Into<SharedString>,
    title: impl Into<SharedString>,
    runs: Vec<AnyElement>,
    action: Option<AnyElement>,
    t: &Theme,
) -> Div {
    let title = title.into();
    let priority = priority.into();
    probed(
        issue_card_of(
            vec![
                div()
                    .flex()
                    .items_center()
                    .gap(sp(2.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(size::NONE)
                            .truncate()
                            .typeset(Type::CODE.leading(1.))
                            .text_color(t.dim)
                            .child(id.into()),
                    )
                    .child(maker)
                    // An issue with no priority has no pill.
                    .children(
                        (!priority.is_empty())
                            .then(|| small_pill(priority, t)),
                    )
                    .into_any_element(),
                issue_title(title.clone(), t).into_any_element(),
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(1.5))
                    .font_weight(weight::EMPHASIS)
                    .text_color(t.text_soft)
                    .children(runs)
                    .children(
                        action.map(|action| {
                            div().flex().justify_end().child(action)
                        }),
                    )
                    .into_any_element(),
            ],
            t,
        ),
        "issue",
        &title,
    )
}

/// A column with nothing in it (`.kempty`): a dashed outline.
pub fn empty_column(t: &Theme) -> Div {
    div()
        .w_full()
        .min_h(size::EMPTY_COLUMN)
        .border_1()
        .border_dashed()
        .border_color(t.border_strong)
        .rounded(radius::LARGE)
}

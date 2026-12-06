//! The sidebar: the brand, the project switcher and its menu, rows, the
//! tree of a run's forks, and section labels.

use gpui::{AnyElement, Div, SharedString, div, prelude::*};

use super::probed;
use crate::theme::{
    Design as _,
    Theme,
    Type,
    radius,
    shadow,
    size,
    sp,
    weight,
};

/// The sidebar's column (`.side`): 244 px on the window's ground.
pub fn sidebar(t: &Theme) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w(size::SIDEBAR)
        .pt(sp(3.))
        .pr(sp(2.))
        .pb(sp(2.5))
        .pl(sp(3.))
        .bg(t.panel)
        .typeset(Type::BASE)
        .text_color(t.text_soft)
}

/// What sits at the sidebar's foot (`.side-foot`): pushed to the bottom.
pub fn side_foot() -> Div {
    div().flex().flex_col().mt_auto().pt(sp(4.))
}

/// heiko's mark (`.mark`): a violet rounded square holding two short
/// bars.
pub fn brand_mark(t: &Theme) -> Div {
    let bar = || {
        div()
            .w(size::BRAND_BAR_W)
            .h(size::BRAND_BAR_H)
            .rounded(radius::BRAND_BAR)
            .bg(t.roles.on_primary)
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .gap(sp(0.75))
        .size(size::BRAND_MARK)
        .rounded(radius::TAG)
        .bg(t.accent)
        .child(bar())
        .child(bar())
}

/// heiko's mark and name (`.brand`), at the sidebar's top.
pub fn brand(t: &Theme) -> Div {
    let name = SharedString::new_static("heiko");
    probed(
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(sp(2.25))
            .h(size::BRAND_ROW)
            .px(sp(1.5))
            .mb(sp(1.5))
            .typeset(Type::BRAND)
            .text_color(t.text)
            .child(brand_mark(t))
            .child(name.clone()),
        "brand",
        &name,
    )
}

/// How a project's square is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SquareLook {
    /// The open project (`.sq.cur`): raised, in a violet ring.
    Current,
    /// Another project, or an action among them (`.sq.dim`).
    Dim,
    /// Another project whose inbox waits on the person.
    Waiting,
    /// Filled violet (`.sq`).
    Filled,
}

/// A project's letters in a square (`.sq`).
pub fn project_square(
    content: impl IntoElement,
    look: SquareLook,
    t: &Theme,
) -> Div {
    let square = div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(size::SQUARE)
        .rounded(radius::TAG)
        .typeset(Type::SQUARE);
    match look {
        SquareLook::Current => square
            .bg(t.raised)
            .text_color(t.text)
            .shadow(shadow::ring(t.accent_text)),
        SquareLook::Dim => square
            .bg(t.raised)
            .text_color(t.text_soft)
            .hover(|square| square.text_color(t.text)),
        SquareLook::Waiting => {
            square.bg(t.accent_soft).text_color(t.accent_text)
        }
        SquareLook::Filled => {
            square.bg(t.accent).text_color(t.roles.on_primary)
        }
    }
    .child(content)
}

/// The open project and the others beside it (`.ws`): its square, its
/// name, then `rest`, the other projects' squares, at the right.
pub fn project_switcher(
    letters: impl Into<SharedString>,
    name: impl Into<SharedString>,
    rest: Vec<AnyElement>,
    t: &Theme,
) -> Div {
    let name = name.into();
    probed(
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(sp(2.))
            .h(size::BRAND_ROW)
            .px(sp(1.5))
            .mt(sp(0.5))
            .child(project_square(letters.into(), SquareLook::Current, t))
            .child(
                div()
                    .flex_1()
                    .min_w(size::NONE)
                    .truncate()
                    .font_weight(weight::STRONG)
                    .text_color(t.text)
                    .child(name.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap(sp(1.))
                    .children(rest),
            ),
        "switcher",
        &name,
    )
}

/// The switcher's menu (`.pop`): its rows on a raised, shadowed box.
/// The caller places it.
pub fn switcher_menu(rows: Vec<AnyElement>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .w(size::MENU)
        .max_w_full()
        .p(sp(1.5))
        .bg(t.raised)
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::LARGE)
        .shadow(shadow::menu(t))
        .typeset(Type::BASE)
        .children(rows)
}

/// The line between a menu's groups (`.pop hr`).
pub fn menu_rule(t: &Theme) -> Div {
    div()
        .w_full()
        .h(size::LINE)
        .flex_shrink_0()
        .my(sp(1.5))
        .bg(t.border_strong)
}

/// A row of the sidebar (`.row`, `.row.on`): something before its label
/// (an icon, a square), the label, and something at its end (a badge, a
/// key hint, [`row_meta`]). `selected` is the open one.
pub fn side_row(
    leading: Option<AnyElement>,
    label: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    selected: bool,
    t: &Theme,
) -> Div {
    let label = label.into();
    let row = div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .w_full()
        .min_w(size::NONE)
        .gap(sp(2.25))
        .h(size::ROW)
        .px(sp(2.))
        .rounded(radius::SELECTED)
        .typeset(Type::CONTROL)
        .cursor_pointer();
    let row = if selected {
        row.bg(t.card).text_color(t.text)
    } else {
        row.text_color(t.text_soft).hover(|row| row.bg(t.bg))
    };
    probed(
        row.children(leading)
            .child(div().min_w(size::NONE).truncate().child(label.clone()))
            .children(trailing.map(|trailing| {
                div().flex().flex_shrink_0().ml_auto().child(trailing)
            })),
        "row",
        &label,
    )
}

/// A [`side_row`] for a finger, on a phone's More: 44 px, in the
/// reading size.
pub fn touch_row(
    leading: Option<AnyElement>,
    label: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    selected: bool,
    t: &Theme,
) -> Div {
    side_row(leading, label, trailing, selected, t)
        .h(size::TOUCH)
        .typeset(Type::CONTROL.sized(Type::LEAD.size))
}

/// A [`side_row`] in a menu (`.pop .row`): 32 px.
pub fn menu_row(
    leading: Option<AnyElement>,
    label: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    selected: bool,
    t: &Theme,
) -> Div {
    side_row(leading, label, trailing, selected, t).h(size::MENU_ROW)
}

/// Quiet words at a row's end (`.row .meta`): a count of older runs.
pub fn row_meta(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .typeset(Type::CAPTION)
        .font_weight(weight::REGULAR)
        .text_color(t.dim)
        .whitespace_nowrap()
        .child(text.into())
}

/// Words at a row's end that need the person (`.row .need`).
pub fn row_need(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .typeset(Type::LABEL)
        .text_color(t.accent_text)
        .whitespace_nowrap()
        .child(text.into())
}

/// A section's label in the sidebar (`.sec`): `Runs`, `Project`.
pub fn side_section(label: impl Into<SharedString>, t: &Theme) -> Div {
    let label = label.into();
    probed(
        div()
            .flex_shrink_0()
            .mt(sp(4.5))
            .mb(sp(1.))
            .px(sp(2.))
            .typeset(Type::LABEL)
            .text_color(t.dim)
            .child(label.clone()),
        "section",
        &label,
    )
}

/// Rows under the row they came from (`.tree`): a run's forks, joined
/// by a line down their left.
pub fn side_tree(rows: Vec<AnyElement>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .ml(sp(3.5))
        .pl(sp(1.75))
        .border_l_1()
        .border_color(t.border_strong)
        .children(rows)
}

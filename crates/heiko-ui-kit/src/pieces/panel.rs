//! The content panel and what a page in it is laid out with: the top
//! bar, the crumbs, the chat's column, a title, run tabs and the
//! properties at the side.

use gpui::{AnyElement, Div, SharedString, div, prelude::*};

use super::{name_tag, probed};
use crate::{
    assets::Icon,
    components::icon,
    theme::{Design as _, IconSize, Theme, Type, radius, size, sp, weight},
};

/// The one rounded panel that holds the content (`.main`), beside the
/// sidebar on the window's ground.
pub fn content_panel(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(size::NONE)
        .my(sp(2.))
        .mr(sp(2.))
        .bg(t.bg)
        .border_1()
        .border_color(t.border)
        .rounded(radius::LARGE)
        .overflow_hidden()
        .typeset(Type::BASE)
        .text_color(t.text_soft)
}

/// The bar at the panel's top (`.bar`): crumbs or tabs, then
/// [`bar_actions`] at the right. It wraps when the panel is narrow.
pub fn top_bar(t: &Theme) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .flex_shrink_0()
        .gap_x(sp(3.))
        .gap_y(sp(1.5))
        .min_h(size::TOP_BAR)
        .py(sp(1.5))
        .pr(sp(3.5))
        .pl(sp(5.5))
        .border_b_1()
        .border_color(t.border)
}

/// What sits at a bar's right (`.grow`): buttons, counts.
pub fn bar_actions(actions: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .ml_auto()
        .gap(sp(1.))
        .children(actions)
}

/// Where the open page is (`.crumb`): the project, the screen, the
/// thing, the last in the text's color. `leading` is drawn before a
/// single name: a run's status icon.
pub fn crumbs(
    leading: Option<AnyElement>,
    path: &[SharedString],
    t: &Theme,
) -> Div {
    let last = path.len().saturating_sub(1);
    div()
        .flex()
        .items_center()
        .min_w(size::NONE)
        .gap(sp(2.))
        .font_weight(weight::EMPHASIS)
        .text_color(t.dim)
        .children(leading)
        .child(div().flex().items_center().min_w(size::NONE).children(
            path.iter().enumerate().flat_map(|(n, part)| {
                let name = div()
                    .min_w(size::NONE)
                    .truncate()
                    .when(n == last, |name| name.text_color(t.text))
                    .child(part.clone())
                    .into_any_element();
                let slash = (n < last).then(|| {
                    div()
                        .flex_shrink_0()
                        .child("\u{a0}\u{a0}/\u{a0}\u{a0}")
                        .into_any_element()
                });
                std::iter::once(name).chain(slash)
            }),
        ))
}

/// A page's column (`.pgc`): at most 1000 px, in the panel's middle.
pub fn page_column() -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .max_w(size::PAGE)
        .mx_auto()
        .pt(sp(5.))
        .px(sp(6.))
        .pb(sp(8.))
}

/// The room a chat is drawn in (`.thread`). `compact` is the phone's
/// (`.pbody.pad`).
pub fn thread(compact: bool) -> Div {
    let thread = div().flex().flex_col().flex_1().min_w(size::NONE);
    if compact {
        thread.pt(sp(4.)).px(sp(4.)).gap(sp(4.))
    } else {
        thread.pt(sp(7.)).px(sp(6.))
    }
}

/// The chat's own column (`.col`): at most 720 px, in the middle.
pub fn thread_column() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .max_w(size::THREAD)
        .mx_auto()
        .gap(sp(5.))
}

/// A page's or an issue's title (`.title`). `compact` is the phone's.
pub fn page_title(
    text: impl Into<SharedString>,
    compact: bool,
    t: &Theme,
) -> Div {
    let style = if compact {
        Type::PAGE_TITLE.sized(Type::PHONE_TITLE.size)
    } else {
        Type::PAGE_TITLE
    };
    div()
        .min_w(size::NONE)
        .typeset(style)
        .text_color(t.text)
        .child(text.into())
}

/// An issue's description (`.desc`).
pub fn description(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .max_w(size::DESCRIPTION)
        .typeset(Type::DESCRIPTION)
        .text_color(t.text_soft)
        .child(text.into())
}

/// What opens an issue's page: its id in a tag, its title, and its
/// description (`.name`, `.title`, `.desc`).
pub fn title_block(
    name: Option<SharedString>,
    title: impl Into<SharedString>,
    desc: Option<SharedString>,
    compact: bool,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(sp(3.))
        // A phone's column spaces its parts by its own gap alone.
        .when(!compact, |block| block.mb(sp(1.5)))
        .children(name.map(|name| name_tag(name, t)))
        .child(page_title(title, compact, t))
        .children(desc.map(|desc| description(desc, t)))
}

/// A quiet heading over a group (`.sub`, `.props h2`): `Ready to pick
/// up`, `Repositories`.
pub fn sub_heading(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .typeset(Type::CONTROL)
        .text_color(t.dim)
        .child(text.into())
}

/// A section's title on a page (`.h2`): `Settings`.
pub fn section_title(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .mt(sp(7.5))
        .mb(sp(1.5))
        .typeset(Type::SECTION)
        .text_color(t.text)
        .child(text.into())
}

/// The runs of an issue, as tabs over the open one's chat (`.runtabs`).
pub fn run_tabs(tabs: Vec<AnyElement>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap(sp(0.5))
        .pb(sp(2.5))
        .border_b_1()
        .border_color(t.border)
        .children(tabs)
}

/// The properties at a page's side (`.props`): groups one under the
/// other, behind a line on their left.
pub fn prop_panel(groups: Vec<AnyElement>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_grow_1()
        .flex_shrink_1()
        .flex_basis(size::PROPS)
        .max_w(size::PROPS_MAX)
        .min_w(size::NONE)
        .gap(sp(5.5))
        .p(sp(4.5))
        .border_l_1()
        .border_color(t.border)
        .children(groups)
}

/// A group of properties, under its heading when it has one
/// (`.props h2`).
pub fn prop_group(
    heading: Option<SharedString>,
    rows: Vec<AnyElement>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .children(heading.map(|heading| {
            div()
                .mb(sp(1.5))
                .typeset(Type::LABEL)
                .text_color(t.dim)
                .child(heading)
        }))
        .children(rows)
}

/// A property (`.prop`): its name in a 92 px column, then its value.
pub fn prop_row(
    name: impl Into<SharedString>,
    value: impl IntoElement,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .items_center()
        .min_h(size::PROP_ROW)
        .child(
            div()
                .w(size::PROP_NAME)
                .flex_shrink_0()
                .text_color(t.dim)
                .child(name.into()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .flex_1()
                .min_w(size::NONE)
                .gap(sp(1.75))
                .font_weight(weight::EMPHASIS)
                .text_color(t.text)
                .child(value),
        )
}

/// Lines added and removed, as data (`.plus`, `.minus` in a `.num`):
/// `+3 −1`.
pub fn change_counts(added: usize, removed: usize, t: &Theme) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .gap(sp(2.))
        .typeset(Type::NUM)
        .child(div().text_color(t.added_text).child(format!("+{added}")))
        .child(div().text_color(t.red).child(format!("\u{2212}{removed}")))
}

/// A repository a run works in (`.prow`): its name, and what the run
/// changed in it when it changed something.
pub fn repo_row(
    name: impl Into<SharedString>,
    changed: Option<(usize, usize)>,
    t: &Theme,
) -> Div {
    let name = name.into();
    probed(
        div()
            .flex()
            .items_center()
            .gap(sp(2.))
            .min_h(size::REPO_ROW)
            .font_weight(weight::EMPHASIS)
            .text_color(t.text)
            .cursor_pointer()
            .child(icon(Icon::Branch, IconSize::BASE, t.text))
            .child(
                div()
                    .flex_1()
                    .min_w(size::NONE)
                    .truncate()
                    .child(name.clone()),
            )
            .children(
                changed
                    .map(|(added, removed)| change_counts(added, removed, t)),
            ),
        "repository",
        &name,
    )
}

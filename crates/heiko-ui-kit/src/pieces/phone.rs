//! The phone's own chrome: its top bar, a row of tabs, and the bar at
//! the bottom.

use gpui::{AnyElement, Div, SharedString, div, prelude::*};

use super::{SquareLook, probed, project_square};
use crate::{
    assets::Icon,
    components::icon,
    theme::{Design as _, IconSize, Theme, Type, size, sp, weight},
};

/// The phone's top bar (`.ptop`): what leads it (a [`phone_project`]
/// or a [`phone_back`]), a title when a thing is open, and actions at
/// the right.
pub fn phone_top_bar(
    leading: impl IntoElement,
    title: Option<AnyElement>,
    actions: Vec<AnyElement>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(sp(2.5))
        .min_h(size::PHONE_TOP)
        .pr(sp(2.))
        .pl(sp(3.5))
        .border_b_1()
        .border_color(t.border)
        .child(leading)
        .children(title.map(|title| {
            div()
                .flex()
                .items_center()
                .flex_1()
                .min_w(size::NONE)
                .gap(sp(2.))
                .ml(sp(1.5))
                .typeset(Type::PHONE_BAR)
                .font_weight(weight::EMPHASIS)
                .text_color(t.text)
                .child(title)
        }))
        .child(div().flex().items_center().ml_auto().children(actions))
}

/// The open project, as the phone's top bar names it (`.pproj`): its
/// square, its name, and a chevron that opens the others.
pub fn phone_project(
    letters: impl Into<SharedString>,
    name: impl Into<SharedString>,
    t: &Theme,
) -> Div {
    let name = name.into();
    probed(
        div()
            .flex()
            .items_center()
            .min_w(size::NONE)
            .gap(sp(2.))
            .min_h(size::TOUCH)
            .typeset(Type::PHONE_BAR)
            .font_weight(weight::STRONG)
            .text_color(t.text)
            .cursor_pointer()
            // Outside the sidebar's switcher the open project's
            // square is filled (`.sq`).
            .child(project_square(letters.into(), SquareLook::Filled, t))
            .child(div().min_w(size::NONE).truncate().child(name.clone()))
            .child(icon(Icon::Down, IconSize::BASE, t.text)),
        "project",
        &name,
    )
}

/// The way back, in the phone's top bar (`.pback`): a chevron and where
/// it leads.
pub fn phone_back(label: impl Into<SharedString>, t: &Theme) -> Div {
    let label = label.into();
    probed(
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(sp(0.5))
            .min_h(size::TOUCH)
            .typeset(Type::PHONE_BAR)
            .font_weight(weight::EMPHASIS)
            .text_color(t.text_soft)
            .cursor_pointer()
            .child(icon(Icon::Back, IconSize::BASE, t.text_soft))
            .child(label.clone()),
        "back",
        &label,
    )
}

/// A row of tabs under the phone's top bar (`.ptabs`): one row, each
/// tab at its own width (`.ph .tabx`), which scrolls sideways when the
/// tabs do not fit. The probe knows it as a sideways scroller, so a
/// tab past the screen's side breaks no layout law.
pub fn phone_tabs(
    id: &'static str,
    tabs: Vec<AnyElement>,
    t: &Theme,
) -> Div {
    crate::probe::scroller(
        div()
            .id(id)
            .flex()
            .gap(sp(1.))
            .px(sp(3.))
            .py(sp(2.))
            .border_b_1()
            .border_color(t.border)
            .overflow_x_scroll()
            .children(
                tabs.into_iter().map(|tab| div().flex_shrink_0().child(tab)),
            ),
        id,
    )
}

/// One place of the [`phone_nav`]: its icon over its name, the open one
/// lit, with a badge beside the icon when something waits there.
pub fn phone_nav_item(
    glyph: Icon,
    label: impl Into<SharedString>,
    on: bool,
    badge: Option<AnyElement>,
    t: &Theme,
) -> Div {
    let label = label.into();
    probed(
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(size::NONE)
            .items_center()
            .justify_center()
            .gap(sp(1.25))
            .typeset(Type::NAV)
            .text_color(if on { t.text } else { t.dim })
            .cursor_pointer()
            .child(icon(
                glyph,
                IconSize::XLARGE,
                if on { t.accent_text } else { t.dim },
            ))
            .child(label.clone())
            .children(badge.map(|badge| {
                // Right of the icon: from the middle, 8 px over.
                div()
                    .absolute()
                    .top(size::NAV_BADGE_TOP)
                    .left(gpui::relative(0.5))
                    .child(div().ml(size::NAV_BADGE_LEFT).child(badge))
            })),
        "nav",
        &label,
    )
}

/// The bar at the phone's bottom (`.pnav`): its places share the width.
pub fn phone_nav(items: Vec<AnyElement>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .w_full()
        .min_h(size::PHONE_NAV)
        .border_t_1()
        .border_color(t.border)
        .bg(t.panel)
        .children(items)
}

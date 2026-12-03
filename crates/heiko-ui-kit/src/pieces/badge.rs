//! Small marks beside a name: a count, a pill, an id, a key, a maker.

use gpui::{Div, ElementId, SharedString, Stateful, div, prelude::*};

use super::probed;
use crate::{
    assets::Icon,
    components::icon,
    theme::{Design as _, IconSize, Theme, Type, radius, size, sp},
};

/// A count (`.badge`). `hot` is one that needs the person
/// (`.badge.hot`): on a violet wash, in violet.
pub fn badge(count: impl Into<SharedString>, hot: bool, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .min_w(size::BADGE_MIN)
        .h(size::BADGE)
        .px(sp(1.25))
        .rounded(radius::SMALL)
        .typeset(Type::COUNT)
        .text_color(if hot { t.accent_text } else { t.dim })
        .when(hot, |badge| badge.bg(t.accent_soft))
        .child(count.into())
}

fn pill_box(t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .max_w_full()
        .h(size::PILL)
        .px(sp(2.))
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::TAG)
        .typeset(Type::LABEL)
        .text_color(t.text_soft)
        .whitespace_nowrap()
}

/// A pill's label: cut with an ellipsis where the pill has no more room
/// than the width it is in.
fn pill_label(label: SharedString) -> Div {
    div().min_w(size::NONE).truncate().child(label)
}

/// A word in an outline (`.pill`): a column, a kind of note, a filter.
pub fn pill(label: impl Into<SharedString>, t: &Theme) -> Div {
    let label = label.into();
    probed(
        pill_box(t)
            .hover(|pill| pill.bg(t.card))
            .child(pill_label(label.clone())),
        "pill",
        &label,
    )
}

/// A [`pill`] with a state's icon before its word (`.pill` with an
/// `.ic`): a sub-agent at the end of the row that spawned it, at work
/// or done.
pub fn state_pill(
    state: impl IntoElement,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Div {
    let label = label.into();
    probed(
        pill_box(t)
            .gap(sp(1.))
            .hover(|pill| pill.bg(t.card))
            .child(state)
            .child(pill_label(label.clone())),
        "pill",
        &label,
    )
}

/// A [`pill`] holding a code: a priority (`P1`), in the code face.
pub fn mono_pill(label: impl Into<SharedString>, t: &Theme) -> Div {
    pill(label, t).typeset(Type::LABEL.mono())
}

/// A [`mono_pill`] in a table's cell (`.tbl td .pill`): 22 px.
pub fn table_pill(label: impl Into<SharedString>, t: &Theme) -> Div {
    mono_pill(label, t).h(size::PILL_TABLE)
}

/// A [`pill`] that starts with something drawn: a sub-agent's state
/// before its name.
pub fn pill_with(
    leading: impl IntoElement,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Div {
    let label = label.into();
    probed(
        pill_box(t)
            .gap(sp(1.5))
            .hover(|pill| pill.bg(t.card))
            .child(leading)
            .child(pill_label(label.clone())),
        "pill",
        &label,
    )
}

/// The pill on an issue's card (`.kc .top .pill`): 20 px, in the code
/// face.
pub fn small_pill(label: impl Into<SharedString>, t: &Theme) -> Div {
    pill_box(t)
        .h(size::PILL_SMALL)
        .px(sp(1.5))
        .typeset(Type::MICRO.mono())
        .child(label.into())
}

/// An id in its tag (`.name`): `is-3f2a`, `R2`.
pub fn name_tag(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .px(sp(2.))
        .py(sp(1.25))
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::TAG)
        .typeset(Type::NAME)
        .text_color(t.text_soft)
        .whitespace_nowrap()
        .child(text.into())
}

/// A key (`kbd`): `ctrl n`, `↵`.
pub fn kbd(label: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .px(sp(1.25))
        .py(sp(0.5))
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::KEY)
        .typeset(Type::COUNT)
        .text_color(t.dim)
        .whitespace_nowrap()
        .child(label.into())
}

/// A [`kbd`] on a button (`.btn kbd`): in the button's own text color.
pub fn kbd_on(label: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .px(sp(1.25))
        .py(sp(0.5))
        .border_1()
        .border_color(t.key_on_primary)
        .rounded(radius::KEY)
        .typeset(Type::COUNT)
        .whitespace_nowrap()
        .child(label.into())
}

/// The person, as a letter in a violet square (`.av`).
pub fn avatar(letter: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(size::AVATAR)
        .rounded(radius::TAG)
        .bg(t.accent)
        .text_color(t.roles.on_primary)
        .typeset(Type::INITIAL)
        .child(letter.into())
}

/// Who made an issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Maker {
    /// The person, by their letter.
    You(SharedString),
    /// The agent, in a run.
    Agent,
}

/// Who made an issue, as a small square (`.by`, `.by.agent`): the
/// person's letter on violet, or the agent's spark.
pub fn maker_mark(maker: Maker, t: &Theme) -> Div {
    let mark = div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(size::MAKER)
        .rounded(radius::SMALL)
        .typeset(Type::INITIAL);
    match maker {
        Maker::You(letter) => mark
            .bg(t.accent)
            .text_color(t.roles.on_primary)
            .child(letter),
        Maker::Agent => mark.bg(t.raised).child(icon(
            Icon::Spark,
            IconSize::TINY,
            t.roles.code,
        )),
    }
}

/// Something here waits on the person (`.dot`): a small violet square.
pub fn attention_dot(t: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .size(size::DOT)
        .rounded(radius::DOT)
        .bg(t.accent_text)
}

fn icon_box(id: impl Into<ElementId>, t: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(size::ICON_BUTTON)
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::CONTROL)
        .typeset(Type::GLYPH)
        .text_color(t.text_soft)
        .cursor_pointer()
        .hover(|button| button.bg(t.raised))
        .focus_visible(|button| button.border_color(t.accent_text))
}

/// A square button holding a sign (`.ib`): `@`, `/`.
pub fn icon_box_button(
    id: impl Into<ElementId>,
    sign: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    icon_box(id, t).child(sign.into())
}

/// A square button holding an icon (`.ib`).
pub fn icon_box_button_with(
    id: impl Into<ElementId>,
    glyph: Icon,
    t: &Theme,
) -> Stateful<Div> {
    icon_box(id, t).child(icon(glyph, IconSize::BASE, t.text_soft))
}

/// An icon button on a phone (`.ph .ib`): 40 px, with no outline.
pub fn touch_icon_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    t: &Theme,
) -> Stateful<Div> {
    icon_box(id, t)
        .size(size::ICON_BUTTON_TOUCH)
        .border_color(gpui::transparent_black())
        .child(icon(glyph, IconSize::BASE, t.text_soft))
}

//! Things to press: buttons, a segmented control, tabs, and the
//! underlined words of the composer's sentence.

use gpui::{AnyElement, Div, SharedString, div, prelude::*};

use super::probed;
use crate::theme::{Design as _, Theme, Type, radius, size, sp, weight};

/// How loud a [`btn`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    /// The one thing to do (`.btn.primary`): filled violet.
    Primary,
    /// Anything else (`.btn`): outlined, on the card's fill.
    Plain,
    /// An action in a bar or a row (`.btn.ghost`): a word, with no box
    /// until the pointer is on it.
    Ghost,
}

/// How big a [`btn`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnSize {
    /// In a row or a card's foot (`.btn.sm`): 24 px.
    Small,
    /// In a bar (`.btn`): 28 px; the primary one is 30 px.
    Base,
    /// On an end card or an ask (`.btn.md`): 30 px.
    Medium,
    /// An answer on a phone (`.ph .ask .btn`): 44 px.
    Touch,
}

/// A button (`.btn`).
pub fn btn(
    label: impl Into<SharedString>,
    kind: BtnKind,
    size: BtnSize,
    t: &Theme,
) -> Div {
    btn_with(None, label, None, kind, size, t)
}

/// A [`btn`] with something before its label (an icon) or after it (a
/// key hint, a count).
pub fn btn_with(
    leading: Option<AnyElement>,
    label: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    kind: BtnKind,
    size: BtnSize,
    t: &Theme,
) -> Div {
    let label = label.into();
    let primary = kind == BtnKind::Primary;
    let button = div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(sp(1.75))
        .border_1()
        .rounded(radius::CONTROL)
        .whitespace_nowrap()
        .cursor_pointer();
    let button = match size {
        BtnSize::Small => {
            button.h(size::BUTTON_SMALL).px(sp(2.)).typeset(Type::LABEL)
        }
        // The primary action is a little taller, and tighter on the
        // side its key hint sits on.
        BtnSize::Base if primary => button
            .h(size::BUTTON_MEDIUM)
            .pl(sp(3.))
            .pr(sp(2.5))
            .typeset(Type::CONTROL),
        BtnSize::Base => {
            button.h(size::BUTTON).px(sp(2.5)).typeset(Type::CONTROL)
        }
        BtnSize::Medium => button
            .h(size::BUTTON_MEDIUM)
            .px(sp(3.))
            .typeset(Type::CONTROL),
        BtnSize::Touch => button
            .h(size::BUTTON_TOUCH)
            .px(sp(3.))
            .justify_center()
            .typeset(Type::CONTROL.sized(Type::LEAD.size)),
    };
    let button = match kind {
        BtnKind::Primary => button
            .bg(t.accent)
            .border_color(t.accent)
            .text_color(t.roles.on_primary)
            .hover(|button| {
                button.bg(t.primary_hover).border_color(t.primary_hover)
            }),
        BtnKind::Plain => button
            .bg(t.card)
            .border_color(t.border_strong)
            .text_color(t.text)
            .hover(|button| button.bg(t.raised)),
        BtnKind::Ghost => button
            .border_color(gpui::transparent_black())
            .text_color(t.text_soft)
            .hover(|button| button.bg(t.card).text_color(t.text)),
    };
    probed(
        button
            .focus_visible(|button| button.border_color(t.accent_text))
            .children(leading)
            .child(label.clone())
            .children(trailing),
        "button",
        &label,
    )
}

/// The frame of a segmented control (`.seg`): its [`segment`]s side by
/// side in one outline.
///
/// [`segment`]: crate::components::segment
pub fn seg_control(
    segments: impl IntoIterator<Item = impl IntoElement>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::SEGMENTED)
        .overflow_hidden()
        .children(segments)
}

/// A tab (`.tabx`, `.tabx.on`): a view of a list, a run of an issue.
pub fn tab(label: impl Into<SharedString>, on: bool, t: &Theme) -> Div {
    tab_with(None, label, None, on, false, t)
}

/// A [`tab`] with a status icon before its label or a badge after it.
/// `touch` is the phone's (`.ph .tabx`): 32 px.
pub fn tab_with(
    leading: Option<AnyElement>,
    label: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    on: bool,
    touch: bool,
    t: &Theme,
) -> Div {
    let label = label.into();
    let tab = div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(sp(1.5))
        .max_w_full()
        .rounded(radius::CONTROL)
        .font_weight(weight::EMPHASIS)
        .whitespace_nowrap()
        .cursor_pointer();
    let tab = if touch {
        tab.h(size::TAB_TOUCH).px(sp(2.5))
    } else {
        tab.h(size::TAB).px(sp(2.))
    };
    let tab = if on {
        tab.bg(t.card).text_color(t.text)
    } else {
        tab.text_color(t.dim)
            .hover(|tab| tab.bg(t.card).text_color(t.text_soft))
    };
    probed(
        tab.children(leading)
            .child(div().min_w(size::NONE).truncate().child(label.clone()))
            .children(trailing),
        "tab",
        &label,
    )
}

/// A word the person can change (`.word`): a model, a branch, an issue.
/// It is in the code face over a violet line.
pub fn word(label: impl Into<SharedString>, t: &Theme) -> Div {
    let label = label.into();
    probed(
        div()
            .flex_shrink_0()
            .pb(size::LINE)
            .border_b_1()
            .border_color(t.accent_text)
            .typeset(Type::TOOL)
            .text_color(t.text)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|word| word.text_color(t.accent_text))
            .child(label.clone()),
        "word",
        &label,
    )
}

/// A part of the composer's sentence.
pub enum Phrase {
    /// Plain words between the ones that change: `for`, `in`, `with`.
    Said(SharedString),
    /// A [`word`], with its click.
    Word(AnyElement),
}

/// The sentence under a composer (`.with`): "with gpt-6.2-sol auto",
/// or "for a new issue in heiko-agent from main with ...". It wraps
/// between parts when the composer is narrow.
pub fn with_sentence(
    parts: impl IntoIterator<Item = Phrase>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_baseline()
        .min_w(size::NONE)
        .gap_x(sp(2.))
        .gap_y(sp(1.))
        .typeset(Type::SMALL)
        .text_color(t.dim)
        .children(parts.into_iter().map(|part| match part {
            Phrase::Said(said) => said.into_any_element(),
            Phrase::Word(word) => word,
        }))
}

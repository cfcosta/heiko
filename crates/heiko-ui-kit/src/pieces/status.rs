//! Status icons: a state is a rounded square, never a word.

use gpui::{Div, Hsla, Svg, div, prelude::*, svg};

use crate::{
    assets::State,
    theme::{Design as _, IconSize, Theme, Type, size, sp},
};

/// The color a state's icon is drawn in: lime for working, ready and a
/// met goal, pink for stopped, violet for what waits on the person.
pub fn status_color(state: State, t: &Theme) -> Hsla {
    match state {
        State::Working | State::Met | State::ReadyToLand => t.green,
        State::Asks | State::Held | State::Cap => t.accent_text,
        State::Failing | State::Limit => t.red,
        State::Flagged => t.text_soft,
        State::Idle | State::Goal => t.dim,
    }
}

/// A state's icon in its own color (`.ic.st-*`): 14 px. What is drawn on
/// a filled square is cut out, so the ground behind it shows through
/// whatever that ground is.
pub fn status_icon(state: State, t: &Theme) -> Svg {
    status_icon_in(state, status_color(state, t))
}

/// A state's icon in another color: an answered question keeps its
/// question mark and takes the quiet color of something done.
pub fn status_icon_in(state: State, color: Hsla) -> Svg {
    let IconSize(side) = IconSize::BASE;
    svg()
        .path(state.path())
        .size(gpui::rems(side / 16.))
        .flex_shrink_0()
        .text_color(color)
}

/// A state with how many things are in it (`.st`): the icon, then the
/// count as a number. A count of zero shows the icon alone: a rule that
/// is clear.
pub fn state_count(state: State, count: usize, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(sp(1.75))
        .min_h(size::STATE)
        .child(status_icon(state, t))
        .when(count > 0, |row| {
            row.child(
                div()
                    .typeset(Type::NUM)
                    .text_color(t.text)
                    .child(count.to_string()),
            )
        })
}

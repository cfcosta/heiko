//! Measures: a quantity is a row of bars, never a smooth meter.

use gpui::{Div, Hsla, SharedString, div, prelude::*};

use super::probed;
use crate::theme::{Design as _, Theme, Type, radius, size, sp};

/// The most bars a row has. A larger total is scaled down to it.
pub const BARS: usize = 20;

/// How a row of [`bars`] is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BarsLook {
    /// A measure that warns (`.bars`): 12 px, lit in pink.
    Alert,
    /// A measure that only informs (`.bars.calm`): 8 px, lit in violet.
    Calm,
    /// Bars in a color of the caller's, 12 px, or 8 px when `calm`.
    In { color: Hsla, calm: bool },
}

/// How many bars a row for `total` has: one each, up to [`BARS`].
pub fn bar_count(total: usize) -> usize {
    total.min(BARS)
}

/// The bar the `index`th of `total` things falls on.
fn bar_of(index: usize, total: usize) -> usize {
    let cells = bar_count(total);
    if total == 0 {
        return 0;
    }
    ((index as u128 * cells as u128) / total as u128) as usize
}

/// How many bars are lit when `lit` of `total` are: rounded, but never
/// none while something is lit, and never more than there are.
pub fn bars_lit(lit: usize, total: usize) -> usize {
    let cells = bar_count(total);
    if total == 0 || lit == 0 {
        return 0;
    }
    let lit = lit.min(total) as u128;
    let scaled = (lit * cells as u128 + total as u128 / 2) / total as u128;
    (scaled as usize).clamp(1, cells)
}

/// A quantity as a row of bars (`.bars`): `lit` of `total`, the bars at
/// the indexes in `marks` drawn in the text's color (`.bars i.mk`). A
/// total over [`BARS`] is scaled to that many bars; a total of zero
/// draws none.
pub fn bars(
    lit: usize,
    total: usize,
    look: BarsLook,
    marks: &[usize],
    t: &Theme,
) -> Div {
    let (color, calm) = match look {
        BarsLook::Alert => (t.red, false),
        BarsLook::Calm => (t.accent_text, true),
        BarsLook::In { color, calm } => (color, calm),
    };
    bars_in(
        lit,
        total,
        if calm { size::BARS_CALM } else { size::BARS },
        color,
        t.border_strong,
        marks,
        t,
    )
}

/// [`bars`] at a height and in colors of the caller's.
pub(crate) fn bars_in(
    lit: usize,
    total: usize,
    height: gpui::Rems,
    color: Hsla,
    track: Hsla,
    marks: &[usize],
    t: &Theme,
) -> Div {
    let cells = bar_count(total);
    let lit = bars_lit(lit, total);
    let marked: Vec<usize> = marks
        .iter()
        .filter(|at| **at < total)
        .map(|at| bar_of(*at, total))
        .collect();
    let drawn: Vec<Div> = (0..cells)
        .map(|n| {
            div()
                .flex_1()
                .min_w(size::NONE)
                .h_full()
                .rounded(radius::BAR)
                .bg(if marked.contains(&n) {
                    t.text
                } else if n < lit {
                    color
                } else {
                    track
                })
        })
        .collect();
    // The probe's text is how many bars are drawn.
    let count = SharedString::from(drawn.len().to_string());
    probed(
        div()
            .flex()
            .w_full()
            .min_w(size::NONE)
            .h(height)
            .gap(sp(0.75))
            .children(drawn),
        "bars",
        &count,
    )
}

/// The labels under a row of [`bars`] (`.cols`): each starts at the bar
/// at its index, as `grid-column: n` does, and one in the row's last
/// fifth ends at its bar. `mono` sets them in the code
/// face (`.thr .cols`).
pub fn bar_labels(
    total: usize,
    labels: &[(usize, SharedString)],
    mono: bool,
    t: &Theme,
) -> Div {
    let cells = bar_count(total);
    let style = if mono {
        Type::MICRO.mono()
    } else {
        Type::MICRO
    };
    div()
        .flex()
        .w_full()
        .min_w(size::NONE)
        .h(size::BARS_LABEL)
        .gap(sp(0.75))
        .overflow_hidden()
        .typeset(style)
        .text_color(t.dim)
        .children((0..cells).map(|n| {
            div()
                .relative()
                .flex_1()
                .min_w(size::NONE)
                .h_full()
                .children(
                    labels
                        .iter()
                        .filter(|(at, _)| {
                            *at < total && bar_of(*at, total) == n
                        })
                        .map(|(_, label)| {
                            let label = div()
                                .absolute()
                                .top_0()
                                .whitespace_nowrap()
                                .child(label.clone());
                            // In the row's last fifth it ends at its
                            // bar, so the row's end does not cut it.
                            if n * 5 >= cells * 4 {
                                label.right_0()
                            } else {
                                label.left_0()
                            }
                        }),
                )
        }))
}

/// A measured number set large (`.pv-top b`), in the code face.
pub fn figure(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .typeset(Type::FIGURE)
        .text_color(t.text)
        .child(text.into())
}

/// How sure the decider is that a call breaks a rule (`.pv`): the name
/// of the measure, its value set large, the bars, and what the
/// thresholds on them are called.
pub fn violation_meter(
    name: impl Into<SharedString>,
    value: impl Into<SharedString>,
    lit: usize,
    total: usize,
    labels: &[(usize, SharedString)],
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w(size::NONE)
        .gap(sp(1.75))
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .typeset(Type::SMALL)
                .text_color(t.text_soft)
                .child(name.into())
                .child(figure(value, t)),
        )
        .child(bars(lit, total, BarsLook::Alert, &[], t))
        .child(bar_labels(total, labels, false, t))
}

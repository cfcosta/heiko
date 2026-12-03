//! The composer: where the person writes to a run, or starts one.

use gpui::{AnyElement, Div, div, prelude::*};

use crate::theme::{Design as _, Theme, Type, radius, size, sp};

/// Which composer is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerLook {
    /// Under a run's chat (`.composer`).
    Run,
    /// The new-run screen's (`.composer.new`): larger text, and its
    /// sentence on a line of its own.
    New,
    /// Under a run's chat on a phone (`.ph .composer`).
    Phone,
}

/// The composer's box (`.composer`), with a place for each of its
/// parts: `input` is the text field; `sentence` a [`with_sentence`];
/// `hints` the icon buttons; `actions` the buttons that end it, the
/// send button last.
///
/// [`with_sentence`]: super::with_sentence
pub fn composer_shell(
    input: impl IntoElement,
    sentence: impl IntoElement,
    hints: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    look: ComposerLook,
    t: &Theme,
) -> Div {
    let new = look == ComposerLook::New;
    let shell = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .min_w(size::NONE)
        .gap(sp(2.5))
        .bg(t.card)
        .border_1()
        .border_color(t.border_strong)
        .rounded(radius::BUBBLE);
    let shell = match look {
        ComposerLook::Run => shell
            .mt(sp(5.5))
            .mb(sp(5.))
            .pt(sp(3.5))
            .pr(sp(3.))
            .pb(sp(3.))
            .pl(sp(4.)),
        ComposerLook::New => shell
            .mb(sp(5.))
            .pt(sp(4.5))
            .pr(sp(3.5))
            .pb(sp(3.5))
            .pl(sp(5.)),
        ComposerLook::Phone => shell
            .my(sp(3.))
            .pt(sp(3.5))
            .pr(sp(3.))
            .pb(sp(3.))
            .pl(sp(4.)),
    };
    let hints = div().flex().flex_shrink_0().gap(sp(1.5)).children(hints);
    shell
        .child(
            div()
                .w_full()
                .min_w(size::NONE)
                .typeset(if new {
                    Type::COMPOSER_LARGE
                } else {
                    Type::COMPOSER
                })
                .text_color(t.text)
                .child(input),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(1.5))
                .child(if new {
                    // The sentence takes a line; the rest follows it.
                    div().w_full().min_w(size::NONE).mb(sp(2.)).child(sentence)
                } else {
                    div().min_w(size::NONE).child(sentence)
                })
                .child(if new {
                    hints.mr_auto()
                } else {
                    hints.ml_auto().mr(sp(2.))
                })
                .children(actions),
        )
}

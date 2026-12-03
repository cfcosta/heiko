//! The pieces of the boards of ADR 0075, one function each. Every size,
//! gap and color is the one `docs/design/0075/heiko.css` gives the
//! piece's class, taken from [`crate::theme`]; a piece's doc names its
//! class.
//!
//! A piece takes its data and the theme and returns an element. Callers
//! add ids, clicks and where it sits.

mod badge;
mod buttons;
mod composer;
mod feed;
mod issues;
mod list;
mod measures;
mod panel;
mod phone;
mod sidebar;
mod status;

pub use badge::*;
pub use buttons::*;
pub use composer::*;
pub use feed::*;
pub(crate) use feed::{diff_look, diff_sign, washed};
use gpui::{Div, Rems, SharedString};
pub use issues::*;
pub use list::*;
pub use measures::*;
pub use panel::*;
pub use phone::*;
pub use sidebar::*;
pub use status::*;

use crate::theme::size;

/// Tells the test probe where a piece was drawn.
pub(crate) fn probed(el: Div, kind: &'static str, text: &SharedString) -> Div {
    crate::probe::attach(el, text.clone(), kind, text.clone())
}

/// How far a card hangs in from the feed's line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hang {
    /// Under a feed row on a desktop: 32 px.
    Feed,
    /// Under a feed row on a phone: 30 px.
    Phone,
    /// Not in a feed: no margin at all.
    Flush,
}

impl Hang {
    pub(crate) fn left(self) -> Rems {
        match self {
            Self::Feed => size::FEED_INDENT,
            Self::Phone => size::FEED_INDENT_PHONE,
            Self::Flush => size::NONE,
        }
    }

    pub(crate) fn flush(self) -> bool {
        self == Self::Flush
    }

    /// How big an end card's buttons are under this hang: a phone's
    /// for a finger (`.ph .ask .btn`, 44 px), else `.btn.md`.
    pub fn button(self) -> BtnSize {
        match self {
            Self::Phone => BtnSize::Touch,
            Self::Feed | Self::Flush => BtnSize::Medium,
        }
    }
}

//! heiko's flat-printed design language and shared interactive widgets in Rune.
//!
//! Converts toolkit-agnostic design tokens from [`heiko_ui_data`] into Rune
//! colors, typography, icons, flat-printed components, markdown prose,
//! terminal grids, and text inputs.

pub mod assets;
pub mod components;
pub mod diff;
pub mod input;
pub mod pieces;
pub mod prose;
pub mod terminal;
pub mod theme;

pub use heiko_ui_data::{
    design,
    format,
    markdown,
    probe,
    selection,
    syntax,
    ticker,
};

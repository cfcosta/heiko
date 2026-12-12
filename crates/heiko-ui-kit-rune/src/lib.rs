//! heiko's flat-printed design language and shared interactive widgets in Rune.
//!
//! Converts toolkit-agnostic design tokens from [`heiko_ui_data`] into Rune
//! colors, typography, icons, flat-printed components, and Markdown prose.

pub mod assets;
pub mod components;
pub mod diff;
pub mod pieces;
pub mod prose;
pub mod theme;

pub use heiko_ui_data::{format, markdown, probe, syntax, ticker};

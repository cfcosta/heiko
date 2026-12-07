//! Plain UI values shared by plugins and the interface without a UI toolkit
//! (ADR 0055): design tokens, tones, tool kinds, icon names, number
//! formatting, unified diff parsing, markdown blocks, syntax
//! highlighting, text selection across texts, the probe's layout laws,
//! the design lint, and tickers.

pub mod assets;
pub mod design;
pub mod diff;
pub mod format;
pub mod markdown;
pub mod probe;
pub mod selection;
pub mod syntax;
pub mod theme;
pub mod ticker;

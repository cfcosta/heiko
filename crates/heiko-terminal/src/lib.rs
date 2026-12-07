//! A terminal for tool output, on libghostty-vt
//! (`docs/decisions/0010-terminal-rendering.md`).
//!
//! - [`Terminal`] wraps a libghostty-vt terminal: feed it bytes with
//!   [`Terminal::write`], read its plain text with [`Terminal::text`]
//!   (what a model sees), a replayable VT rendering with
//!   [`Terminal::vt`], and a styled [`Screen`] with
//!   [`Terminal::snapshot`] (what a renderer draws).
//! - [`Scroller`], [`Selection`], [`glyph`] and [`layout`] are the pure
//!   parts of drawing one, and [`Palette`] the colors it draws in.
//!
//! The crate depends on no other heiko crate and does no I/O of its
//! own, so it builds wherever libghostty-vt does. Running a program
//! under a pseudo-terminal is `heiko-terminal-pty`'s, which is Unix
//! only.
//!
//! # Threads
//!
//! libghostty-vt is not thread-safe, so [`Terminal`] is neither `Send`
//! nor `Sync`: create it on the thread that uses it and keep it there.
//! [`Screen`] and [`Line`] are plain data and cross threads freely.

mod error;
pub mod glyph;
pub mod layout;
mod palette;
mod rebuild;
mod screen;
mod scroll;
mod selection;
mod terminal;

// The -sys crate is a direct dependency only to turn on its
// `pkg-config` feature: the library comes from the Nix flake, never
// from git and Zig at build time.
use libghostty_vt_sys as _;

pub use crate::{
    error::Error,
    palette::Palette,
    screen::{
        Color,
        Cursor,
        CursorShape,
        Line,
        Rgb,
        Screen,
        Style,
        TextRun,
        Underline,
    },
    scroll::{ScrollTo, Scroller},
    selection::{Point, Selection, text_of},
    terminal::{Options, Size, Terminal},
};

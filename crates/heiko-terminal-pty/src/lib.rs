//! Runs a program under a Unix pseudo-terminal and streams what it
//! writes, through heiko-terminal
//! (`docs/decisions/0010-terminal-rendering.md`).
//!
//! [`Command`] runs a program under a pseudo-terminal of a fixed size
//! and streams what it writes, in order, as [`Event`]s, with a
//! [`heiko_terminal::Terminal`] fed on its own thread for the plain
//! text. [`Killer`] kills a run's process group and [`Input`] writes to
//! an interactive one's terminal, from any thread.
//!
//! This is the Unix-only half of the terminal: `rustix`'s pseudo-
//! terminals, `libc`'s signals and tokio's processes. heiko-terminal
//! itself does no I/O, so the interface crates that only draw a
//! terminal build on every target.
//!
//! # Threads
//!
//! Everything a [`Run`] produces is plain data and crosses threads
//! freely. The runner keeps its own `Terminal` (which is neither `Send`
//! nor `Sync`) on a thread of its own.

mod run;
mod stream;

pub use crate::run::{
    Command,
    DEFAULT_IDLE,
    DEFAULT_PREVIEW_INTERVAL,
    DEFAULT_REPLAY_CAP,
    Event,
    Finished,
    Input,
    Killer,
    Replay,
    Run,
};

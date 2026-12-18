//! What external CLI-driven agent providers (such as Claude Code and
//! Antigravity CLI) share. A plugin describes its CLI on a marker type
//! (`ui::CliPlugin`, and `runner::CliBackend` on the host) and gets:
//! - its UI half, with flat printed `points::MODELS` and `points::SETUP`
//!   panels and `points::CARD` steps (`ui`),
//! - its host half and its `heiko.provider` (`host`, behind the `host`
//!   feature),
//! - the run loop that drives the CLI and keeps its session (`runner`),
//! - binary detection, version probing, and cancel-safe NDJSON subprocess
//!   streaming (`process`),
//! - shared configuration, status, and actions (`config`),
//! - first-class Spine `Step` presenters for external CLI tools (`step`).

pub mod config;
#[cfg(feature = "host")]
pub mod host;
#[cfg(feature = "host")]
pub mod process;
#[cfg(feature = "host")]
mod provider;
#[cfg(feature = "host")]
pub mod runner;
pub mod step;
pub mod ui;

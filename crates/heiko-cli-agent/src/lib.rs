//! Shared building blocks for external CLI-driven agent providers
//! (such as Claude Code and Antigravity CLI):
//! - binary detection, version probing, and cancel-safe NDJSON subprocess
//!   streaming (`process`, behind the `host` feature),
//! - shared configuration, status, and actions (`config`),
//! - flat printed `points::MODELS` and `points::SETUP` UI panels (`ui`),
//! - first-class Spine `Step` presenters for external CLI tools (`step`).

pub mod config;
#[cfg(feature = "host")]
pub mod process;
#[cfg(feature = "host")]
pub mod provider;
pub mod step;
pub mod ui;

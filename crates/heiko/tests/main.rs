//! Desktop UI / Rune integration tests of the composed `heiko` app, in one
//! binary: linking one rather than one per file is most of what building the
//! tests costs (docs/reference/testing.md, "One binary per crate").
//!
//! Headless host integration tests live in `crates/heiko-host-app/tests/`.

mod common;

mod chat;
mod direnv;
mod issues_model;
mod mcp;
mod pr_shipping_model;
mod workspace;

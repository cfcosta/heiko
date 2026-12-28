//! What desktop tests share: the Rune screen harness plus the headless
//! host fixtures re-exported from `heiko_host_app::testing`.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

pub mod screen;

pub use heiko_host_app::testing::*;

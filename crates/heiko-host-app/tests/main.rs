//! Headless integration tests of the composed `heiko-host-app` (host +
//! plugins, without Rune or desktop UI), in one binary: linking one rather
//! than one per file is most of what building the tests costs
//! (docs/reference/testing.md, "One binary per crate").

mod common;

mod compaction;
mod crash_model;
mod host;
mod kernel;
mod launch;
mod notify;
mod perf;
mod plugin_services;
mod pr_open;
mod push;
mod restart;

//! Every integration test of heiko-remote, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

mod crash_window;
mod feed;
mod network_model;
mod outbox;
mod remote;
mod save_fails;
mod support;

//! Every integration test of heiko-direnv, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

mod common;

mod host;
mod inbox;
mod real_direnv;

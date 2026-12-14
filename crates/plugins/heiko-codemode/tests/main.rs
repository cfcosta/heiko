//! Every integration test of heiko-codemode, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

mod format;
mod result;
mod store;

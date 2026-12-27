//! Every integration test of heiko-agent, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

mod common;
mod testing;

mod agent_loop;
mod compile;
mod context;
mod context_mirror;
mod loop_model;
mod nested;
mod output;
mod plugin;
mod retry;
mod schema;
mod sessions;
mod store_failure;
mod symbolic_io;
mod tool;
mod transcript_laws;
mod transport;
mod validation;

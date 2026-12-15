//! Every integration test of heiko-agent, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

mod common;
mod testing;

mod agent_loop;
mod compile;
mod context;
mod context_mirror;
mod driver;
mod examples;
mod limits;
mod loop_model;
mod nested;
mod output;
mod plugin;
mod records;
mod retry;
mod schema;
mod store_failure;
mod symbolic_io;
mod tool;
mod transcript_fork_laws;
mod validation;
mod workflow;

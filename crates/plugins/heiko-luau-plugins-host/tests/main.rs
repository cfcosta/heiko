//! Every integration test of heiko-luau-plugins-host, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

mod common;

mod actors;
mod agent;
mod agents;
mod client_outputs_host_save;
mod client_sdk;
mod desktop;
mod dispatch;
mod files;
mod forge_urls;
mod forms;
mod infer;
mod install;
mod machines;
mod package;
mod parity;
mod parity_table;
mod projects;
mod properties;
mod registry;
mod rewrite;
mod runtime;
mod skill;
mod std;
mod store;
mod tool_model;
mod writes;

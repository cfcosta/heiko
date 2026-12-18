//! Every integration test of heiko-luau-plugins, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

#[cfg(feature = "host")]
mod common;

#[cfg(feature = "host")]
mod actors;
#[cfg(feature = "host")]
mod agent;
#[cfg(feature = "host")]
mod agents;
#[cfg(feature = "host")]
mod desktop;
#[cfg(feature = "host")]
mod dispatch;
#[cfg(feature = "host")]
mod files;
#[cfg(feature = "host")]
mod forge_urls;
#[cfg(feature = "host")]
mod forms;
#[cfg(feature = "host")]
mod infer;
#[cfg(feature = "host")]
mod install;
#[cfg(feature = "host")]
mod machines;
#[cfg(feature = "host")]
mod package;
mod packages;
#[cfg(feature = "host")]
mod projects;
#[cfg(feature = "host")]
mod properties;
#[cfg(feature = "host")]
mod registry;
#[cfg(feature = "host")]
mod rewrite;
#[cfg(feature = "host")]
mod runtime;
#[cfg(feature = "host")]
mod skill;
#[cfg(feature = "host")]
mod std;
#[cfg(feature = "host")]
mod store;
#[cfg(feature = "host")]
mod tool_model;
#[cfg(feature = "host")]
mod writes;

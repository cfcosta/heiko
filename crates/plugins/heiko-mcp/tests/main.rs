//! Every integration test of heiko-mcp, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

#[cfg(feature = "host")]
mod common;

#[cfg(feature = "host")]
mod auth;
mod config;
#[cfg(feature = "host")]
mod connection;
#[cfg(feature = "host")]
mod lifecycle_model;
mod names;
#[cfg(feature = "host")]
mod oauth;
mod page;
#[cfg(feature = "host")]
mod plugin;
#[cfg(feature = "host")]
mod pool;
#[cfg(feature = "host")]
mod prompts;
#[cfg(feature = "host")]
mod resources;
#[cfg(feature = "host")]
mod results;
#[cfg(feature = "host")]
mod subscriptions;
#[cfg(feature = "host")]
mod ui;

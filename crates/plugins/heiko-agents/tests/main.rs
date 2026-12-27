//! Every integration test of heiko-agents, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

#[cfg(feature = "host")]
mod agents;
mod alert;
mod common;
mod inbox;
#[cfg(feature = "host")]
mod registry;
#[cfg(feature = "host")]
mod resources;
#[cfg(feature = "host")]
mod sandbox;
mod shown;
#[cfg(feature = "host")]
mod skill;
#[cfg(feature = "host")]
mod streams;
#[cfg(feature = "host")]
mod talk;
mod types;

mod message;

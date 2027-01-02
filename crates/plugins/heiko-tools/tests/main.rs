//! Every integration test of heiko-tools, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

#[cfg(feature = "host")]
mod common;

#[cfg(feature = "host")]
mod act;
#[cfg(feature = "host")]
mod agent;
#[cfg(feature = "host")]
mod artifact_ranges;
#[cfg(feature = "host")]
mod edit;
#[cfg(feature = "host")]
mod exec;
#[cfg(feature = "host")]
mod exec_launch;
#[cfg(feature = "host")]
mod find;
#[cfg(feature = "host")]
mod github;
#[cfg(feature = "host")]
mod grep;
#[cfg(feature = "host")]
mod http;
#[cfg(feature = "host")]
mod image;
#[cfg(feature = "host")]
mod lock;
#[cfg(feature = "host")]
mod ls;
#[cfg(feature = "host")]
mod path;
#[cfg(feature = "host")]
mod read;
#[cfg(feature = "host")]
#[cfg(feature = "host")]
mod truncate;
mod ui;
#[cfg(feature = "host")]
mod write;

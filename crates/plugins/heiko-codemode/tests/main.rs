//! Every integration test of heiko-codemode, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

#[cfg(feature = "host")]
mod common;

#[cfg(feature = "host")]
mod artifacts;
#[cfg(feature = "host")]
mod decide;
mod format;
#[cfg(feature = "host")]
mod http;
#[cfg(feature = "host")]
mod infer_recursive;
#[cfg(feature = "host")]
mod infer_tool;
#[cfg(feature = "host")]
mod inference;
#[cfg(feature = "host")]
mod inference_budget;
#[cfg(feature = "host")]
mod inference_trace;
#[cfg(feature = "host")]
mod json;
#[cfg(feature = "host")]
mod map;
#[cfg(feature = "host")]
mod mapping;
#[cfg(feature = "host")]
mod module_loading;
#[cfg(feature = "host")]
mod options;
#[cfg(feature = "host")]
mod plugin;
mod result;
#[cfg(feature = "host")]
mod sandbox;
#[cfg(feature = "host")]
mod search;
#[cfg(feature = "host")]
mod signature;
mod store;
#[cfg(feature = "host")]
mod ui;
#[cfg(feature = "host")]
mod wakes;

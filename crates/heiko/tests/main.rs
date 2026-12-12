//! Full-stack integration tests of the composed `heiko` desktop app (host +
//! plugins), in one binary: linking one rather than one per file is most of
//! what building the tests costs (docs/reference/testing.md, "One binary per
//! crate").

mod common;

mod chat;
mod compaction;
mod constitution;
mod crash_model;
mod direnv;
mod goal;
mod host;
mod issues_model;
mod kernel;
mod landings_at_once_model;
mod launch;
mod local_repositories;
mod mcp;
mod megamerge;
mod notify;
mod perf;
mod plugin_services;
mod pr_open;
mod pr_shipping_model;
mod push;
mod reasoning;
mod restart;
mod update;

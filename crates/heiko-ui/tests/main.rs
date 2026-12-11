//! Every integration test of heiko-ui, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

mod common;

mod compaction;
mod constitution;
mod crash_model;
mod direnv;
mod goal;
mod headless_workspace;
mod host;
mod issues_model;
mod kernel;
mod landings_at_once_model;
mod megamerge;
mod notify;
mod perf;
mod phone_views;
mod plugin_services;
mod pr_shipping_model;
mod push;
mod queue_model;
mod reasoning;
mod restart;
mod shipping_coordinator_model;
mod sync_seam_model;
mod update;

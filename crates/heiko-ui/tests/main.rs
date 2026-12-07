//! Every integration test of heiko-ui, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

mod common;
#[path = "common/sync.rs"]
mod sync;

mod ask;
mod ask_model;
mod compaction;
mod constitution;
mod crash_model;
mod direnv;
mod direnv_ui;
mod forecast;
mod goal;
mod headless_workspace;
mod host;
mod host_phone_parity_model;
mod issues_model;
mod kernel;
mod landing;
mod landings_at_once_model;
mod later_end_model;
mod local;
mod notify;
mod offline_model;
mod perf;
mod phone_model;
mod phone_views;
mod phones;
mod plugin_services;
mod plugins_model;
mod pr_shipping_model;
mod projects_model;
mod push;
mod queue_model;
mod reasoning;
mod restart;
mod sync_model;
mod todo_model;
mod todo_sync_model;
mod update;
mod views;
mod watcher_ui;
mod workspace;

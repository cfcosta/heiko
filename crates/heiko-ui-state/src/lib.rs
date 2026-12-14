//! Toolkit-free UI state, view models, CRDTs, headless workspace, and remote
//! state machine shared by heiko's Rune (`heiko-ui-rune`) and headless
//! (`heiko-ui`) frontends.

pub mod active;
pub mod attention;
pub mod blobs;
pub mod catalog;
pub mod class_a;
pub mod class_b;
pub mod client_edit_sessions;
pub mod client_field_upgrade;
pub mod client_fields;
pub mod client_graph_replica;
pub mod client_navigation;
pub mod client_operations;
pub mod client_preferences;
pub mod client_reads;
pub mod client_release_activation;
pub mod client_release_cache;
#[cfg(test)]
mod client_release_model;
pub mod client_release_selection;
pub mod client_saved_frontier;
pub mod client_workspace;
pub mod crew;
pub mod launch;
pub mod models;
pub mod pairing;
pub mod phones;
pub mod plugins;
pub mod project_workspace;
pub mod pull_request;
pub mod queue;
pub mod remote;
pub mod route;
pub mod setup;
pub mod ship;
pub mod stretch;
#[cfg(test)]
pub(crate) mod test_support;
pub mod titles;
pub mod update;
pub mod view;
pub mod workspace;

pub use heiko_ui_data::{assets, theme};
pub use workspace::{SystemBars, WorkspaceEvent};

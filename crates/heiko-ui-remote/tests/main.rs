//! Every integration test of heiko-ui-remote, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").
mod activity;
mod agents;
mod attention;
mod class_a_crash_model;
mod composer_hint;
mod core_names_no_plugin;
mod design;
mod feed_laws;
mod inbox;
mod issues;
mod landed_itself;
mod live_reload_laws;
mod merkle_fixed_point;
mod markdown;
mod mirror_convergence_laws;
mod own_repo;
mod phone_without_plugins;
mod plugin_keys;
mod plugins_sidebar;
mod project_actions;
mod project_laws;
mod remote_pairing;
mod remote_window;
mod repo_model;
mod repositories;
mod setup_steps;
mod shell;
mod sidebar;
mod system_bars;
mod table_layout;
mod terminal;

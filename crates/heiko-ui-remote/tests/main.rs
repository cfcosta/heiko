//! Every integration test of heiko-ui-remote, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").
mod activity;
mod agents;
mod attention;
mod composer_hint;
mod core_names_no_plugin;
mod design;
mod feed_laws;
mod fresh_main;
mod home_list;
mod issues;
mod landed_itself;
mod live_reload_laws;
mod markdown;
mod mirror_convergence_laws;
mod own_repo;
mod phone_without_plugins;
mod plugin_keys;
mod plugins_sidebar;
mod project_laws;
mod remote_pairing;
mod remote_window;
mod project_actions;
mod repo_model;
mod repositories;
mod run_repositories;
mod setup_steps;
mod shell;
mod sidebar;
mod system_bars;
mod table_layout;
mod terminal;

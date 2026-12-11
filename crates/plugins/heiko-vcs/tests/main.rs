//! Every integration test of heiko-vcs, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

#[cfg(feature = "host")]
mod common;

#[cfg(feature = "host")]
mod bookmarks;
#[cfg(feature = "host")]
mod checkout;
#[cfg(feature = "host")]
mod clone_trunk_config;
#[cfg(feature = "host")]
mod concurrent_runs;
#[cfg(feature = "host")]
mod conflict_snapshots;
#[cfg(feature = "host")]
mod entered_repos;
#[cfg(feature = "host")]
mod fork_model;
#[cfg(feature = "host")]
mod git_lock;
#[cfg(feature = "host")]
mod ids;
#[cfg(feature = "host")]
mod immutable;
#[cfg(feature = "host")]
mod immutable_config;
#[cfg(feature = "host")]
mod import_model;
#[cfg(feature = "host")]
mod init;
#[cfg(feature = "host")]
mod inspect;
#[cfg(feature = "host")]
mod jj_cli_repo_format;
#[cfg(feature = "host")]
mod jj_config;
#[cfg(feature = "host")]
mod jj_config_model;
#[cfg(feature = "host")]
mod land;
#[cfg(feature = "host")]
mod local_setup;
#[cfg(feature = "host")]
mod main_workspace;
#[cfg(feature = "host")]
mod megamerge;
#[cfg(feature = "host")]
mod megamerge_model;
#[cfg(feature = "host")]
mod merged_operations;
#[cfg(feature = "host")]
mod model;
#[cfg(feature = "host")]
mod operations_jj_cli;
#[cfg(feature = "host")]
mod push_config;
#[cfg(feature = "host")]
mod push_model;
#[cfg(feature = "host")]
mod run_heads;
#[cfg(feature = "host")]
mod run_workspace;
#[cfg(feature = "host")]
mod runs_model;
#[cfg(feature = "host")]
mod snapshot;
#[cfg(feature = "host")]
mod snapshot_config_model;
#[cfg(feature = "host")]
mod sub_agent_finalization;
#[cfg(feature = "host")]
mod sub_agent_model;
#[cfg(feature = "host")]
mod sub_agent_restart;
#[cfg(feature = "host")]
mod sub_agents;
#[cfg(feature = "host")]
mod sweep;
#[cfg(feature = "host")]
mod tools;
#[cfg(feature = "host")]
mod turns_model;
mod ui;
#[cfg(feature = "host")]
mod update_model;
#[cfg(feature = "host")]
mod working_copy_config;
#[cfg(feature = "host")]
mod workspaces_model;
#[cfg(feature = "host")]
mod worktrees;

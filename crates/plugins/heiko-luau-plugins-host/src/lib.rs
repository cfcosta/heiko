//! heiko-luau-plugins' host half
//! ([ADR 0027](../../../docs/decisions/0027-luau-plugins.md),
//! ADR 0030): reading a plugins folder, loading each plugin, and
//! running its hooks in a fresh codemode VM. What a plugin declares, and
//! how every interface draws it, is `heiko-luau-plugins`'.
//!
//! - `runtime`: reading a folder, loading it, calling its hooks.
//! - `agent`: the active plugins, as one agent plugin of a run.
//! - `registry`: the repository's plugins, as the host keeps them.

pub mod actor;
pub mod agent;
pub mod agents_bridge;
pub mod archive;
pub mod built_in;
pub mod chats;
pub mod client_bundle;
pub mod client_contract;
pub mod client_fixture;
pub mod client_import_graph;
pub mod client_pins;
pub mod client_services;
pub mod desktop;
pub mod files;
pub mod forms;
mod half;
pub mod hegel;
pub mod infer;
pub mod jobs;
pub mod looping;
pub mod mailbox;

pub mod packages;
pub mod parity;
pub mod place;
pub mod pool;
pub mod registry;
pub mod remote;
pub mod rewrite;
pub mod runtime;
pub mod scaffold;
pub mod search;
pub mod skill;
pub mod slots;
pub mod source_roles;
pub mod store;
pub mod testing;

pub use half::{LuauPackageRuntime, LuauPluginsHost};
// What a plugin declares, from the interface half, by the paths the
// host half has always used.
use heiko_luau_plugins::{
    ActionDone,
    Declaration,
    Entry,
    HEIKO_MODULE,
    NAME,
    Overview,
    REPO,
    Record,
    SKILL,
    SettingsPage,
    Standing,
    TestResult,
    ToolSpec,
    settings,
};

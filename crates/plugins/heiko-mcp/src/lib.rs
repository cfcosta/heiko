//! Connects a heiko agent to MCP servers and adds their tools
//! (`docs/reference/mcp.md`): the Servers page, MCP tools' cards, config
//! format, and (behind the default `host` feature, ADR 0030) the rmcp
//! connections, OAuth sign-in, and resource tools.
//!
//! - [`config`]: the `mcpServers` format and where servers come from.
//! - [`names`]: the tools' names and the servers' namespaces.
//! - [`prompts`]: servers' prompts as composer commands.
//! - [`ui`]: the plugin with its UI, [`McpUi`] (ADR 0017): the Servers
//!   page and MCP tools' cards.

#[cfg(feature = "host")]
pub mod auth;
#[cfg(feature = "host")]
mod client;
pub mod config;
#[cfg(feature = "host")]
pub mod connection;
#[cfg(feature = "demo")]
pub mod demo;
#[cfg(feature = "host")]
mod half;
pub mod info;
pub mod names;
#[cfg(feature = "host")]
mod plugin;
#[cfg(feature = "host")]
pub mod pool;
pub mod prompts;
#[cfg(feature = "host")]
pub mod resources;
#[cfg(feature = "host")]
pub mod results;
#[cfg(feature = "host")]
pub mod tool;
pub mod ui;

#[cfg(feature = "host")]
pub use half::{Host, McpHost, Place, RunServers, apply};
#[cfg(feature = "host")]
pub use plugin::{
    DESCRIPTION_LIMIT,
    McpPlugin,
    McpPluginBuilder,
    SERVERS_INTRO,
    SERVERS_LIMIT,
    STARTUP_WAIT,
    servers_block,
};
pub use ui::McpUi;

/// The name the plugin goes by in events and errors.
pub const NAME: &str = "heiko-mcp";

//! The session loop, tools, plugins, context edits and limits.
//! An [`agent::Agent`] starts or resumes one session per invocation.
//! The host routes messages and work between named agents.

pub mod agent;
pub mod context;
pub mod context_mirror;
pub mod error;
pub mod event;
pub mod external;
pub mod launch;
pub mod limits;
pub mod output;
pub mod plugin;
mod record;
pub mod runner;
pub mod schema;
pub mod symbolic_io;
pub mod tool;
pub mod validation;

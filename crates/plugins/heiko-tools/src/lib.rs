//! Coding tools for heiko agents (`read`, `exec_command`, `write_stdin`,
//! `edit`, `write`, `grep`, `find`, `ls`, `http`) and their UI cards
//! (`docs/reference/tools.md`).
//!
//! Without the `host` feature, only the interface half (`artifact_grant`
//! shapes, `details`, and `ui`) is compiled so clients can render tool cards
//! without linking host execution dependencies (ADR 0030).

pub mod artifact_grant;
#[cfg(feature = "host")]
pub mod artifact_read;
#[cfg(feature = "host")]
pub mod beneath;
#[cfg(feature = "host")]
mod blocking;
pub mod details;
#[cfg(feature = "host")]
pub mod edit;
#[cfg(feature = "host")]
pub mod errno;
/// Unix only: it runs commands in their own process group.
#[cfg(all(feature = "host", unix))]
pub mod exec;
#[cfg(feature = "host")]
pub mod find;
#[cfg(feature = "host")]
pub mod grep;
#[cfg(feature = "host")]
mod half;
#[cfg(feature = "host")]
pub mod http;
#[cfg(feature = "host")]
pub mod image;
#[cfg(feature = "host")]
pub mod lock;
#[cfg(feature = "host")]
pub mod ls;
#[cfg(feature = "host")]
pub mod path;
#[cfg(all(feature = "host", unix))]
pub mod plugin;
#[cfg(feature = "host")]
pub mod read;
#[cfg(feature = "host")]
pub use heiko_net::secrets;
#[cfg(feature = "host")]
pub mod truncate;
pub mod ui;
#[cfg(feature = "host")]
pub mod write;

#[cfg(feature = "host")]
pub use half::{Tools, ToolsHost};
pub use ui::ToolsUi;

#[cfg(feature = "host")]
pub const ABORTED: &str = "Operation aborted";

/// The JSON Schema of `T`, for a tool's arguments or its result.
#[cfg(feature = "host")]
pub(crate) fn schema_of<T: schemars::JsonSchema>() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(T))
        .expect("a generated schema is valid JSON")
}

/// A search that could not start: its glob or its pattern does not
/// parse. The model reads the parser's own message.
#[cfg(feature = "host")]
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error(transparent)]
    Glob(#[from] globset::Error),
    #[error(transparent)]
    Filter(#[from] ignore::Error),
    #[error(transparent)]
    Pattern(#[from] grep_regex::Error),
}

#[cfg(feature = "host")]
impl From<SearchError> for heiko_agent::tool::ToolError {
    fn from(error: SearchError) -> Self {
        Self::other(error)
    }
}

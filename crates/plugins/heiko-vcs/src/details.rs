//! What the tools put in their results' details, and what landing a
//! run does: the shapes the cards read, with or without the host half.

pub use heiko_ui_data::format::byte_size;
pub use heiko_ui_plugin::vcs::{
    ChangeInfo,
    ChangeKind,
    ChangedPath,
    Landing,
    SPAWN,
};
use serde::{Deserialize, Serialize};

/// The names the model calls the reading tools by.
pub const STATUS: &str = "vcs_status";
pub const DIFF: &str = "vcs_diff";
pub const LOG: &str = "vcs_log";
pub const SHOW: &str = "vcs_show";
/// The name the model commits with.
pub const COMMIT: &str = "vcs_commit";

/// A new file the snapshot left out of `@` for its size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TooLarge {
    pub path: String,
    /// Its size in bytes.
    pub size: u64,
    /// The largest new file the snapshot takes, in bytes: the jj
    /// config's `snapshot.max-new-file-size`.
    pub max_size: u64,
}

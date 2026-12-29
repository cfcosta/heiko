//! Typed command and listing details shared by the host and client.

use serde::{Deserialize, Serialize};

/// What `ls` found, for callers that draw it (`docs/reference/tools.md`,
/// "ls"). The model never sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    /// The directory listed, resolved against the root.
    pub dir: String,
    /// The entries the model got, in its order.
    pub entries: Vec<Entry>,
    /// The listing stopped at the entry limit or the byte cap.
    pub truncated: bool,
}

/// One entry of a [`Listing`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    /// A file's size in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// When it last changed, in seconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    /// How many entries a directory holds, when it can be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<u64>,
    /// Where a symlink points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// `.gitignore` leaves it out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignored: bool,
}

/// What an entry is. A symlink says whether it leads to a directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Dir,
    File,
    Symlink,
    SymlinkDir,
}

impl EntryKind {
    pub fn is_dir(self) -> bool {
        matches!(self, Self::Dir | Self::SymlinkDir)
    }
}

/// Only a finished process can have an exit code. A synchronously
/// finished command may have no process handle to display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum CommandStatus {
    Running {
        process: i32,
        elapsed_ms: u64,
    },
    Exited {
        process: Option<i32>,
        elapsed_ms: u64,
        exit_code: i32,
    },
}

impl CommandStatus {
    pub fn process(self) -> Option<u64> {
        let id = match self {
            Self::Running { process, .. } => process,
            Self::Exited { process, .. } => process?,
        };
        id.try_into().ok()
    }

    pub fn parse(details: &serde_json::Value) -> Result<Self, &'static str> {
        let term = details.get("term").ok_or("Command details are missing")?;
        Self::deserialize(term).map_err(|_| "Command details are malformed")
    }

    #[cfg(all(feature = "host", unix))]
    pub fn details(self) -> serde_json::Value {
        serde_json::json!({ "term": self })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::CommandStatus;

    #[test]
    fn a_running_command_cannot_have_an_exit_code() {
        for term in [
            json!({"status":"running", "process":1, "elapsedMs":0, "exitCode":0}),
            json!({"status":"running", "elapsedMs":0}),
            json!({"status":"exited", "process":1, "elapsedMs":0}),
            json!({"status":"exited", "exitCode":"0", "elapsedMs":0}),
        ] {
            assert!(CommandStatus::parse(&json!({"term":term})).is_err());
        }
    }
}

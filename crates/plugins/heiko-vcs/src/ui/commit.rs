//! What a `vcs_commit` tool result carries, parsed from its details
//! payload: the committed change, its parent, the new working copy, and
//! the files that went into each.

use heiko_ui_data::format::counted;
use serde::Deserialize;
use serde_json::Value;

use super::{
    change_diff::{FileDiff, files_of},
    change_log::Change,
};
use crate::{ChangeInfo, ChangedPath};

/// What a `vcs_commit` result shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// The change the commit made.
    pub change: Change,
    /// The change it sits on, when it has one.
    pub parent: Option<Change>,
    /// The new `@` on top of it.
    pub working_copy: Change,
    /// What the change holds against its parent.
    pub files: Vec<FileDiff>,
    pub truncated: bool,
    /// What stays in `@`, uncommitted.
    pub left: Vec<FileDiff>,
    pub left_truncated: bool,
}

#[derive(Deserialize)]
struct Details {
    committed: ChangeInfo,
    working_copy: ChangeInfo,
    parent: Option<ChangeInfo>,
    files: Vec<ChangedPath>,
    diff: String,
    truncated: bool,
    #[serde(default)]
    left_files: Vec<ChangedPath>,
    #[serde(default)]
    left_diff: String,
    #[serde(default)]
    left_truncated: bool,
}

impl Commit {
    /// Reads a `vcs_commit` result's details. `None` when they are not
    /// that shape.
    pub fn parse(details: &Value) -> Option<Self> {
        let details = Details::deserialize(details).ok()?;
        Some(Self {
            change: Change::new(details.committed),
            parent: details.parent.map(Change::new),
            working_copy: Change::new(details.working_copy),
            files: files_of(&details.diff, &details.files, details.truncated),
            truncated: details.truncated,
            left: files_of(
                &details.left_diff,
                &details.left_files,
                details.left_truncated,
            ),
            left_truncated: details.left_truncated,
        })
    }

    /// The closed card's count: `2 files`, or `1 of 3 files committed`
    /// when some stayed in `@`.
    pub fn label(&self) -> String {
        if self.left.is_empty() {
            counted(self.files.len(), "file")
        } else {
            format!(
                "{} of {} committed",
                self.files.len(),
                counted(self.files.len() + self.left.len(), "file")
            )
        }
    }
}

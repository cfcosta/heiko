//! The `vcs_commit` card, as a view tree (ADR 0045), drawn as the
//! stack the commit made, each change a row: the new working copy on
//! top, the new change under it (the one with an icon), and the parent
//! below. Each has its files in a card under it, so a commit that took
//! only some paths shows what went into the change and what stayed in
//! `@`.

use heiko_ui_plugin::tree::{Node, State};
use serde::Deserialize;
use serde_json::Value;

use super::{
    change_diff::{FileDiff, files_of},
    change_log::Change,
    change_row,
    diff_card::message,
    file_rows,
    first_line,
    status,
};
use crate::{ChangeInfo, FileChange};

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
    files: Vec<FileChange>,
    diff: String,
    truncated: bool,
    #[serde(default)]
    left_files: Vec<FileChange>,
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
        let files = |count: usize| match count {
            1 => "1 file".to_owned(),
            count => format!("{count} files"),
        };
        if self.left.is_empty() {
            files(self.files.len())
        } else {
            format!(
                "{} of {} committed",
                self.files.len(),
                files(self.files.len() + self.left.len())
            )
        }
    }
}

/// The card's head: the change's first line.
pub fn summary(commit: &Commit) -> String {
    first_line(&commit.change)
}

/// A change's row, and `under` it in a card, when there is any: its
/// message, its files.
fn step(row: Node, under: Vec<Node>) -> Vec<Node> {
    let mut step = vec![row];
    if !under.is_empty() {
        step.push(Node::Card { children: under });
    }
    step
}

/// The stack the commit made, a row each: `@` on top with what stayed
/// in it, the new change (the one with the icon of what is done) with
/// its message and files, and the parent below.
pub fn body(commit: &Commit) -> Node {
    let change = &commit.change;
    let working_copy = Node::Change {
        id: (!commit.left.is_empty())
            .then(|| commit.working_copy.short_id().to_owned()),
        title: match commit.left.len() {
            0 => "new working copy · empty".to_owned(),
            1 => "working copy · still holds 1 file".to_owned(),
            n => format!("working copy · still holds {n} files"),
        },
        mono: false,
        named: false,
        trailing: Vec::new(),
        to: None,
        action: None,
        args: Value::Null,
    };
    let mut steps = step(
        working_copy,
        file_rows(&commit.left, commit.left_truncated, &|_| false),
    );
    let mut holds = message(change);
    holds.extend(file_rows(&commit.files, commit.truncated, &|_| false));
    let committed = status(State::Met, "Committed");
    steps.extend(step(change_row(change, Some(committed), None), holds));
    if let Some(parent) = &commit.parent {
        steps.push(change_row(parent, None, None));
    }
    Node::Stack { children: steps }
}

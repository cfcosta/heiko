//! The `vcs_commit` card, as a view tree (ADR 0045), drawn as the
//! stack the commit made, each change a row: the new working copy on
//! top, the new change under it (the one with an icon), and the parent
//! below. Each has its files in a card under it, so a commit that took
//! only some paths shows what went into the change and what stayed in
//! `@`.

use heiko_ui_data::format::counted;
use heiko_ui_plugin::tree::{Node, State};
use serde_json::Value;

pub use super::commit::Commit;
use super::{change_row, diff_card::message, file_rows, first_line};

/// The card's head: the change's first line.
pub(crate) fn summary(commit: &Commit) -> String {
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
pub(crate) fn body(commit: &Commit) -> Node {
    let change = &commit.change;
    let working_copy = Node::Change {
        id: (!commit.left.is_empty())
            .then(|| commit.working_copy.short_id().to_owned()),
        title: match commit.left.len() {
            0 => "new working copy · empty".to_owned(),
            n => format!("working copy · still holds {}", counted(n, "file")),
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
    let committed = Node::status(State::Met, "Committed");
    steps.extend(step(change_row(change, Some(committed), None), holds));
    if let Some(parent) = &commit.parent {
        steps.push(change_row(parent, None, None));
    }
    Node::Stack { children: steps }
}

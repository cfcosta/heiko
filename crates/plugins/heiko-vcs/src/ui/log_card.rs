//! The `vcs_log` card, as a view tree (ADR 0045): the working copy, the
//! stack and trunk, newest first, each change a row of the list, with
//! its id, first line, states and bookmarks. A click on a change picks
//! it, and the one picked shows its whole description and ids; which is
//! picked is the plugin's UI state, under [`super::pick_key`].

use heiko_ui_plugin::tree::{KeyValue, Node, State};
use serde_json::json;

use super::{
    Card,
    change_log::{Change, ChangeLog},
    change_row,
    pick,
};

/// The log: every change, newest first, a row each, with the detail of
/// the change picked in a card under its row.
pub(crate) fn body(card: &Card, log: &ChangeLog, picked: Option<&str>) -> Node {
    let mut column: Vec<Node> = log
        .changes()
        .flat_map(|change| pickable(card, change, picked))
        .collect();
    if column.is_empty() {
        column.push(Node::Empty {
            text: "No changes yet.".into(),
        });
    }
    if log.more {
        column
            .push(Node::quiet_mono("older changes are past the call's limit"));
    }
    Node::stack(column)
}

/// A change's row, which a click picks or puts back, the working copy
/// named `@` as jj names it, and the change's detail in a card under it
/// while it is the one picked.
fn pickable(card: &Card, change: &Change, picked: Option<&str>) -> Vec<Node> {
    let id = change.info.change_id.as_str();
    let at = change.info.working_copy.then(|| Node::Pill {
        text: "@".into(),
        mono: true,
    });
    let set = json!({ "key": card.pick_key(), "value": pick(picked, id) });
    let mut rows = vec![change_row(change, at, Some(set))];
    if picked == Some(id) {
        rows.push(Node::Card {
            children: vec![detail(change)],
        });
    }
    rows
}

/// The picked change: its whole description, ids and state.
fn detail(change: &Change) -> Node {
    let info = &change.info;
    let description = info.description.trim();
    let field = |key: &str, value: String| KeyValue {
        key: key.into(),
        value,
    };
    let mut rows = vec![
        field("change", info.change_id.clone()),
        field("commit", info.commit_id.clone()),
        field("state", change.state().join(" · ")),
    ];
    if !info.bookmarks.is_empty() {
        rows.push(field("bookmarks", info.bookmarks.join(", ")));
    }
    Node::stack([
        Node::text(if description.is_empty() {
            "(no description set)"
        } else {
            description
        }),
        Node::Rows { rows },
    ])
}

/// Changes as they sit on a stack, newest first, without picking: a
/// landing's preview and its card in the parent's chat, as a list of
/// changes. The newest, the tip that lands, has the icon of what is
/// ready to land.
pub(crate) fn stack(changes: &[Change]) -> Node {
    Node::Card {
        children: changes
            .iter()
            .enumerate()
            .map(|(n, change)| {
                let tip = (n == 0).then(|| Node::status(State::Ready, "Lands"));
                change_row(change, tip, None)
            })
            .collect(),
    }
}

//! The `vcs_status` card, as a view tree (ADR 0045). Its row is the
//! tool alone, unless a file is in conflict or left out; its body is
//! the files `@` changes, each on a row with its kind and the lines it
//! adds and removes, after the files that hold conflict markers and the
//! new ones left out for their size.

use heiko_ui_plugin::{
    step::Receipt,
    tree::{Node, Tone},
};

use super::{change_status::ChangeStatus, conflict, file_rows, quiet};

/// A stamp on the line: bad while a file holds conflict markers, a
/// warning while a file is left out, else none.
pub fn warning(status: &ChangeStatus) -> Option<Receipt> {
    if !status.conflicts.is_empty() {
        Some(Receipt::stamp("conflicts", Tone::Bad))
    } else if !status.too_large.is_empty() {
        Some(Receipt::stamp("files left out", Tone::Warn))
    } else {
        None
    }
}

/// What `@` holds: the conflicts its files do not list, the files left
/// out, then the files it changes. None when it holds nothing.
pub fn body(status: &ChangeStatus) -> Option<Node> {
    let letter = |text: &str, tone| Node::Toned {
        text: text.into(),
        tone,
        mono: true,
    };
    let mut rows: Vec<Node> = status
        .conflicts
        .iter()
        .filter(|path| !status.files.iter().any(|file| &file.path == *path))
        .map(|path| {
            Node::row([
                letter("!", Tone::Bad),
                Node::Mono { text: path.clone() },
                Node::Spacer,
                conflict(),
            ])
        })
        .collect();
    rows.extend(status.too_large.iter().map(|file| {
        Node::row([
            letter("?", Tone::Warn),
            Node::Mono {
                text: file.path.clone(),
            },
            Node::Spacer,
            quiet(format!(
                "left out · {} over {}",
                crate::byte_size(file.size),
                crate::byte_size(file.max_size)
            )),
        ])
    }));
    rows.extend(file_rows(&status.files, status.truncated, &|path| {
        status.is_conflicted(path)
    }));
    (!rows.is_empty()).then(|| Node::stack(rows))
}

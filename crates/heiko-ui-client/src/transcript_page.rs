//! Typed windowed transcript read and actions keyed by run, stream revision,
//! and logical item identity.

use serde::{Deserialize, Serialize};

pub const LIST: &str = "run-transcript";

pub const LUAU_TYPES: &str = r#"
export type TranscriptRowKind =
    | { read kind: "pending", read index: number }
    | { read kind: "user", read text: string }
    | { read kind: "assistant", read text: string }
    | { read kind: "tool", read verb: string, read subject: string, read receipt: string, read status: string }
    | { read kind: "notice", read label: string, read detail: string?, read error: boolean }
    | { read kind: "turn_end", read turn: number, read can_fork: boolean, read fork_label: string }
    | { read kind: "pictures", read count: number }
    | { read kind: "anchor", read plugin: string, read key: string }
    | { read kind: "other", read label: string }
export type TranscriptRow = {
    read id: string,
    read revision: string,
    read selected: boolean,
    read item: TranscriptRowKind,
}
export type TranscriptPage = {
    read run: string,
    read revision: string,
    read count: number,
    read start: number,
    read anchor_index: number?,
    read follow_tail: boolean,
    read complete: boolean,
    read missing_count: number,
    read rows: { read [number]: TranscriptRow },
}
export type TranscriptPageAction =
    | { read kind: "select", read item: string }
    | { read kind: "fork", read item: string, read turn: number }
    | { read kind: "jump_to_latest" }
"#;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RowKind {
    Pending {
        index: usize,
    },
    User {
        text: String,
    },
    Assistant {
        text: String,
    },
    Tool {
        verb: String,
        subject: String,
        receipt: String,
        status: String,
    },
    Notice {
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        error: bool,
    },
    TurnEnd {
        turn: u32,
        can_fork: bool,
        fork_label: String,
    },
    Pictures {
        count: usize,
    },
    Anchor {
        plugin: String,
        key: String,
    },
    Other {
        label: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub revision: String,
    pub selected: bool,
    pub item: RowKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub run: String,
    pub revision: String,
    pub count: usize,
    pub start: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    pub follow_tail: bool,
    pub complete: bool,
    pub missing_count: usize,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Select { item: String },
    Fork { item: String, turn: u32 },
    JumpToLatest {},
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub run: String,
    pub revision: String,
    pub action: Action,
}

impl Page {
    /// Returns true if the page claims complete history with no missing leaves
    /// and no pending gaps in its loaded window.
    pub fn is_complete_history(&self) -> bool {
        self.complete
            && self.missing_count == 0
            && !self
                .rows
                .iter()
                .any(|row| matches!(row.item, RowKind::Pending { .. }))
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::Select { item } => self.rows.iter().any(|row| {
                row.id == *item && !matches!(row.item, RowKind::Pending { .. })
            }),
            Action::Fork { item, turn } => self.rows.iter().any(|row| {
                row.id == *item
                    && matches!(
                        row.item,
                        RowKind::TurnEnd {
                            turn: row_turn,
                            can_fork: true,
                            ..
                        } if row_turn == *turn
                    )
            }),
            Action::JumpToLatest {} => !self.follow_tail && self.count > 0,
        };
        allowed.then(|| Binding {
            run: self.run.clone(),
            revision: self.revision.clone(),
            action,
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        binding.run == self.run
            && binding.revision == self.revision
            && self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_page() -> Page {
        Page {
            run: "run-a".into(),
            revision: "rev-1".into(),
            count: 3,
            start: 0,
            anchor_index: None,
            follow_tail: false,
            complete: false,
            missing_count: 1,
            rows: vec![
                Row {
                    id: "item-user-0".into(),
                    revision: "rev-1".into(),
                    selected: false,
                    item: RowKind::User {
                        text: "Hello".into(),
                    },
                },
                Row {
                    id: "pending:run-a:1".into(),
                    revision: "rev-1".into(),
                    selected: false,
                    item: RowKind::Pending { index: 1 },
                },
                Row {
                    id: "item-turn-2".into(),
                    revision: "rev-1".into(),
                    selected: false,
                    item: RowKind::TurnEnd {
                        turn: 1,
                        can_fork: true,
                        fork_label: "Fork".into(),
                    },
                },
            ],
        }
    }

    #[test]
    fn transcript_page_rejects_pending_selection_and_stale_run_or_revision() {
        let page = sample_page();
        assert!(!page.is_complete_history());

        // Pending gap cannot be selected.
        assert!(
            page.bind(Action::Select {
                item: "pending:run-a:1".into(),
            })
            .is_none()
        );

        // Live row binds and admits against matching run + revision.
        let select = page
            .bind(Action::Select {
                item: "item-user-0".into(),
            })
            .expect("select binding");
        assert!(page.admits(&select));

        // Switching runs invalidates the binding.
        let mut other_run = page.clone();
        other_run.run = "run-b".into();
        assert!(!other_run.admits(&select));

        // Changing revision (e.g. item replaced at same index) invalidates it.
        let mut changed = page.clone();
        changed.revision = "rev-2".into();
        changed.rows[0].id = "item-user-0-replaced".into();
        assert!(!changed.admits(&select));

        // Fork binds only for matching turn checkpoint.
        let fork = page
            .bind(Action::Fork {
                item: "item-turn-2".into(),
                turn: 1,
            })
            .expect("fork binding");
        assert!(page.admits(&fork));
        assert!(
            page.bind(Action::Fork {
                item: "item-turn-2".into(),
                turn: 2,
            })
            .is_none()
        );

        // JumpToLatest binds only when not following tail.
        let jump = page.bind(Action::JumpToLatest {}).expect("jump binding");
        assert!(page.admits(&jump));
        let mut tail = page;
        tail.follow_tail = true;
        assert!(tail.bind(Action::JumpToLatest {}).is_none());
        assert!(!tail.admits(&jump));
    }
}

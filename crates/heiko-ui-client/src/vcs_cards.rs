//! Bounded VCS tool cards (`vcs_status`, `vcs_diff`, `vcs_show`, `vcs_log`,
//! `vcs_commit`, confirming tools, and `spawn`) with keyed file selection and
//! full-ID change picking for a run's transcript (#377).

use serde::{Deserialize, Serialize};

/// Canonical plugin owner for VCS tool cards.
pub const OWNER: &str = "heiko-vcs";

/// Maximum VCS cards projected per run snapshot.
pub const MAX_CARDS: usize = 64;

/// Maximum files listed before summarizing overflow (matches `heiko-vcs`).
pub const FILES_PEEK: usize = 12;

/// Maximum files projected per interactive diff card.
pub const MAX_FILES_PER_CARD: usize = 64;

/// Maximum log changes projected per `vcs_log` card.
pub const MAX_CHANGES_PER_CARD: usize = 64;

/// Exact file identifier matching `heiko_vcs::ui::file_id`.
pub fn file_id(run: &str, call_id: &str, path: &str) -> String {
    format!("file:{run}:{call_id}:{path}")
}

/// Exact UI state key holding the change picked in a `vcs_log` card,
/// matching `heiko_vcs::ui::pick_key`.
pub fn pick_key(run: &str, call_id: &str) -> String {
    format!("pick:{run}:{call_id}")
}

/// Reserved native diff slot name for an expanded file inside a VCS tool card.
pub fn file_diff_slot(run: &str, call_id: &str, file_id: &str) -> String {
    format!("native/vcs-card-diff/{run}/{call_id}/{file_id}")
}

pub const LUAU_TYPES: &str = concat!(
    "export type VcsCardKind = \"status\" | \"diff\" | \"show\" | \"log\" | \"commit\" | \"confirm\" | \"spawn\" | \"fallback\"\n",
    "export type VcsChangeKind = \"added\" | \"modified\" | \"removed\"\n",
    "export type VcsTooLargeFile = {\n",
    "    read path: string,\n",
    "    read size: number,\n",
    "    read max_size: number,\n",
    "    read summary: string,\n",
    "}\n",
    "export type VcsFileRow = {\n",
    "    read file_id: string,\n",
    "    read path: string,\n",
    "    read kind: VcsChangeKind,\n",
    "    read added: number,\n",
    "    read removed: number,\n",
    "    read conflicted: boolean,\n",
    "    read binary: boolean,\n",
    "    read metadata: string?,\n",
    "    read expanded: boolean,\n",
    "    read diff_slot: string?,\n",
    "    read empty_note: string?,\n",
    "}\n",
    "export type VcsChangeRow = {\n",
    "    read change_id: string,\n",
    "    read short_id: string,\n",
    "    read commit_id: string,\n",
    "    read first_line: string,\n",
    "    read description: string,\n",
    "    read working_copy: boolean,\n",
    "    read conflict: boolean,\n",
    "    read divergent: boolean,\n",
    "    read empty: boolean,\n",
    "    read bookmarks: { read [number]: string },\n",
    "    read state: { read [number]: string },\n",
    "    read selected: boolean,\n",
    "}\n",
    "export type VcsCard = {\n",
    "    read call_id: string,\n",
    "    read tool: string,\n",
    "    read owner: string,\n",
    "    read kind: VcsCardKind,\n",
    "    read subject: string,\n",
    "    read receipt: { read [number]: string },\n",
    "    read warning: string?,\n",
    "    read files: { read [number]: VcsFileRow },\n",
    "    read more_files: number,\n",
    "    read truncated: boolean,\n",
    "    read too_large: { read [number]: VcsTooLargeFile },\n",
    "    read changes: { read [number]: VcsChangeRow },\n",
    "    read more_changes: boolean,\n",
    "    read author: string?,\n",
    "    read parents: { read [number]: string },\n",
    "    read fallback_note: string?,\n",
    "}\n",
    "export type VcsCards = {\n",
    "    read run: string,\n",
    "    read revision: string,\n",
    "    read cards: { read [number]: VcsCard },\n",
    "}\n",
    "export type VcsCardsAction =\n",
    "    | { read kind: \"toggle_file\", read call_id: string, read file_id: string }\n",
    "    | { read kind: \"pick_change\", read call_id: string, read change_id: string }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VcsCardKind {
    Status,
    Diff,
    Show,
    Log,
    Commit,
    Confirm,
    Spawn,
    Fallback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TooLargeFile {
    pub path: String,
    pub size: u64,
    pub max_size: u64,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VcsFileRow {
    pub file_id: String,
    pub path: String,
    pub kind: ChangeKind,
    pub added: usize,
    pub removed: usize,
    pub conflicted: bool,
    pub binary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<String>,
    pub expanded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty_note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VcsChangeRow {
    /// Full change ID (never an abbreviated prefix).
    pub change_id: String,
    pub short_id: String,
    pub commit_id: String,
    pub first_line: String,
    pub description: String,
    pub working_copy: bool,
    pub conflict: bool,
    pub divergent: bool,
    pub empty: bool,
    pub bookmarks: Vec<String>,
    pub state: Vec<String>,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VcsCard {
    pub call_id: String,
    pub tool: String,
    pub owner: String,
    pub kind: VcsCardKind,
    pub subject: String,
    pub receipt: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    pub files: Vec<VcsFileRow>,
    pub more_files: usize,
    pub truncated: bool,
    pub too_large: Vec<TooLargeFile>,
    pub changes: Vec<VcsChangeRow>,
    pub more_changes: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub parents: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    pub cards: Vec<VcsCard>,
}

/// UI-state-only actions (`SET` on `heiko-vcs` UI keys). Zero repository
/// mutation actions exist in this contract.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    ToggleFile { call_id: String, file_id: String },
    PickChange { call_id: String, change_id: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let pinned = match &action {
            Action::ToggleFile {
                call_id,
                file_id: fid,
            } => {
                let card =
                    self.cards.iter().find(|card| card.call_id == *call_id)?;
                if !matches!(card.kind, VcsCardKind::Diff | VcsCardKind::Status)
                {
                    return None;
                }
                let row = card.files.iter().find(|row| row.file_id == *fid)?;
                if row.file_id != file_id(&self.run, call_id, &row.path) {
                    return None;
                }
                format!("{}:{}:{}:{}", self.revision, self.run, call_id, fid)
            }
            Action::PickChange { call_id, change_id } => {
                if change_id.is_empty() {
                    return None;
                }
                let card =
                    self.cards.iter().find(|card| card.call_id == *call_id)?;
                if card.kind != VcsCardKind::Log {
                    return None;
                }
                let row = card
                    .changes
                    .iter()
                    .find(|row| row.change_id == *change_id)?;
                format!(
                    "{}:{}:{}:{}",
                    self.revision, self.run, call_id, row.change_id
                )
            }
        };
        Some(Binding {
            action,
            revision: pinned,
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_file(
        run: &str,
        call_id: &str,
        path: &str,
        expanded: bool,
    ) -> VcsFileRow {
        let fid = file_id(run, call_id, path);
        let diff_slot = expanded.then(|| file_diff_slot(run, call_id, &fid));
        VcsFileRow {
            file_id: fid,
            path: path.into(),
            kind: ChangeKind::Modified,
            added: 3,
            removed: 1,
            conflicted: false,
            binary: false,
            metadata: None,
            expanded,
            diff_slot,
            empty_note: None,
        }
    }

    fn sample_change(
        change_id: &str,
        first_line: &str,
        selected: bool,
    ) -> VcsChangeRow {
        VcsChangeRow {
            change_id: change_id.into(),
            short_id: change_id[..change_id.len().min(8)].into(),
            commit_id: format!("{change_id}-commit"),
            first_line: first_line.into(),
            description: format!("{first_line}\n\nDetails."),
            working_copy: false,
            conflict: false,
            divergent: false,
            empty: false,
            bookmarks: vec![],
            state: vec!["mutable".into()],
            selected,
        }
    }

    fn sample_view() -> View {
        View {
            run: "run-1".into(),
            revision: "rev-1".into(),
            cards: vec![
                VcsCard {
                    call_id: "call-diff-1".into(),
                    tool: "vcs_diff".into(),
                    owner: OWNER.into(),
                    kind: VcsCardKind::Diff,
                    subject: "kmpqrstu · 1 file".into(),
                    receipt: vec!["+3 −1".into()],
                    warning: None,
                    files: vec![sample_file(
                        "run-1",
                        "call-diff-1",
                        "src/lib.rs",
                        false,
                    )],
                    more_files: 0,
                    truncated: false,
                    too_large: vec![],
                    changes: vec![],
                    more_changes: false,
                    author: None,
                    parents: vec![],
                    fallback_note: None,
                },
                VcsCard {
                    call_id: "call-diff-2".into(),
                    tool: "vcs_diff".into(),
                    owner: OWNER.into(),
                    kind: VcsCardKind::Diff,
                    subject: "kmpqrstu · 1 file".into(),
                    receipt: vec!["+1 −0".into()],
                    warning: None,
                    files: vec![sample_file(
                        "run-1",
                        "call-diff-2",
                        "src/lib.rs",
                        false,
                    )],
                    more_files: 0,
                    truncated: false,
                    too_large: vec![],
                    changes: vec![],
                    more_changes: false,
                    author: None,
                    parents: vec![],
                    fallback_note: None,
                },
                VcsCard {
                    call_id: "call-log-1".into(),
                    tool: "vcs_log".into(),
                    owner: OWNER.into(),
                    kind: VcsCardKind::Log,
                    subject: String::new(),
                    receipt: vec!["2 on the stack".into()],
                    warning: None,
                    files: vec![],
                    more_files: 0,
                    truncated: false,
                    too_large: vec![],
                    changes: vec![
                        sample_change(
                            "kmpqrstu000000000000000000000001",
                            "first shared-prefix change",
                            false,
                        ),
                        sample_change(
                            "kmpqrstu000000000000000000000002",
                            "second shared-prefix change",
                            false,
                        ),
                    ],
                    more_changes: false,
                    author: None,
                    parents: vec![],
                    fallback_note: None,
                },
            ],
        }
    }

    #[test]
    fn key_helpers_match_heiko_vcs_contract() {
        let fid = file_id("run-1", "call-9", "src/lib.rs");
        assert_eq!(fid, "file:run-1:call-9:src/lib.rs");
        assert_eq!(pick_key("run-1", "call-9"), "pick:run-1:call-9");
        assert_eq!(
            file_diff_slot("run-1", "call-9", &fid),
            "native/vcs-card-diff/run-1/call-9/file:run-1:call-9:src/lib.rs"
        );
    }

    #[test]
    fn binds_keyed_files_and_full_change_ids_and_rejects_stale_or_ambiguous() {
        let view = sample_view();
        let fid1 = file_id("run-1", "call-diff-1", "src/lib.rs");
        let fid2 = file_id("run-1", "call-diff-2", "src/lib.rs");
        assert_ne!(fid1, fid2);

        let toggle1 = view
            .bind(Action::ToggleFile {
                call_id: "call-diff-1".into(),
                file_id: fid1.clone(),
            })
            .unwrap();
        assert!(view.admits(&toggle1));

        // Cross-call file_id must be rejected even when paths are identical.
        assert!(
            view.bind(Action::ToggleFile {
                call_id: "call-diff-1".into(),
                file_id: fid2,
            })
            .is_none()
        );

        // Abbreviated prefix is rejected; full change_id is required.
        assert!(
            view.bind(Action::PickChange {
                call_id: "call-log-1".into(),
                change_id: "kmpqrstu".into(),
            })
            .is_none()
        );

        let pick2 = view
            .bind(Action::PickChange {
                call_id: "call-log-1".into(),
                change_id: "kmpqrstu000000000000000000000002".into(),
            })
            .unwrap();
        assert!(view.admits(&pick2));

        // Revision bump or replaced change invalidates previous bindings.
        let mut updated = view.clone();
        updated.revision = "rev-2".into();
        assert!(!updated.admits(&toggle1));
        assert!(!updated.admits(&pick2));

        let mut replaced = view.clone();
        replaced.cards[2].changes[1].change_id =
            "zzzzzzzz000000000000000000000009".into();
        assert!(!replaced.admits(&pick2));
    }

    #[test]
    fn rejects_unknown_or_mutating_actions() {
        let raw = r#"{"kind":"commit","message":"oops"}"#;
        assert!(crate::decode_json::<Action>(raw).is_err());

        let valid_toggle = r#"{"kind":"toggle_file","call_id":"c1","file_id":"file:r:c1:a.rs"}"#;
        assert_eq!(
            crate::decode_json::<Action>(valid_toggle).unwrap(),
            Action::ToggleFile {
                call_id: "c1".into(),
                file_id: "file:r:c1:a.rs".into(),
            }
        );

        let view = sample_view();
        let roundtrip: View =
            crate::decode_json(&serde_json::to_string(&view).unwrap()).unwrap();
        assert_eq!(roundtrip, view);
    }
}

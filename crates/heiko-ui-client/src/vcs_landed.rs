//! Bounded read-only client contract for VCS landed changes (#378).
//!
//! Projects landed-change summaries and per-file native diff slots under a key
//! namespace (`landed:{repo_id}:{run_id}:{landing_id}:{path}`) that is strictly
//! disjoint from interactive tool-call cards (`file:{run}:{call_id}:{path}`).

use serde::{Deserialize, Serialize};

/// Plugin owner identifier for VCS landed-change contributions.
pub const OWNER: &str = "heiko-vcs";

/// Reserved prefix for native landed-diff mounts.
pub const DIFF_SLOT_PREFIX: &str = "native/vcs-landed-diff/";

/// Maximum number of landing summaries projected in one snapshot.
pub const MAX_LANDINGS: usize = 32;

/// Maximum number of landed changes projected per landing summary.
pub const MAX_CHANGES_PER_LANDING: usize = 64;

/// Maximum number of landed files projected per landing summary.
pub const MAX_FILES_PER_LANDING: usize = 128;

/// Reserved native diff slot name for an expanded file in a landed summary.
pub fn landed_diff_slot(repo_id: &str, landing_id: &str, path: &str) -> String {
    format!("{DIFF_SLOT_PREFIX}{repo_id}/{landing_id}/{path}")
}

/// Disjoint UI state key for one file inside a landed summary.
///
/// Strictly disjoint from `#377` tool-card keys (`file:{run}:{call_id}:{path}`).
pub fn landed_file_key(
    repo_id: &str,
    run_id: &str,
    landing_id: &str,
    path: &str,
) -> String {
    format!("landed:{repo_id}:{run_id}:{landing_id}:{path}")
}

/// Stable selection key identifying one landing summary within a view.
pub fn landing_selection_key(repo_id: &str, landing_id: &str) -> String {
    format!("landed:{repo_id}:{landing_id}")
}

pub const LUAU_TYPES: &str = concat!(
    "export type VcsLandedState = \"ready\" | \"empty\" | \"unavailable\"\n",
    "export type VcsLandedFileKind = \"added\" | \"modified\" | \"removed\"\n",
    "export type VcsLandedChange = {\n",
    "    read change_id: string,\n",
    "    read short_id: string,\n",
    "    read first_line: string,\n",
    "    read is_tip: boolean,\n",
    "    read conflict: boolean,\n",
    "    read divergent: boolean,\n",
    "    read empty: boolean,\n",
    "    read bookmarks: { read [number]: string },\n",
    "}\n",
    "export type VcsLandedFile = {\n",
    "    read file_key: string,\n",
    "    read path: string,\n",
    "    read kind: VcsLandedFileKind,\n",
    "    read added: number,\n",
    "    read removed: number,\n",
    "    read conflicted: boolean,\n",
    "    read binary: boolean,\n",
    "    read expanded: boolean,\n",
    "    read diff_slot: string?,\n",
    "}\n",
    "export type VcsLandedSummary = {\n",
    "    read repo_id: string,\n",
    "    read repo_name: string,\n",
    "    read run_id: string,\n",
    "    read landing_id: string,\n",
    "    read landing_revision: string,\n",
    "    read state: VcsLandedState,\n",
    "    read unavailable_reason: string?,\n",
    "    read change_count: number,\n",
    "    read file_count: number,\n",
    "    read changes: { read [number]: VcsLandedChange },\n",
    "    read files: { read [number]: VcsLandedFile },\n",
    "    read truncated: boolean,\n",
    "}\n",
    "export type VcsLanded = {\n",
    "    read revision: string,\n",
    "    read owner: string,\n",
    "    read selected_landing: string?,\n",
    "    read landings: { read [number]: VcsLandedSummary },\n",
    "}\n",
    "export type VcsLandedAction =\n",
    "    | { read kind: \"select_landing\", read repo_id: string, read landing_id: string }\n",
    "    | { read kind: \"toggle_file\", read repo_id: string, read landing_id: string, read path: string }\n",
);

/// Availability state of a landing summary.
///
/// Explicitly distinguishes missing or unloaded landing data (`Unavailable`)
/// from a verified 0-change landing (`Empty`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandingState {
    Ready,
    Empty,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Added,
    Modified,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LandedChange {
    pub change_id: String,
    pub short_id: String,
    pub first_line: String,
    pub is_tip: bool,
    pub conflict: bool,
    pub divergent: bool,
    pub empty: bool,
    pub bookmarks: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LandedFile {
    pub file_key: String,
    pub path: String,
    pub kind: FileKind,
    pub added: usize,
    pub removed: usize,
    pub conflicted: bool,
    pub binary: bool,
    pub expanded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_slot: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LandingSummary {
    pub repo_id: String,
    pub repo_name: String,
    pub run_id: String,
    pub landing_id: String,
    pub landing_revision: String,
    pub state: LandingState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
    pub change_count: usize,
    pub file_count: usize,
    pub changes: Vec<LandedChange>,
    pub files: Vec<LandedFile>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub owner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_landing: Option<String>,
    pub landings: Vec<LandingSummary>,
}

/// Read-only inspection actions for VCS landed changes.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SelectLanding {
        repo_id: String,
        landing_id: String,
    },
    ToggleFile {
        repo_id: String,
        landing_id: String,
        path: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

fn pin_revision(landing: &LandingSummary, view_revision: &str) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{view_revision}",
        landing.repo_id, landing.landing_id, landing.landing_revision
    )
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let landing = match &action {
            Action::SelectLanding {
                repo_id,
                landing_id,
            } => {
                if repo_id.is_empty() || landing_id.is_empty() {
                    return None;
                }
                self.landings.iter().find(|entry| {
                    entry.repo_id == *repo_id && entry.landing_id == *landing_id
                })?
            }
            Action::ToggleFile {
                repo_id,
                landing_id,
                path,
            } => {
                if repo_id.is_empty()
                    || landing_id.is_empty()
                    || path.is_empty()
                {
                    return None;
                }
                let entry = self.landings.iter().find(|entry| {
                    entry.repo_id == *repo_id
                        && entry.landing_id == *landing_id
                        && entry.state == LandingState::Ready
                })?;
                entry.files.iter().find(|file| file.path == *path)?;
                entry
            }
        };
        Some(Binding {
            revision: pin_revision(landing, &self.revision),
            action,
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view() -> View {
        let key_api = landed_file_key("api", "run-1", "land-1", "src/lib.rs");
        View {
            revision: "rev-1".into(),
            owner: OWNER.into(),
            selected_landing: Some(landing_selection_key("api", "land-1")),
            landings: vec![
                LandingSummary {
                    repo_id: "api".into(),
                    repo_name: "API".into(),
                    run_id: "run-1".into(),
                    landing_id: "land-1".into(),
                    landing_revision: "commit-aaa111".into(),
                    state: LandingState::Ready,
                    unavailable_reason: None,
                    change_count: 1,
                    file_count: 1,
                    changes: vec![LandedChange {
                        change_id: "kmpqrstuvwxyz123".into(),
                        short_id: "kmpqrstu".into(),
                        first_line: "Add retry policy".into(),
                        is_tip: true,
                        conflict: false,
                        divergent: false,
                        empty: false,
                        bookmarks: vec!["main".into()],
                    }],
                    files: vec![LandedFile {
                        file_key: key_api,
                        path: "src/lib.rs".into(),
                        kind: FileKind::Modified,
                        added: 12,
                        removed: 3,
                        conflicted: false,
                        binary: false,
                        expanded: true,
                        diff_slot: Some(landed_diff_slot(
                            "api",
                            "land-1",
                            "src/lib.rs",
                        )),
                    }],
                    truncated: false,
                },
                LandingSummary {
                    repo_id: "web".into(),
                    repo_name: "Web".into(),
                    run_id: "run-1".into(),
                    landing_id: "land-empty".into(),
                    landing_revision: "commit-bbb222".into(),
                    state: LandingState::Empty,
                    unavailable_reason: None,
                    change_count: 0,
                    file_count: 0,
                    changes: Vec::new(),
                    files: Vec::new(),
                    truncated: false,
                },
                LandingSummary {
                    repo_id: "ops".into(),
                    repo_name: "Ops".into(),
                    run_id: "run-1".into(),
                    landing_id: "land-unavail".into(),
                    landing_revision: "commit-ccc333".into(),
                    state: LandingState::Unavailable,
                    unavailable_reason: Some("Landing history expired".into()),
                    change_count: 0,
                    file_count: 0,
                    changes: Vec::new(),
                    files: Vec::new(),
                    truncated: false,
                },
            ],
        }
    }

    #[test]
    fn vcs_landed_key_and_slot_namespaces_are_disjoint_from_tool_cards() {
        let key = landed_file_key("api", "run-1", "land-1", "src/lib.rs");
        assert_eq!(key, "landed:api:run-1:land-1:src/lib.rs");
        assert!(!key.starts_with("file:"));

        let slot = landed_diff_slot("api", "land-1", "src/lib.rs");
        assert_eq!(slot, "native/vcs-landed-diff/api/land-1/src/lib.rs");
        assert!(slot.starts_with(DIFF_SLOT_PREFIX));
    }

    #[test]
    fn vcs_landed_binds_valid_actions_and_rejects_stale_or_invalid_targets() {
        let view = sample_view();
        let select_ready = view
            .bind(Action::SelectLanding {
                repo_id: "api".into(),
                landing_id: "land-1".into(),
            })
            .unwrap();
        let select_empty = view
            .bind(Action::SelectLanding {
                repo_id: "web".into(),
                landing_id: "land-empty".into(),
            })
            .unwrap();
        let select_unavail = view
            .bind(Action::SelectLanding {
                repo_id: "ops".into(),
                landing_id: "land-unavail".into(),
            })
            .unwrap();
        let toggle = view
            .bind(Action::ToggleFile {
                repo_id: "api".into(),
                landing_id: "land-1".into(),
                path: "src/lib.rs".into(),
            })
            .unwrap();

        assert!(view.admits(&select_ready));
        assert!(view.admits(&select_empty));
        assert!(view.admits(&select_unavail));
        assert!(view.admits(&toggle));

        // Unknown repo, unknown landing, unknown path, and toggling non-ready landings fail.
        assert!(
            view.bind(Action::SelectLanding {
                repo_id: "missing".into(),
                landing_id: "land-1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ToggleFile {
                repo_id: "api".into(),
                landing_id: "land-1".into(),
                path: "src/other.rs".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ToggleFile {
                repo_id: "web".into(),
                landing_id: "land-empty".into(),
                path: "src/lib.rs".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ToggleFile {
                repo_id: "ops".into(),
                landing_id: "land-unavail".into(),
                path: "src/lib.rs".into(),
            })
            .is_none()
        );

        // Changing landing_revision invalidates prior bindings for that landing.
        let mut updated_rev = view.clone();
        updated_rev.landings[0].landing_revision = "commit-aaa999".into();
        assert!(!updated_rev.admits(&select_ready));
        assert!(!updated_rev.admits(&toggle));
        // Other landings remain valid when only landing[0]'s revision changed.
        assert!(updated_rev.admits(&select_empty));

        // Changing view revision invalidates all bindings.
        let mut bumped = view.clone();
        bumped.revision = "rev-2".into();
        assert!(!bumped.admits(&select_ready));
        assert!(!bumped.admits(&select_empty));
        assert!(!bumped.admits(&toggle));
    }

    #[test]
    fn vcs_landed_roundtrips_json_and_rejects_unknown_action_fields() {
        let view = sample_view();
        let encoded = serde_json::to_string(&view).unwrap();
        let decoded: View = crate::decode_json(&encoded).unwrap();
        assert_eq!(decoded, view);

        let action: Action = crate::decode_json(
            r#"{"kind":"toggle_file","repo_id":"api","landing_id":"land-1","path":"src/lib.rs"}"#,
        )
        .unwrap();
        assert_eq!(
            action,
            Action::ToggleFile {
                repo_id: "api".into(),
                landing_id: "land-1".into(),
                path: "src/lib.rs".into(),
            }
        );

        assert!(
            crate::decode_json::<Action>(
                r#"{"kind":"toggle_file","repo_id":"api","landing_id":"land-1","path":"src/lib.rs","mutate":true}"#
            )
            .is_err()
        );
    }
}

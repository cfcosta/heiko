//! Bounded read model and actions for the Compare forks screen (issue #355).
//!
//! Every decision carries both `main_id` and `fork_id` in exact order plus the
//! exact `revision` digest so neither run ID can ever be swapped, even when
//! both cards display identical titles, models, or summaries. Destructive fork
//! removal (`DropChild`) confirms only through the trusted native slot
//! `native/compare-forks-confirm`; Luau cannot synthesize a confirm action.

use serde::{Deserialize, Serialize};

pub const MAX_BETWEEN_FILES: usize = 64;

pub const LUAU_TYPES: &str = concat!(
    "export type CompareBranchRole = \"main\" | \"fork\"\n",
    "export type CompareFileChangeKind = \"added\" | \"modified\" | \"removed\"\n",
    "export type CompareFileDiffSummary = {\n",
    "    read path: string,\n",
    "    read kind: CompareFileChangeKind,\n",
    "    read added: number,\n",
    "    read removed: number,\n",
    "}\n",
    "export type CompareBranchCard = {\n",
    "    read role: CompareBranchRole,\n",
    "    read run_id: string,\n",
    "    read title: string,\n",
    "    read status: string,\n",
    "    read model: string,\n",
    "    read turn_summary: string,\n",
    "    read diff_summary: string,\n",
    "}\n",
    "export type CompareDiffState =\n",
    "    | { read kind: \"loading\" }\n",
    "    | { read kind: \"ready\", read between: { read [number]: CompareFileDiffSummary } }\n",
    "    | { read kind: \"unavailable\", read reason: string }\n",
    "    | { read kind: \"idle\" }\n",
    "export type CompareConfirmDrop = {\n",
    "    read main_id: string,\n",
    "    read fork_id: string,\n",
    "}\n",
    "export type CompareForks = {\n",
    "    read main_id: string,\n",
    "    read fork_id: string,\n",
    "    read revision: string,\n",
    "    read main_card: CompareBranchCard,\n",
    "    read fork_card: CompareBranchCard,\n",
    "    read diff_state: CompareDiffState,\n",
    "    read pending_confirm: CompareConfirmDrop?,\n",
    "    read has_confirm_slot: boolean,\n",
    "    read can_back: boolean,\n",
    "}\n",
    "export type CompareForksAction =\n",
    "    | { read kind: \"keep_main\", read main_id: string, read fork_id: string, read revision: string }\n",
    "    | { read kind: \"keep_fork\", read main_id: string, read fork_id: string, read revision: string }\n",
    "    | { read kind: \"request_drop_fork\", read main_id: string, read fork_id: string, read revision: string }\n",
    "    | { read kind: \"cancel_drop\", read main_id: string, read fork_id: string, read revision: string }\n",
    "    | { read kind: \"back\", read main_id: string, read fork_id: string, read revision: string }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchRole {
    Main,
    Fork,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    Added,
    Modified,
    Removed,
}

#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct FileDiffSummary {
    pub path: String,
    pub kind: FileChangeKind,
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchCard {
    pub role: BranchRole,
    pub run_id: String,
    pub title: String,
    pub status: String,
    pub model: String,
    pub turn_summary: String,
    pub diff_summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DiffState {
    Loading,
    Ready { between: Vec<FileDiffSummary> },
    Unavailable { reason: String },
    Idle,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmDrop {
    pub main_id: String,
    pub fork_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub main_id: String,
    pub fork_id: String,
    pub revision: String,
    pub main_card: BranchCard,
    pub fork_card: BranchCard,
    pub diff_state: DiffState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_confirm: Option<ConfirmDrop>,
    pub has_confirm_slot: bool,
    pub can_back: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    KeepMain {
        main_id: String,
        fork_id: String,
        revision: String,
    },
    KeepFork {
        main_id: String,
        fork_id: String,
        revision: String,
    },
    RequestDropFork {
        main_id: String,
        fork_id: String,
        revision: String,
    },
    CancelDrop {
        main_id: String,
        fork_id: String,
        revision: String,
    },
    Back {
        main_id: String,
        fork_id: String,
        revision: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    fn cards_match_pair(&self) -> bool {
        !self.main_id.is_empty()
            && !self.fork_id.is_empty()
            && self.main_id != self.fork_id
            && !self.revision.is_empty()
            && self.main_card.role == BranchRole::Main
            && self.main_card.run_id == self.main_id
            && self.fork_card.role == BranchRole::Fork
            && self.fork_card.run_id == self.fork_id
    }

    fn matches_pair(
        &self,
        main_id: &str,
        fork_id: &str,
        revision: &str,
    ) -> bool {
        main_id == self.main_id
            && fork_id == self.fork_id
            && revision == self.revision
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        if !self.cards_match_pair() {
            return None;
        }
        let allowed = match &action {
            Action::KeepMain {
                main_id,
                fork_id,
                revision,
            }
            | Action::KeepFork {
                main_id,
                fork_id,
                revision,
            }
            | Action::RequestDropFork {
                main_id,
                fork_id,
                revision,
            } => {
                self.pending_confirm.is_none()
                    && self.matches_pair(main_id, fork_id, revision)
            }
            Action::CancelDrop {
                main_id,
                fork_id,
                revision,
            } => {
                self.pending_confirm.as_ref().is_some_and(|pending| {
                    pending.main_id == self.main_id
                        && pending.fork_id == self.fork_id
                }) && self.matches_pair(main_id, fork_id, revision)
            }
            Action::Back {
                main_id,
                fork_id,
                revision,
            } => self.can_back && self.matches_pair(main_id, fork_id, revision),
        };
        allowed.then(|| Binding {
            action,
            revision: self.revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identical_text_view() -> View {
        View {
            main_id: "run-main".into(),
            fork_id: "run-fork".into(),
            revision: "rev-1".into(),
            main_card: BranchCard {
                role: BranchRole::Main,
                run_id: "run-main".into(),
                title: "Same visible title".into(),
                status: "Ready".into(),
                model: "gpt-6.2-sol".into(),
                turn_summary: "2 turns · 1 reply".into(),
                diff_summary: "1 file changed (+4 -1)".into(),
            },
            fork_card: BranchCard {
                role: BranchRole::Fork,
                run_id: "run-fork".into(),
                title: "Same visible title".into(),
                status: "Ready".into(),
                model: "gpt-6.2-sol".into(),
                turn_summary: "2 turns · 1 reply".into(),
                diff_summary: "1 file changed (+4 -1)".into(),
            },
            diff_state: DiffState::Ready {
                between: vec![FileDiffSummary {
                    path: "src/retry.rs".into(),
                    kind: FileChangeKind::Modified,
                    added: 4,
                    removed: 1,
                }],
            },
            pending_confirm: None,
            has_confirm_slot: false,
            can_back: true,
        }
    }

    #[test]
    fn compare_forks_binds_exact_pair_and_rejects_swapped_ids() {
        let view = identical_text_view();

        let keep_main = view
            .bind(Action::KeepMain {
                main_id: "run-main".into(),
                fork_id: "run-fork".into(),
                revision: "rev-1".into(),
            })
            .expect("keep_main binds with exact pair");
        assert!(view.admits(&keep_main));

        let keep_fork = view
            .bind(Action::KeepFork {
                main_id: "run-main".into(),
                fork_id: "run-fork".into(),
                revision: "rev-1".into(),
            })
            .expect("keep_fork binds with exact pair");
        assert!(view.admits(&keep_fork));

        // Swapping main_id and fork_id must always be rejected even when card text is identical.
        for swapped in [
            Action::KeepMain {
                main_id: "run-fork".into(),
                fork_id: "run-main".into(),
                revision: "rev-1".into(),
            },
            Action::KeepFork {
                main_id: "run-fork".into(),
                fork_id: "run-main".into(),
                revision: "rev-1".into(),
            },
            Action::RequestDropFork {
                main_id: "run-fork".into(),
                fork_id: "run-main".into(),
                revision: "rev-1".into(),
            },
            Action::Back {
                main_id: "run-fork".into(),
                fork_id: "run-main".into(),
                revision: "rev-1".into(),
            },
        ] {
            assert!(
                view.bind(swapped).is_none(),
                "swapped (fork_id, main_id) must never bind"
            );
        }

        // Stale revision must not bind or admit.
        assert!(
            view.bind(Action::KeepMain {
                main_id: "run-main".into(),
                fork_id: "run-fork".into(),
                revision: "rev-old".into(),
            })
            .is_none()
        );
        let mut drifted = view.clone();
        drifted.revision = "rev-2".into();
        assert!(!drifted.admits(&keep_main));
    }

    #[test]
    fn compare_forks_enforces_confirm_drop_phase_and_back_guard() {
        let mut view = identical_text_view();

        // CancelDrop is unavailable before drop confirmation is requested.
        assert!(
            view.bind(Action::CancelDrop {
                main_id: "run-main".into(),
                fork_id: "run-fork".into(),
                revision: "rev-1".into(),
            })
            .is_none()
        );

        let request_drop = view
            .bind(Action::RequestDropFork {
                main_id: "run-main".into(),
                fork_id: "run-fork".into(),
                revision: "rev-1".into(),
            })
            .expect("request_drop_fork binds in idle");
        assert!(view.admits(&request_drop));

        // While confirming drop, CancelDrop binds and idle actions are suppressed.
        view.pending_confirm = Some(ConfirmDrop {
            main_id: "run-main".into(),
            fork_id: "run-fork".into(),
        });
        view.has_confirm_slot = true;
        view.revision = "rev-2".into();

        assert!(!view.admits(&request_drop));
        assert!(
            view.bind(Action::KeepMain {
                main_id: "run-main".into(),
                fork_id: "run-fork".into(),
                revision: "rev-2".into(),
            })
            .is_none()
        );
        let cancel = view
            .bind(Action::CancelDrop {
                main_id: "run-main".into(),
                fork_id: "run-fork".into(),
                revision: "rev-2".into(),
            })
            .expect("cancel_drop binds while confirming");
        assert!(view.admits(&cancel));

        // Back obeys can_back.
        let back = view
            .bind(Action::Back {
                main_id: "run-main".into(),
                fork_id: "run-fork".into(),
                revision: "rev-2".into(),
            })
            .expect("back binds when can_back is true");
        assert!(view.admits(&back));
        view.can_back = false;
        assert!(!view.admits(&back));
    }

    #[test]
    fn compare_forks_rejects_synthetic_drop_confirm_payloads() {
        for raw in [
            r#"{"kind":"confirm_drop","main_id":"run-main","fork_id":"run-fork","revision":"rev-1"}"#,
            r#"{"kind":"drop_fork","main_id":"run-main","fork_id":"run-fork","revision":"rev-1"}"#,
            r#"{"kind":"drop_child","main_id":"run-main","fork_id":"run-fork","revision":"rev-1"}"#,
            r#"{"kind":"request_drop_fork","main_id":"run-main","fork_id":"run-fork","revision":"rev-1","confirmed":true}"#,
        ] {
            assert!(
                serde_json::from_str::<Action>(raw).is_err(),
                "synthetic confirm payload must fail deserialization: {raw}"
            );
        }
    }

    #[test]
    fn compare_forks_rejects_equal_or_mismatched_card_ids() {
        let mut equal_ids = identical_text_view();
        equal_ids.fork_id = equal_ids.main_id.clone();
        equal_ids.fork_card.run_id = equal_ids.main_id.clone();
        assert!(
            equal_ids
                .bind(Action::KeepMain {
                    main_id: "run-main".into(),
                    fork_id: "run-main".into(),
                    revision: "rev-1".into(),
                })
                .is_none()
        );

        let mut swapped_cards = identical_text_view();
        swapped_cards.main_card.run_id = "run-fork".into();
        swapped_cards.fork_card.run_id = "run-main".into();
        assert!(
            swapped_cards
                .bind(Action::KeepFork {
                    main_id: "run-main".into(),
                    fork_id: "run-fork".into(),
                    revision: "rev-1".into(),
                })
                .is_none()
        );
    }
}

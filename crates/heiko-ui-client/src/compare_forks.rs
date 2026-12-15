//! Bounded read model and actions for the Compare forks screen (issue #355).
//!
//! Every decision carries both `main_id` and `fork_id` in exact order plus the
//! exact `revision` digest so neither run ID can ever be swapped, even when
//! both cards display identical titles, models, or summaries. Destructive fork
//! removal (`DropChild`) requires an active `pending_confirm` bound to the
//! exact live `(main_id, fork_id, revision)` pair.

use serde::{Deserialize, Serialize};

pub const MAX_BETWEEN_FILES: usize = 64;

pub const LUAU_TYPES: &str = include_str!("../luau_types/compare_forks.luau");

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
    ConfirmDropFork {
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
            Action::ConfirmDropFork {
                main_id,
                fork_id,
                revision,
            }
            | Action::CancelDrop {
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
        crate::common::bind_revision(allowed, &self.revision, action)
    }
}

crate::common::impl_bound_slice!(View, Action);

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
        let confirm = view
            .bind(Action::ConfirmDropFork {
                main_id: "run-main".into(),
                fork_id: "run-fork".into(),
                revision: "rev-2".into(),
            })
            .expect("confirm_drop_fork binds while confirming");
        assert!(view.admits(&confirm));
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
    fn compare_forks_rejects_confirm_without_pending_or_unknown_payloads() {
        let view = identical_text_view();
        assert!(
            view.bind(Action::ConfirmDropFork {
                main_id: "run-main".into(),
                fork_id: "run-fork".into(),
                revision: "rev-1".into(),
            })
            .is_none()
        );
        for raw in [
            r#"{"kind":"confirm_drop","main_id":"run-main","fork_id":"run-fork","revision":"rev-1"}"#,
            r#"{"kind":"drop_fork","main_id":"run-main","fork_id":"run-fork","revision":"rev-1"}"#,
            r#"{"kind":"drop_child","main_id":"run-main","fork_id":"run-fork","revision":"rev-1"}"#,
            r#"{"kind":"request_drop_fork","main_id":"run-main","fork_id":"run-fork","revision":"rev-1","confirmed":true}"#,
        ] {
            assert!(
                serde_json::from_str::<Action>(raw).is_err(),
                "unknown confirm payload must fail deserialization: {raw}"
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

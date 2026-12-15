//! Bounded read model and actions for the scoped Workspace discard prompt
//! (#353).
//!
//! Irreversible discard confirmation requires `DiscardPhase::Confirming` and
//! exact `(project, snapshot_revision, revision)` matching before the host
//! re-validates the live `WorkspaceDiscardScope`.

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str =
    include_str!("../luau_types/workspace_discard.luau");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscardPhase {
    Idle,
    Confirming,
}

pub use crate::common::ChangeKind;

#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct ReviewedFile {
    pub repo: String,
    pub path: String,
    pub kind: ChangeKind,
    pub added: usize,
    pub removed: usize,
}

#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct RepoIdentity {
    pub repo: String,
    pub megamerge_commit_id: String,
    pub wc_commit_id: String,
    pub user_commits_above_megamerge: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub project: String,
    pub snapshot_revision: u64,
    pub revision: String,
    pub phase: DiscardPhase,
    pub can_offer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    pub repos: Vec<RepoIdentity>,
    pub files: Vec<ReviewedFile>,
    pub user_commits_above_megamerge: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Offer {
        project: String,
        snapshot_revision: u64,
    },
    Confirm {
        project: String,
        snapshot_revision: u64,
    },
    Cancel {
        project: String,
        snapshot_revision: u64,
    },
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.project.is_empty() || self.revision.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::Offer {
                project,
                snapshot_revision,
            } => {
                self.can_offer
                    && self.phase == DiscardPhase::Idle
                    && project == &self.project
                    && *snapshot_revision == self.snapshot_revision
            }
            Action::Confirm {
                project,
                snapshot_revision,
            }
            | Action::Cancel {
                project,
                snapshot_revision,
            } => {
                self.phase == DiscardPhase::Confirming
                    && project == &self.project
                    && *snapshot_revision == self.snapshot_revision
            }
        };
        crate::common::bind_revision(allowed, &self.revision, action)
    }
}

crate::common::impl_bound_slice!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::{
        assert_bind_admits_and_rejects_stale,
        assert_rejects_unknown_action_field,
    };

    fn idle_view() -> View {
        View {
            project: "work".into(),
            snapshot_revision: 7,
            revision: "rev-1".into(),
            phase: DiscardPhase::Idle,
            can_offer: true,
            prompt: None,
            notice: None,
            repos: vec![
                RepoIdentity {
                    repo: "api".into(),
                    megamerge_commit_id: "mm-api-1".into(),
                    wc_commit_id: "wc-api-1".into(),
                    user_commits_above_megamerge: 1,
                },
                RepoIdentity {
                    repo: "web".into(),
                    megamerge_commit_id: "mm-web-1".into(),
                    wc_commit_id: "wc-web-1".into(),
                    user_commits_above_megamerge: 0,
                },
            ],
            files: vec![
                ReviewedFile {
                    repo: "api".into(),
                    path: "src/retry.rs".into(),
                    kind: ChangeKind::Modified,
                    added: 8,
                    removed: 2,
                },
                ReviewedFile {
                    repo: "web".into(),
                    path: "src/app.ts".into(),
                    kind: ChangeKind::Added,
                    added: 12,
                    removed: 0,
                },
            ],
            user_commits_above_megamerge: 1,
        }
    }

    #[test]
    fn workspace_discard_binds_offer_and_cancel_only_for_exact_phase_project_and_revision()
     {
        let idle = idle_view();
        let offer = assert_bind_admits_and_rejects_stale(
            &idle,
            Action::Offer {
                project: "work".into(),
                snapshot_revision: 7,
            },
            "rev-1",
        );

        // Cancel is unavailable in Idle.
        assert!(
            idle.bind(Action::Cancel {
                project: "work".into(),
                snapshot_revision: 7,
            })
            .is_none()
        );

        // Wrong project or wrong snapshot revision must not bind.
        assert!(
            idle.bind(Action::Offer {
                project: "other".into(),
                snapshot_revision: 7,
            })
            .is_none()
        );
        assert!(
            idle.bind(Action::Offer {
                project: "work".into(),
                snapshot_revision: 8,
            })
            .is_none()
        );

        // Confirming phase allows Cancel and rejects Offer.
        let mut confirming = idle.clone();
        confirming.phase = DiscardPhase::Confirming;
        confirming.can_offer = false;
        confirming.prompt = Some(
            "Discard 2 files across 2 repositories and 1 saved change?".into(),
        );
        confirming.revision = "rev-2".into();

        assert!(!confirming.admits(&offer));
        assert!(
            confirming
                .bind(Action::Offer {
                    project: "work".into(),
                    snapshot_revision: 7,
                })
                .is_none()
        );
        let confirm = assert_bind_admits_and_rejects_stale(
            &confirming,
            Action::Confirm {
                project: "work".into(),
                snapshot_revision: 7,
            },
            "rev-2",
        );
        let cancel = assert_bind_admits_and_rejects_stale(
            &confirming,
            Action::Cancel {
                project: "work".into(),
                snapshot_revision: 7,
            },
            "rev-2",
        );

        // Stale revision rejects prior Confirm and Cancel bindings.
        let mut drifted = confirming;
        drifted.snapshot_revision = 8;
        drifted.revision = "rev-3".into();
        assert!(!drifted.admits(&confirm));
        assert!(!drifted.admits(&cancel));
    }

    #[test]
    fn workspace_discard_rejects_confirm_in_idle_and_unknown_actions() {
        let idle = idle_view();
        assert!(
            idle.bind(Action::Confirm {
                project: "work".into(),
                snapshot_revision: 7,
            })
            .is_none()
        );
        for raw in [
            r#"{"kind":"confirm_discard","project":"work","snapshot_revision":7}"#,
            r#"{"kind":"offer","project":"work","snapshot_revision":7,"confirmed":true}"#,
        ] {
            assert_rejects_unknown_action_field::<Action>(raw);
        }
    }
}

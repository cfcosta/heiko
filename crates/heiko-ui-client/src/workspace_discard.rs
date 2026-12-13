//! Bounded read model and actions for the scoped Workspace discard prompt
//! (#353).
//!
//! Irreversible discard confirmation stays in the trusted native slot
//! `native/workspace-discard-confirm` bound to the live `WorkspaceDiscardScope`
//! so a Luau client can never synthesize a confirm action or bypass trusted
//! confirmation.

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = concat!(
    "export type WorkspaceDiscardPhase = \"idle\" | \"confirming\"\n",
    "export type WorkspaceDiscardChangeKind = \"added\" | \"modified\" | \"removed\"\n",
    "export type WorkspaceDiscardReviewedFile = {\n",
    "    read repo: string,\n",
    "    read path: string,\n",
    "    read kind: WorkspaceDiscardChangeKind,\n",
    "    read added: number,\n",
    "    read removed: number,\n",
    "}\n",
    "export type WorkspaceDiscardRepoIdentity = {\n",
    "    read repo: string,\n",
    "    read megamerge_commit_id: string,\n",
    "    read wc_commit_id: string,\n",
    "    read user_commits_above_megamerge: number,\n",
    "}\n",
    "export type WorkspaceDiscard = {\n",
    "    read project: string,\n",
    "    read snapshot_revision: number,\n",
    "    read revision: string,\n",
    "    read phase: WorkspaceDiscardPhase,\n",
    "    read can_offer: boolean,\n",
    "    read prompt: string?,\n",
    "    read notice: string?,\n",
    "    read repos: { read [number]: WorkspaceDiscardRepoIdentity },\n",
    "    read files: { read [number]: WorkspaceDiscardReviewedFile },\n",
    "    read user_commits_above_megamerge: number,\n",
    "    read has_confirm_slot: boolean,\n",
    "}\n",
    "export type WorkspaceDiscardAction =\n",
    "    | { read kind: \"offer\", read project: string, read snapshot_revision: number }\n",
    "    | { read kind: \"cancel\", read project: string, read snapshot_revision: number }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscardPhase {
    Idle,
    Confirming,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
}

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
    pub has_confirm_slot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Offer {
        project: String,
        snapshot_revision: u64,
    },
    Cancel {
        project: String,
        snapshot_revision: u64,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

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
            Action::Cancel {
                project,
                snapshot_revision,
            } => {
                self.phase == DiscardPhase::Confirming
                    && project == &self.project
                    && *snapshot_revision == self.snapshot_revision
            }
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
            has_confirm_slot: false,
        }
    }

    #[test]
    fn workspace_discard_binds_offer_and_cancel_only_for_exact_phase_project_and_revision()
     {
        let idle = idle_view();
        let offer = idle
            .bind(Action::Offer {
                project: "work".into(),
                snapshot_revision: 7,
            })
            .expect("offer binds in idle");
        assert!(idle.admits(&offer));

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
        confirming.has_confirm_slot = true;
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
        let cancel = confirming
            .bind(Action::Cancel {
                project: "work".into(),
                snapshot_revision: 7,
            })
            .expect("cancel binds in confirming");
        assert!(confirming.admits(&cancel));

        // Stale revision rejects prior Cancel binding.
        let mut drifted = confirming;
        drifted.snapshot_revision = 8;
        drifted.revision = "rev-3".into();
        assert!(!drifted.admits(&cancel));
    }

    #[test]
    fn workspace_discard_rejects_synthetic_confirm_actions() {
        for raw in [
            r#"{"kind":"confirm","project":"work","snapshot_revision":7}"#,
            r#"{"kind":"confirm_discard","project":"work","snapshot_revision":7}"#,
            r#"{"kind":"offer","project":"work","snapshot_revision":7,"confirmed":true}"#,
        ] {
            assert!(
                serde_json::from_str::<Action>(raw).is_err(),
                "synthetic confirm payload must fail deserialization: {raw}"
            );
        }
    }
}

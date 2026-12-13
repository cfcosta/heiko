//! Bounded read model and actions for the Review & ship Merge control (#359).

use serde::{Deserialize, Serialize};

pub const MAX_REPOS: usize = 32;

pub const LUAU_TYPES: &str = concat!(
    "export type ReviewMergeRepoRevision = {\n",
    "    read repo: string,\n",
    "    read head_revision: string?,\n",
    "    read pr_revision: string?,\n",
    "    read pushed_revision: string?,\n",
    "    read checks_on: string?,\n",
    "}\n",
    "export type ReviewMergeState = \"unavailable\" | \"ready\" | \"merging\" | \"failed\" | \"merged\"\n",
    "export type ReviewMerge = {\n",
    "    read run: string,\n",
    "    read revision: string,\n",
    "    read state: ReviewMergeState,\n",
    "    read can_merge: boolean,\n",
    "    read can_retry: boolean,\n",
    "    read label: string,\n",
    "    read revisions: { read [number]: ReviewMergeRepoRevision },\n",
    "    read error: string?,\n",
    "    read outcome: string?,\n",
    "}\n",
    "export type ReviewMergeAction =\n",
    "    | {\n",
    "        read kind: \"merge\",\n",
    "        read run: string,\n",
    "        read revisions: { read [number]: ReviewMergeRepoRevision },\n",
    "        read confirmed: boolean,\n",
    "    }\n",
);

/// Full opaque revision state for one repository in a pull request set.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct RepoRevision {
    /// Full `owner/name` opaque repository identifier.
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_on: Option<String>,
}

impl RepoRevision {
    /// Returns true only when all four full opaque revisions are present,
    /// non-empty, and match with exact full-string equality:
    /// `head_revision == pr_revision` and `checks_on == pushed_revision`.
    pub fn is_validated_current(&self) -> bool {
        let (Some(head), Some(pr), Some(pushed), Some(checks)) = (
            self.head_revision.as_deref(),
            self.pr_revision.as_deref(),
            self.pushed_revision.as_deref(),
            self.checks_on.as_deref(),
        ) else {
            return false;
        };
        !head.is_empty()
            && !pr.is_empty()
            && !pushed.is_empty()
            && !checks.is_empty()
            && head == pr
            && checks == pushed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeState {
    Unavailable,
    Ready,
    Merging,
    Failed,
    Merged,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    pub state: MergeState,
    pub can_merge: bool,
    pub can_retry: bool,
    pub label: String,
    pub revisions: Vec<RepoRevision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Merge {
        run: String,
        revisions: Vec<RepoRevision>,
        confirmed: bool,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.run.is_empty() || self.revision.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::Merge {
                run,
                revisions,
                confirmed,
            } => {
                *confirmed
                    && self.can_merge
                    && matches!(
                        self.state,
                        MergeState::Ready | MergeState::Failed
                    )
                    && !self.revisions.is_empty()
                    && self
                        .revisions
                        .iter()
                        .all(RepoRevision::is_validated_current)
                    && run == &self.run
                    && revisions == &self.revisions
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

    const REV_AGENT_A: &str = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const REV_AGENT_B: &str = "3f2a91c0bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const REV_PLUGINS_A: &str = "9c4d10e2cccccccccccccccccccccccccccccccc";
    const REV_PLUGINS_B: &str = "9c4d10e2dddddddddddddddddddddddddddddddd";

    fn sample_revisions() -> Vec<RepoRevision> {
        vec![
            RepoRevision {
                repo: "cfcosta/heiko-agent".into(),
                head_revision: Some(REV_AGENT_A.into()),
                pr_revision: Some(REV_AGENT_A.into()),
                pushed_revision: Some(REV_AGENT_A.into()),
                checks_on: Some(REV_AGENT_A.into()),
            },
            RepoRevision {
                repo: "cfcosta/heiko-plugins".into(),
                head_revision: Some(REV_PLUGINS_A.into()),
                pr_revision: Some(REV_PLUGINS_A.into()),
                pushed_revision: Some(REV_PLUGINS_A.into()),
                checks_on: Some(REV_PLUGINS_A.into()),
            },
        ]
    }

    fn ready_view() -> View {
        View {
            run: "retry-after".into(),
            revision: "rev-1".into(),
            state: MergeState::Ready,
            can_merge: true,
            can_retry: false,
            label: "Merge".into(),
            revisions: sample_revisions(),
            error: None,
            outcome: None,
        }
    }

    #[test]
    fn review_merge_binds_exact_multi_repo_revisions_and_rejects_stale_or_unconfirmed()
     {
        let view = ready_view();
        let exact = view
            .bind(Action::Merge {
                run: "retry-after".into(),
                revisions: sample_revisions(),
                confirmed: true,
            })
            .expect("exact current revisions bind");
        assert!(view.admits(&exact));

        // Unconfirmed merge MUST NOT bind.
        assert!(
            view.bind(Action::Merge {
                run: "retry-after".into(),
                revisions: sample_revisions(),
                confirmed: false,
            })
            .is_none()
        );

        // Wrong run MUST NOT bind.
        assert!(
            view.bind(Action::Merge {
                run: "other-run".into(),
                revisions: sample_revisions(),
                confirmed: true,
            })
            .is_none()
        );

        // Shortened 8-char prefix in action revisions MUST NOT bind.
        let mut prefix_revs = sample_revisions();
        prefix_revs[0].checks_on = Some("3f2a91c0".into());
        assert!(
            view.bind(Action::Merge {
                run: "retry-after".into(),
                revisions: prefix_revs,
                confirmed: true,
            })
            .is_none()
        );

        // Missing sibling in action revisions MUST NOT bind.
        assert!(
            view.bind(Action::Merge {
                run: "retry-after".into(),
                revisions: vec![sample_revisions()[0].clone()],
                confirmed: true,
            })
            .is_none()
        );

        // Stale view revision rejects prior binding.
        let mut stale = view.clone();
        stale.revision = "rev-2".into();
        assert!(!stale.admits(&exact));
    }

    #[test]
    fn review_merge_rejects_prefix_collision_sibling_drift_and_disabled_states()
    {
        // 8-char prefix collision on checks_on vs pushed_revision is rejected even if can_merge=true.
        let mut collision = ready_view();
        collision.revisions[0].head_revision = Some(REV_AGENT_B.into());
        collision.revisions[0].pr_revision = Some(REV_AGENT_B.into());
        collision.revisions[0].pushed_revision = Some(REV_AGENT_B.into());
        collision.revisions[0].checks_on = Some(REV_AGENT_A.into());
        assert!(!collision.revisions[0].is_validated_current());
        assert!(
            collision
                .bind(Action::Merge {
                    run: "retry-after".into(),
                    revisions: collision.revisions.clone(),
                    confirmed: true,
                })
                .is_none()
        );

        // Sibling head drift is rejected even if can_merge=true.
        let mut drift = ready_view();
        drift.revisions[1].head_revision = Some(REV_PLUGINS_B.into());
        assert!(!drift.revisions[1].is_validated_current());
        assert!(
            drift
                .bind(Action::Merge {
                    run: "retry-after".into(),
                    revisions: drift.revisions.clone(),
                    confirmed: true,
                })
                .is_none()
        );

        // Unavailable, Merging, and Merged states reject binding even if can_merge=true.
        for state in [
            MergeState::Unavailable,
            MergeState::Merging,
            MergeState::Merged,
        ] {
            let mut disabled = ready_view();
            disabled.state = state;
            assert!(
                disabled
                    .bind(Action::Merge {
                        run: "retry-after".into(),
                        revisions: disabled.revisions.clone(),
                        confirmed: true,
                    })
                    .is_none()
            );
        }

        // Failed state allows retry only when can_merge=true and revisions are current.
        let mut failed_retry = ready_view();
        failed_retry.state = MergeState::Failed;
        failed_retry.can_retry = true;
        failed_retry.error = Some("branch protection failed".into());
        assert!(
            failed_retry
                .bind(Action::Merge {
                    run: "retry-after".into(),
                    revisions: failed_retry.revisions.clone(),
                    confirmed: true,
                })
                .is_some()
        );

        let mut failed_blocked = failed_retry;
        failed_blocked.can_merge = false;
        failed_blocked.can_retry = false;
        assert!(
            failed_blocked
                .bind(Action::Merge {
                    run: "retry-after".into(),
                    revisions: failed_blocked.revisions.clone(),
                    confirmed: true,
                })
                .is_none()
        );
    }
}

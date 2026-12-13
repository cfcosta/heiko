//! Bounded read model and actions for the Review & ship Open pull request control (#358).

use serde::{Deserialize, Serialize};

pub const MAX_REPOS: usize = 32;

pub const LUAU_TYPES: &str = concat!(
    "export type ReviewOpenRepoSnapshot = {\n",
    "    read repo: string,\n",
    "    read head_revision: string?,\n",
    "    read base: string,\n",
    "    read title: string,\n",
    "    read body: string,\n",
    "}\n",
    "export type ReviewOpenState = \"unavailable\" | \"ready\" | \"opening\" | \"failed\" | \"opened\"\n",
    "export type ReviewOpen = {\n",
    "    read run: string,\n",
    "    read revision: string,\n",
    "    read proposal_version: string,\n",
    "    read state: ReviewOpenState,\n",
    "    read can_open: boolean,\n",
    "    read can_retry: boolean,\n",
    "    read label: string,\n",
    "    read repos: { read [number]: ReviewOpenRepoSnapshot },\n",
    "    read error: string?,\n",
    "    read outcome: string?,\n",
    "}\n",
    "export type ReviewOpenAction =\n",
    "    | {\n",
    "        read kind: \"open\",\n",
    "        read run: string,\n",
    "        read proposal_version: string,\n",
    "        read repos: { read [number]: ReviewOpenRepoSnapshot },\n",
    "        read confirmed: boolean,\n",
    "    }\n",
);

/// Full opaque revision and exact displayed draft text for one repository in a
/// pull request set being reviewed for opening.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct RepoSnapshot {
    /// Full `owner/name` opaque repository identifier.
    pub repo: String,
    /// Full opaque commit revision reviewed for opening (never a short prefix).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_revision: Option<String>,
    /// Target base branch on the forge.
    pub base: String,
    /// Exact displayed title to open (including user edits).
    pub title: String,
    /// Exact displayed body to open (including user edits).
    pub body: String,
}

impl RepoSnapshot {
    /// Returns true only when the repository identifier, base branch, and full
    /// opaque head revision are all present and non-empty.
    pub fn is_openable(&self) -> bool {
        !self.repo.is_empty()
            && !self.base.is_empty()
            && self
                .head_revision
                .as_deref()
                .is_some_and(|rev| !rev.is_empty())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenState {
    Unavailable,
    Ready,
    Opening,
    Failed,
    Opened,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    pub proposal_version: String,
    pub state: OpenState,
    pub can_open: bool,
    pub can_retry: bool,
    pub label: String,
    pub repos: Vec<RepoSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Open {
        run: String,
        proposal_version: String,
        repos: Vec<RepoSnapshot>,
        confirmed: bool,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.run.is_empty()
            || self.revision.is_empty()
            || self.proposal_version.is_empty()
        {
            return None;
        }
        let allowed = match &action {
            Action::Open {
                run,
                proposal_version,
                repos,
                confirmed,
            } => {
                *confirmed
                    && self.can_open
                    && matches!(
                        self.state,
                        OpenState::Ready | OpenState::Failed
                    )
                    && !self.repos.is_empty()
                    && self.repos.len() <= MAX_REPOS
                    && self.repos.iter().all(RepoSnapshot::is_openable)
                    && run == &self.run
                    && proposal_version == &self.proposal_version
                    && repos == &self.repos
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

    fn sample_repos() -> Vec<RepoSnapshot> {
        vec![
            RepoSnapshot {
                repo: "cfcosta/heiko-agent".into(),
                head_revision: Some(REV_AGENT_A.into()),
                base: "main".into(),
                title: "Honor retry-after v2".into(),
                body: "Respect retry-after headers. Cap at 60s.".into(),
            },
            RepoSnapshot {
                repo: "cfcosta/heiko-plugins".into(),
                head_revision: Some(REV_PLUGINS_A.into()),
                base: "main".into(),
                title: "Update plugin retries v2".into(),
                body: "Align plugin retries. Add jitter.".into(),
            },
        ]
    }

    fn ready_view() -> View {
        View {
            run: "retry-after".into(),
            revision: "rev-1".into(),
            proposal_version: "prop-1".into(),
            state: OpenState::Ready,
            can_open: true,
            can_retry: false,
            label: "Open pull request".into(),
            repos: sample_repos(),
            error: None,
            outcome: None,
        }
    }

    #[test]
    fn review_open_binds_exact_multi_repo_snapshots_and_rejects_stale_or_unconfirmed()
     {
        let view = ready_view();
        let exact = view
            .bind(Action::Open {
                run: "retry-after".into(),
                proposal_version: "prop-1".into(),
                repos: sample_repos(),
                confirmed: true,
            })
            .expect("exact current repo snapshots bind");
        assert!(view.admits(&exact));

        // Unconfirmed open MUST NOT bind.
        assert!(
            view.bind(Action::Open {
                run: "retry-after".into(),
                proposal_version: "prop-1".into(),
                repos: sample_repos(),
                confirmed: false,
            })
            .is_none()
        );

        // Wrong run MUST NOT bind.
        assert!(
            view.bind(Action::Open {
                run: "other-run".into(),
                proposal_version: "prop-1".into(),
                repos: sample_repos(),
                confirmed: true,
            })
            .is_none()
        );

        // Wrong proposal version MUST NOT bind.
        assert!(
            view.bind(Action::Open {
                run: "retry-after".into(),
                proposal_version: "prop-2".into(),
                repos: sample_repos(),
                confirmed: true,
            })
            .is_none()
        );

        // Shortened 8-char prefix in head_revision MUST NOT bind.
        let mut prefix_repos = sample_repos();
        prefix_repos[0].head_revision = Some("3f2a91c0".into());
        assert!(
            view.bind(Action::Open {
                run: "retry-after".into(),
                proposal_version: "prop-1".into(),
                repos: prefix_repos,
                confirmed: true,
            })
            .is_none()
        );

        // Modified sibling title or body MUST NOT bind.
        let mut edited_repos = sample_repos();
        edited_repos[1].body = "Different sibling body".into();
        assert!(
            view.bind(Action::Open {
                run: "retry-after".into(),
                proposal_version: "prop-1".into(),
                repos: edited_repos,
                confirmed: true,
            })
            .is_none()
        );

        // Missing sibling repository MUST NOT bind.
        assert!(
            view.bind(Action::Open {
                run: "retry-after".into(),
                proposal_version: "prop-1".into(),
                repos: vec![sample_repos()[0].clone()],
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
    fn review_open_rejects_head_drift_missing_head_and_disabled_states() {
        let view = ready_view();
        let bound = view
            .bind(Action::Open {
                run: "retry-after".into(),
                proposal_version: "prop-1".into(),
                repos: sample_repos(),
                confirmed: true,
            })
            .expect("ready binding");

        // 8-char prefix collision head drift rejects prior binding.
        let mut drifted = ready_view();
        drifted.repos[0].head_revision = Some(REV_AGENT_B.into());
        drifted.repos[1].head_revision = Some(REV_PLUGINS_B.into());
        drifted.proposal_version = "prop-2".into();
        drifted.revision = "rev-2".into();
        assert!(!drifted.admits(&bound));

        // Missing head_revision on a repo refuses binding even if can_open=true.
        let mut missing_head = ready_view();
        missing_head.repos[1].head_revision = None;
        assert!(!missing_head.repos[1].is_openable());
        assert!(
            missing_head
                .bind(Action::Open {
                    run: "retry-after".into(),
                    proposal_version: "prop-1".into(),
                    repos: missing_head.repos.clone(),
                    confirmed: true,
                })
                .is_none()
        );

        // Unavailable, Opening, and Opened states reject binding even if can_open=true.
        for state in [
            OpenState::Unavailable,
            OpenState::Opening,
            OpenState::Opened,
        ] {
            let mut disabled = ready_view();
            disabled.state = state;
            assert!(
                disabled
                    .bind(Action::Open {
                        run: "retry-after".into(),
                        proposal_version: "prop-1".into(),
                        repos: disabled.repos.clone(),
                        confirmed: true,
                    })
                    .is_none()
            );
        }

        // Failed state allows retry only when can_open=true and repos are openable.
        let mut failed_retry = ready_view();
        failed_retry.state = OpenState::Failed;
        failed_retry.can_retry = true;
        failed_retry.label = "Retry open".into();
        failed_retry.error = Some("forge rejected create".into());
        assert!(
            failed_retry
                .bind(Action::Open {
                    run: "retry-after".into(),
                    proposal_version: "prop-1".into(),
                    repos: failed_retry.repos.clone(),
                    confirmed: true,
                })
                .is_some()
        );

        let mut failed_blocked = failed_retry;
        failed_blocked.can_open = false;
        failed_blocked.can_retry = false;
        assert!(
            failed_blocked
                .bind(Action::Open {
                    run: "retry-after".into(),
                    proposal_version: "prop-1".into(),
                    repos: failed_blocked.repos.clone(),
                    confirmed: true,
                })
                .is_none()
        );
    }
}

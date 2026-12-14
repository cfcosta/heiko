//! Bounded read model and actions for directory-environment contributions
//! (`heiko-direnv`: composer review, run banner, inbox items, project menu)
//! with trusted native `.envrc` file review (#374).

use serde::{Deserialize, Serialize};

use crate::common::{bind_revision, impl_revision_view};

/// Trusted native child slot that renders the actual `.envrc` text and final
/// `Load it` / `Run without it` approval controls under host control.
pub const REVIEW_SLOT: &str = "native/direnv-review";

pub const MAX_INBOX_PENDING: usize = 32;
pub const MAX_MENU_REPOS: usize = 32;
pub const MAX_OUTPUT_PREVIEW_BYTES: usize = 512;

pub const LUAU_TYPES: &str = concat!(
    "export type DirenvBannerState =\n",
    "    | { read kind: \"none\" }\n",
    "    | { read kind: \"loading\", read run_id: string, read since_ms: number }\n",
    "    | {\n",
    "        read kind: \"failed\",\n",
    "        read run_id: string,\n",
    "        read exit_code: string,\n",
    "        read output_preview: string,\n",
    "    }\n",
    "export type DirenvPendingDecision = {\n",
    "    read project_id: string,\n",
    "    read repo: string,\n",
    "    read run_id: string,\n",
    "    read content_digest: string,\n",
    "    read revision: string,\n",
    "    read inbox_item_id: string,\n",
    "}\n",
    "export type DirenvMenuRepo = {\n",
    "    read project_id: string,\n",
    "    read repo: string,\n",
    "    read enabled: boolean,\n",
    "    read revision: string,\n",
    "}\n",
    "export type DirenvContributions = {\n",
    "    read revision: string,\n",
    "    read banner: DirenvBannerState,\n",
    "    read composer_pending: DirenvPendingDecision?,\n",
    "    read inbox_pending: { read [number]: DirenvPendingDecision },\n",
    "    read menu_project: string?,\n",
    "    read direnv_installed: boolean,\n",
    "    read menu_repos: { read [number]: DirenvMenuRepo },\n",
    "    read has_review_slot: boolean,\n",
    "}\n",
    "export type DirenvContributionsAction =\n",
    "    | {\n",
    "        read kind: \"open_review\",\n",
    "        read project_id: string,\n",
    "        read repo: string,\n",
    "        read content_digest: string,\n",
    "    }\n",
    "    | { read kind: \"reload\", read run_id: string }\n",
    "    | {\n",
    "        read kind: \"toggle_menu_repo\",\n",
    "        read project_id: string,\n",
    "        read repo: string,\n",
    "        read load: boolean,\n",
    "    }\n",
);

/// Bounded run-banner state for `heiko-direnv` on the active run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BannerState {
    None,
    Loading {
        run_id: String,
        since_ms: i64,
    },
    Failed {
        run_id: String,
        exit_code: String,
        output_preview: String,
    },
}

/// Metadata for a pending `.envrc` load decision.
///
/// Intentionally omits raw `.envrc` file contents and environment variables:
/// the untrusted client only sees an opaque `content_digest`, while the actual
/// file text and approval buttons are rendered inside [`REVIEW_SLOT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingDecision {
    pub project_id: String,
    pub repo: String,
    pub run_id: String,
    pub content_digest: String,
    pub revision: String,
    pub inbox_item_id: String,
}

impl PendingDecision {
    fn matches_open(&self, project_id: &str, repo: &str, digest: &str) -> bool {
        !self.revision.is_empty()
            && self.project_id == project_id
            && self.repo == repo
            && self.content_digest == digest
    }
}

/// One repository toggle row on the active project's menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuRepo {
    pub project_id: String,
    pub repo: String,
    pub enabled: bool,
    pub revision: String,
}

/// Bounded read model for all `heiko-direnv` contribution surfaces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub banner: BannerState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composer_pending: Option<PendingDecision>,
    pub inbox_pending: Vec<PendingDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu_project: Option<String>,
    pub direnv_installed: bool,
    pub menu_repos: Vec<MenuRepo>,
    pub has_review_slot: bool,
}

/// Client-callable actions for `heiko-direnv`.
///
/// Note: there is intentionally no `Decide` variant here. Untrusted Luau
/// packages cannot directly authorize loading an `.envrc`; final `Load it` /
/// `Run without it` approval happens exclusively inside the trusted native
/// [`REVIEW_SLOT`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    OpenReview {
        project_id: String,
        repo: String,
        content_digest: String,
    },
    Reload {
        run_id: String,
    },
    ToggleMenuRepo {
        project_id: String,
        repo: String,
        load: bool,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.revision.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::OpenReview {
                project_id,
                repo,
                content_digest,
            } => {
                !project_id.is_empty()
                    && !repo.is_empty()
                    && !content_digest.is_empty()
                    && (self.composer_pending.as_ref().is_some_and(|pending| {
                        pending.matches_open(project_id, repo, content_digest)
                    }) || self.inbox_pending.iter().any(|pending| {
                        pending.matches_open(project_id, repo, content_digest)
                    }))
            }
            Action::Reload { run_id } => {
                !run_id.is_empty()
                    && matches!(
                        &self.banner,
                        BannerState::Failed {
                            run_id: failed_run,
                            ..
                        } if failed_run == run_id
                    )
            }
            Action::ToggleMenuRepo {
                project_id,
                repo,
                load,
            } => {
                self.direnv_installed
                    && !project_id.is_empty()
                    && !repo.is_empty()
                    && self.menu_project.as_deref() == Some(project_id.as_str())
                    && self.menu_repos.iter().any(|entry| {
                        !entry.revision.is_empty()
                            && entry.project_id == *project_id
                            && entry.repo == *repo
                            && *load == !entry.enabled
                    })
            }
        };
        bind_revision(allowed, &self.revision, action)
    }
}

impl_revision_view!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::{
        assert_bind_admits_and_rejects_stale,
        assert_rejects_unknown_action_field,
    };

    fn pending(project: &str, repo: &str, digest: &str) -> PendingDecision {
        PendingDecision {
            project_id: project.into(),
            repo: repo.into(),
            run_id: "run-1".into(),
            content_digest: digest.into(),
            revision: "p-rev-1".into(),
            inbox_item_id: format!("envrc:{repo}"),
        }
    }

    fn sample_view() -> View {
        let decision = pending("proj-a", "app", "digest-v1");
        View {
            revision: "rev-1".into(),
            banner: BannerState::Failed {
                run_id: "run-1".into(),
                exit_code: "exit 1".into(),
                output_preview: "direnv: error".into(),
            },
            composer_pending: Some(decision.clone()),
            inbox_pending: vec![decision],
            menu_project: Some("proj-a".into()),
            direnv_installed: true,
            menu_repos: vec![
                MenuRepo {
                    project_id: "proj-a".into(),
                    repo: "app".into(),
                    enabled: false,
                    revision: "m-rev-1".into(),
                },
                MenuRepo {
                    project_id: "proj-a".into(),
                    repo: "site".into(),
                    enabled: true,
                    revision: "m-rev-2".into(),
                },
            ],
            has_review_slot: true,
        }
    }

    #[test]
    fn open_review_pins_project_repo_digest_and_revision() {
        let view = sample_view();
        let bound = assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenReview {
                project_id: "proj-a".into(),
                repo: "app".into(),
                content_digest: "digest-v1".into(),
            },
            "rev-1",
        );

        // Digest drift rejects binding.
        assert!(
            view.bind(Action::OpenReview {
                project_id: "proj-a".into(),
                repo: "app".into(),
                content_digest: "digest-v2".into(),
            })
            .is_none()
        );

        // Wrong project rejects binding.
        assert!(
            view.bind(Action::OpenReview {
                project_id: "proj-b".into(),
                repo: "app".into(),
                content_digest: "digest-v1".into(),
            })
            .is_none()
        );

        // Stale view revision rejects prior binding.
        let mut stale = view.clone();
        stale.revision = "rev-2".into();
        assert!(!stale.admits(&bound));
    }

    #[test]
    fn reload_binds_only_for_failed_run() {
        let view = sample_view();
        let bound = view
            .bind(Action::Reload {
                run_id: "run-1".into(),
            })
            .expect("failed run reloads");
        assert!(view.admits(&bound));

        assert!(
            view.bind(Action::Reload {
                run_id: "run-2".into(),
            })
            .is_none()
        );

        let mut loading = view.clone();
        loading.banner = BannerState::Loading {
            run_id: "run-1".into(),
            since_ms: 1_700_000_000_000,
        };
        assert!(
            loading
                .bind(Action::Reload {
                    run_id: "run-1".into(),
                })
                .is_none()
        );
    }

    #[test]
    fn toggle_menu_repo_requires_installed_matching_project_and_opposite_load()
    {
        let view = sample_view();
        let enable_app = view
            .bind(Action::ToggleMenuRepo {
                project_id: "proj-a".into(),
                repo: "app".into(),
                load: true,
            })
            .expect("disabled repo can enable");
        assert!(view.admits(&enable_app));

        // No-op toggle (same enabled state) rejected.
        assert!(
            view.bind(Action::ToggleMenuRepo {
                project_id: "proj-a".into(),
                repo: "app".into(),
                load: false,
            })
            .is_none()
        );

        // Wrong project rejected.
        assert!(
            view.bind(Action::ToggleMenuRepo {
                project_id: "proj-b".into(),
                repo: "app".into(),
                load: true,
            })
            .is_none()
        );

        // Missing direnv binary rejects menu toggle.
        let mut missing = view.clone();
        missing.direnv_installed = false;
        assert!(
            missing
                .bind(Action::ToggleMenuRepo {
                    project_id: "proj-a".into(),
                    repo: "app".into(),
                    load: true,
                })
                .is_none()
        );
    }

    #[test]
    fn fabricated_decide_action_is_rejected_by_deserializer() {
        assert_rejects_unknown_action_field::<Action>(
            r#"{"kind":"decide","repo":"app","load":true}"#,
        );
    }

    #[test]
    fn serialized_view_contains_no_envrc_text_or_env_values() {
        let value = serde_json::to_value(&sample_view()).unwrap();
        let pending =
            value.get("composer_pending").unwrap().as_object().unwrap();
        assert!(!pending.contains_key("envrc"));
        assert!(!pending.contains_key("env"));
        assert!(!pending.contains_key("text"));
        assert!(pending.contains_key("content_digest"));
    }
}

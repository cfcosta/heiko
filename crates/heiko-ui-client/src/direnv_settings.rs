//! Bounded read model and actions for the per-repository direnv Settings pane (#442).

use serde::{Deserialize, Serialize};

pub const PLUGIN_NAME: &str = "heiko-direnv";
pub const SETTINGS_PAGE: &str = "settings";
pub const REVIEW_SLOT: &str = "native/direnv-review";
pub const MAX_REPOS: usize = 64;

pub const LUAU_TYPES: &str = concat!(
    "export type DirenvRepoSetting = {\n",
    "    read project_id: string,\n",
    "    read repo_id: string,\n",
    "    read label: string,\n",
    "    read enabled: boolean,\n",
    "    read content_digest: string,\n",
    "    read revision: string,\n",
    "}\n",
    "export type DirenvSettings = {\n",
    "    read revision: string,\n",
    "    read scope_project: string?,\n",
    "    read direnv_available: boolean,\n",
    "    read rows: { read [number]: DirenvRepoSetting },\n",
    "    read has_review_slot: boolean,\n",
    "}\n",
    "export type DirenvSettingsAction =\n",
    "    | {\n",
    "        read kind: \"toggle_repo\",\n",
    "        read project_id: string,\n",
    "        read repo_id: string,\n",
    "        read load: boolean,\n",
    "        read content_digest: string,\n",
    "    }\n",
);

/// One repository row in the direnv Settings pane.
///
/// Identity is `(project_id, repo_id)` — never visible index or display label.
/// Never carries raw `.envrc` contents or environment variable values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoSetting {
    pub project_id: String,
    pub repo_id: String,
    pub label: String,
    pub enabled: bool,
    pub content_digest: String,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_project: Option<String>,
    pub direnv_available: bool,
    pub rows: Vec<RepoSetting>,
    pub has_review_slot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    ToggleRepo {
        project_id: String,
        repo_id: String,
        load: bool,
        content_digest: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn row(&self, project_id: &str, repo_id: &str) -> Option<&RepoSetting> {
        self.rows
            .iter()
            .find(|row| row.project_id == project_id && row.repo_id == repo_id)
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.revision.is_empty()
            || !self.direnv_available
            || self.rows.len() > MAX_REPOS
        {
            return None;
        }
        let allowed = match &action {
            Action::ToggleRepo {
                project_id,
                repo_id,
                load,
                content_digest,
            } => {
                if project_id.is_empty()
                    || repo_id.is_empty()
                    || content_digest.is_empty()
                {
                    false
                } else if self
                    .scope_project
                    .as_deref()
                    .is_some_and(|scope| scope != project_id.as_str())
                {
                    false
                } else if let Some(row) = self.row(project_id, repo_id) {
                    !row.content_digest.is_empty()
                        && !row.revision.is_empty()
                        && *load == !row.enabled
                        && row.content_digest == *content_digest
                } else {
                    false
                }
            }
        };
        allowed.then(|| Binding {
            revision: self.revision.clone(),
            action,
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.revision == binding.revision
            && self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rows() -> Vec<RepoSetting> {
        vec![
            RepoSetting {
                project_id: "proj-alpha".into(),
                repo_id: "repo-service-1".into(),
                label: "service".into(),
                enabled: false,
                content_digest: "digest-1a".into(),
                revision: "row-rev-1a".into(),
            },
            RepoSetting {
                project_id: "proj-alpha".into(),
                repo_id: "repo-service-2".into(),
                label: "service".into(),
                enabled: true,
                content_digest: "digest-2a".into(),
                revision: "row-rev-2a".into(),
            },
            RepoSetting {
                project_id: "proj-beta".into(),
                repo_id: "repo-other".into(),
                label: "other".into(),
                enabled: false,
                content_digest: "digest-3a".into(),
                revision: "row-rev-3a".into(),
            },
        ]
    }

    fn sample_view(
        scope_project: Option<&str>,
        direnv_available: bool,
    ) -> View {
        let rows: Vec<RepoSetting> = sample_rows()
            .into_iter()
            .filter(|row| {
                scope_project
                    .is_none_or(|scope| scope == row.project_id.as_str())
            })
            .collect();
        View {
            revision: "view-rev-1".into(),
            scope_project: scope_project.map(str::to_owned),
            direnv_available,
            rows,
            has_review_slot: false,
        }
    }

    #[test]
    fn binds_distinct_repo_ids_with_identical_labels_and_rejects_noop_or_stale()
    {
        let view = sample_view(Some("proj-alpha"), true);

        let enable_first = view
            .bind(Action::ToggleRepo {
                project_id: "proj-alpha".into(),
                repo_id: "repo-service-1".into(),
                load: true,
                content_digest: "digest-1a".into(),
            })
            .expect("disabled repo-service-1 can enable");
        assert!(view.admits(&enable_first));

        let disable_second = view
            .bind(Action::ToggleRepo {
                project_id: "proj-alpha".into(),
                repo_id: "repo-service-2".into(),
                load: false,
                content_digest: "digest-2a".into(),
            })
            .expect("enabled repo-service-2 can disable");
        assert!(view.admits(&disable_second));

        // Same-state toggle (no-op) must be refused.
        assert!(
            view.bind(Action::ToggleRepo {
                project_id: "proj-alpha".into(),
                repo_id: "repo-service-1".into(),
                load: false,
                content_digest: "digest-1a".into(),
            })
            .is_none()
        );

        // Changed .envrc content digest must be refused.
        assert!(
            view.bind(Action::ToggleRepo {
                project_id: "proj-alpha".into(),
                repo_id: "repo-service-1".into(),
                load: true,
                content_digest: "digest-1b".into(),
            })
            .is_none()
        );

        // Out-of-scope project must be refused.
        assert!(
            view.bind(Action::ToggleRepo {
                project_id: "proj-beta".into(),
                repo_id: "repo-other".into(),
                load: true,
                content_digest: "digest-3a".into(),
            })
            .is_none()
        );

        // Stale view revision rejects prior binding.
        let mut next = view.clone();
        next.revision = "view-rev-2".into();
        assert!(!next.admits(&enable_first));
    }

    #[test]
    fn unavailable_direnv_and_out_of_scope_rows_never_bind() {
        let unavailable = sample_view(None, false);
        assert!(
            unavailable
                .bind(Action::ToggleRepo {
                    project_id: "proj-alpha".into(),
                    repo_id: "repo-service-1".into(),
                    load: true,
                    content_digest: "digest-1a".into(),
                })
                .is_none()
        );

        // Defense in depth: even if a rogue out-of-scope row were present in
        // `rows`, `scope_project` still blocks binding.
        let mut rogue = sample_view(Some("proj-alpha"), true);
        rogue.rows.push(sample_rows().pop().unwrap());
        assert!(
            rogue
                .bind(Action::ToggleRepo {
                    project_id: "proj-beta".into(),
                    repo_id: "repo-other".into(),
                    load: true,
                    content_digest: "digest-3a".into(),
                })
                .is_none()
        );
    }

    #[test]
    fn serde_round_trip_and_rejects_unknown_secret_fields() {
        let view = sample_view(None, true);
        let json = serde_json::to_value(&view).expect("serialize view");
        let parsed: View = serde_json::from_value(json).expect("deserialize");
        assert_eq!(parsed, view);

        let action: Action = serde_json::from_value(serde_json::json!({
            "kind": "toggle_repo",
            "project_id": "proj-alpha",
            "repo_id": "repo-service-1",
            "load": true,
            "content_digest": "digest-1a"
        }))
        .expect("parse toggle action");
        assert_eq!(
            action,
            Action::ToggleRepo {
                project_id: "proj-alpha".into(),
                repo_id: "repo-service-1".into(),
                load: true,
                content_digest: "digest-1a".into(),
            }
        );

        // Unknown fields (such as raw envrc or env values) must be rejected.
        assert!(
            serde_json::from_value::<RepoSetting>(serde_json::json!({
                "project_id": "proj-alpha",
                "repo_id": "repo-service-1",
                "label": "service",
                "enabled": false,
                "content_digest": "digest-1a",
                "revision": "row-rev-1a",
                "envrc": "export SECRET=1"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<Action>(serde_json::json!({
                "kind": "toggle_repo",
                "project_id": "proj-alpha",
                "repo_id": "repo-service-1",
                "load": true,
                "content_digest": "digest-1a",
                "env": { "TOKEN": "secret" }
            }))
            .is_err()
        );
    }
}

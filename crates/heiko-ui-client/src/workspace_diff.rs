//! Bounded combined-diff filters, file rows, selection, and retry controls
//! for one project's Workspace screen.

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = concat!(
    "export type WorkspaceDiffChangeKind = \"added\" | \"modified\" | \"removed\"\n",
    "export type WorkspaceDiffFilterRun = {\n",
    "    read id: string,\n",
    "    read title: string,\n",
    "}\n",
    "export type WorkspaceDiffFileRow = {\n",
    "    read repo: string,\n",
    "    read path: string,\n",
    "    read revision: string,\n",
    "    read kind: WorkspaceDiffChangeKind,\n",
    "    read added: number,\n",
    "    read removed: number,\n",
    "    read touched_by: { read [number]: string },\n",
    "    read selected: boolean,\n",
    "}\n",
    "export type WorkspaceDiffState =\n",
    "    | { read kind: \"loading\" }\n",
    "    | { read kind: \"loaded\", read slot: string, read revision: string }\n",
    "    | { read kind: \"unavailable\", read reason: string?, read retry_revision: string }\n",
    "    | { read kind: \"failed\", read message: string, read retry_revision: string }\n",
    "export type WorkspaceDiff = {\n",
    "    read revision: string,\n",
    "    read filters_revision: string,\n",
    "    read project: string,\n",
    "    read snapshot_loaded: boolean,\n",
    "    read repo_names: { read [number]: string },\n",
    "    read repo_filter: string?,\n",
    "    read runs: { read [number]: WorkspaceDiffFilterRun },\n",
    "    read run_filter: string?,\n",
    "    read total_file_count: number,\n",
    "    read has_repo_errors: boolean,\n",
    "    read has_omitted_files: boolean,\n",
    "    read files: { read [number]: WorkspaceDiffFileRow },\n",
    "    read selected_state: WorkspaceDiffState?,\n",
    "}\n",
    "export type WorkspaceDiffAction =\n",
    "    | { read kind: \"set_repo_filter\", read repo: string? }\n",
    "    | { read kind: \"set_run_filter\", read run: string? }\n",
    "    | { read kind: \"clear_filters\" }\n",
    "    | { read kind: \"select_file\", read repo: string, read path: string }\n",
    "    | { read kind: \"retry_file_diff\", read repo: string, read path: string }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterRun {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRow {
    pub repo: String,
    pub path: String,
    pub revision: String,
    pub kind: ChangeKind,
    pub added: usize,
    pub removed: usize,
    pub touched_by: Vec<String>,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DiffState {
    Loading {},
    Loaded {
        slot: String,
        revision: String,
    },
    Unavailable {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        retry_revision: String,
    },
    Failed {
        message: String,
        retry_revision: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub filters_revision: String,
    pub project: String,
    pub snapshot_loaded: bool,
    pub repo_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_filter: Option<String>,
    pub runs: Vec<FilterRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_filter: Option<String>,
    pub total_file_count: usize,
    pub has_repo_errors: bool,
    pub has_omitted_files: bool,
    pub files: Vec<FileRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_state: Option<DiffState>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SetRepoFilter {
        #[serde(default)]
        repo: Option<String>,
    },
    SetRunFilter {
        #[serde(default)]
        run: Option<String>,
    },
    ClearFilters {},
    SelectFile {
        repo: String,
        path: String,
    },
    RetryFileDiff {
        repo: String,
        path: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::SetRepoFilter { repo } => {
                if let Some(name) = repo
                    && !self.repo_names.iter().any(|entry| entry == name)
                {
                    return None;
                }
                &self.filters_revision
            }
            Action::SetRunFilter { run } => {
                if let Some(id) = run
                    && !self.runs.iter().any(|entry| entry.id == *id)
                {
                    return None;
                }
                &self.filters_revision
            }
            Action::ClearFilters {} => {
                if self.repo_filter.is_none() && self.run_filter.is_none() {
                    return None;
                }
                &self.filters_revision
            }
            Action::SelectFile { repo, path } => {
                &self
                    .files
                    .iter()
                    .find(|file| file.repo == *repo && file.path == *path)?
                    .revision
            }
            Action::RetryFileDiff { repo, path } => {
                let is_selected = self.files.iter().any(|file| {
                    file.selected && file.repo == *repo && file.path == *path
                });
                if !is_selected {
                    return None;
                }
                match self.selected_state.as_ref()? {
                    DiffState::Unavailable { retry_revision, .. }
                    | DiffState::Failed { retry_revision, .. } => {
                        retry_revision
                    }
                    DiffState::Loading {} | DiffState::Loaded { .. } => {
                        return None;
                    }
                }
            }
        };
        Some(Binding {
            action,
            revision: revision.clone(),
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
        View {
            revision: "rev-1".into(),
            filters_revision: "flt-1".into(),
            project: "work".into(),
            snapshot_loaded: true,
            repo_names: vec!["api".into(), "web".into()],
            repo_filter: Some("api".into()),
            runs: vec![
                FilterRun {
                    id: "run-1".into(),
                    title: "Retry backoff".into(),
                },
                FilterRun {
                    id: "run-2".into(),
                    title: "Web header".into(),
                },
            ],
            run_filter: None,
            total_file_count: 2,
            has_repo_errors: false,
            has_omitted_files: false,
            files: vec![FileRow {
                repo: "api".into(),
                path: "src/lib.rs".into(),
                revision: "row-api-lib".into(),
                kind: ChangeKind::Modified,
                added: 4,
                removed: 1,
                touched_by: vec!["Retry backoff".into()],
                selected: true,
            }],
            selected_state: Some(DiffState::Failed {
                message: "disk timeout".into(),
                retry_revision: "retry-1".into(),
            }),
        }
    }

    #[test]
    fn workspace_diff_binds_valid_actions_and_rejects_hidden_or_stale_targets()
    {
        let view = sample_view();
        let set_repo = view
            .bind(Action::SetRepoFilter {
                repo: Some("web".into()),
            })
            .unwrap();
        let all_repos =
            view.bind(Action::SetRepoFilter { repo: None }).unwrap();
        let set_run = view
            .bind(Action::SetRunFilter {
                run: Some("run-1".into()),
            })
            .unwrap();
        let clear = view.bind(Action::ClearFilters {}).unwrap();
        let select = view
            .bind(Action::SelectFile {
                repo: "api".into(),
                path: "src/lib.rs".into(),
            })
            .unwrap();
        let retry = view
            .bind(Action::RetryFileDiff {
                repo: "api".into(),
                path: "src/lib.rs".into(),
            })
            .unwrap();

        assert!(view.admits(&set_repo));
        assert!(view.admits(&all_repos));
        assert!(view.admits(&set_run));
        assert!(view.admits(&clear));
        assert!(view.admits(&select));
        assert!(view.admits(&retry));

        // Unknown repo, unknown run, hidden file, and unselected retry are rejected.
        assert!(
            view.bind(Action::SetRepoFilter {
                repo: Some("missing".into()),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::SetRunFilter {
                run: Some("run-missing".into()),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::SelectFile {
                repo: "web".into(),
                path: "src/lib.rs".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::RetryFileDiff {
                repo: "web".into(),
                path: "src/lib.rs".into(),
            })
            .is_none()
        );

        // Revision change invalidates stale filter/selection/retry bindings.
        let mut updated = view.clone();
        updated.filters_revision = "flt-2".into();
        updated.files[0].revision = "row-api-lib-2".into();
        updated.selected_state = Some(DiffState::Unavailable {
            reason: Some("binary file".into()),
            retry_revision: "retry-2".into(),
        });
        assert!(!updated.admits(&set_repo));
        assert!(!updated.admits(&clear));
        assert!(!updated.admits(&select));
        assert!(!updated.admits(&retry));

        // Unavailable admits a fresh retry binding; Loaded rejects retry.
        let fresh_retry = updated
            .bind(Action::RetryFileDiff {
                repo: "api".into(),
                path: "src/lib.rs".into(),
            })
            .unwrap();
        assert!(updated.admits(&fresh_retry));

        updated.selected_state = Some(DiffState::Loaded {
            slot: "native/workspace-diff".into(),
            revision: "loaded-1".into(),
        });
        assert!(
            updated
                .bind(Action::RetryFileDiff {
                    repo: "api".into(),
                    path: "src/lib.rs".into(),
                })
                .is_none()
        );

        // ClearFilters is unavailable when no filter is active.
        updated.repo_filter = None;
        updated.run_filter = None;
        assert!(updated.bind(Action::ClearFilters {}).is_none());
    }
}

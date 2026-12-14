//! Bounded Workspace conflicts surface projection and revision-bound manual/agent
//! resolution actions.

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = concat!(
    "export type WorkspaceConflictResolutionState = \"unresolved\" | \"ready_to_apply\" | \"markerless_needs_choice\"\n",
    "export type WorkspaceConflictManualChoice = \"working_copy\" | \"keep_present\" | \"delete\"\n",
    "export type WorkspaceConflictModelRef = {\n",
    "    read provider: string,\n",
    "    read model: string,\n",
    "}\n",
    "export type WorkspaceConflictCollidingRun = {\n",
    "    read id: string,\n",
    "    read title: string,\n",
    "    read revision: string,\n",
    "}\n",
    "export type WorkspaceConflictItem = {\n",
    "    read repo: string,\n",
    "    read path: string,\n",
    "    read revision: string,\n",
    "    read colliding_runs: { read [number]: string },\n",
    "    read resolution_state: WorkspaceConflictResolutionState,\n",
    "    read added: number,\n",
    "    read removed: number,\n",
    "    read diff_preview: string?,\n",
    "    read can_open_editor: boolean,\n",
    "}\n",
    "export type WorkspaceConflicts = {\n",
    "    read revision: string,\n",
    "    read controls_revision: string,\n",
    "    read project: string,\n",
    "    read multi_repo: boolean,\n",
    "    read resolving_with_agent: boolean,\n",
    "    read selected_model: WorkspaceConflictModelRef,\n",
    "    read colliding_runs: { read [number]: WorkspaceConflictCollidingRun },\n",
    "    read conflicts: { read [number]: WorkspaceConflictItem },\n",
    "    read local_error: string?,\n",
    "}\n",
    "export type WorkspaceConflictsAction =\n",
    "    | { read kind: \"exclude_run\", read run: string }\n",
    "    | { read kind: \"apply_manual_resolution\", read repo: string, read path: string, read choice: WorkspaceConflictManualChoice }\n",
    "    | { read kind: \"resolve_with_agent\", read provider: string, read model: string }\n",
    "    | { read kind: \"open_in_editor\", read repo: string, read path: string }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionState {
    Unresolved,
    ReadyToApply,
    MarkerlessNeedsChoice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManualChoice {
    WorkingCopy,
    KeepPresent,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollidingRun {
    pub id: String,
    pub title: String,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConflictItem {
    pub repo: String,
    pub path: String,
    pub revision: String,
    pub colliding_runs: Vec<String>,
    pub resolution_state: ResolutionState,
    pub added: usize,
    pub removed: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_preview: Option<String>,
    pub can_open_editor: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub controls_revision: String,
    pub project: String,
    pub multi_repo: bool,
    pub resolving_with_agent: bool,
    pub selected_model: ModelRef,
    pub colliding_runs: Vec<CollidingRun>,
    pub conflicts: Vec<ConflictItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    ExcludeRun {
        run: String,
    },
    ApplyManualResolution {
        repo: String,
        path: String,
        choice: ManualChoice,
    },
    ResolveWithAgent {
        provider: String,
        model: String,
    },
    OpenInEditor {
        repo: String,
        path: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::ExcludeRun { run } => {
                &self
                    .colliding_runs
                    .iter()
                    .find(|entry| entry.id == *run)?
                    .revision
            }
            Action::ApplyManualResolution { repo, path, choice } => {
                let item = self
                    .conflicts
                    .iter()
                    .find(|entry| entry.repo == *repo && entry.path == *path)?;
                let allowed = match choice {
                    ManualChoice::WorkingCopy => {
                        item.resolution_state == ResolutionState::ReadyToApply
                    }
                    ManualChoice::KeepPresent | ManualChoice::Delete => {
                        item.resolution_state
                            == ResolutionState::MarkerlessNeedsChoice
                    }
                };
                if !allowed {
                    return None;
                }
                &item.revision
            }
            Action::ResolveWithAgent { provider, model } => {
                if self.resolving_with_agent
                    || self.conflicts.is_empty()
                    || *provider != self.selected_model.provider
                    || *model != self.selected_model.model
                {
                    return None;
                }
                &self.controls_revision
            }
            Action::OpenInEditor { repo, path } => {
                let item = self
                    .conflicts
                    .iter()
                    .find(|entry| entry.repo == *repo && entry.path == *path)?;
                if !item.can_open_editor {
                    return None;
                }
                &item.revision
            }
        };
        Some(Binding {
            action,
            revision: revision.clone(),
        })
    }
}

crate::common::impl_revision_view!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::assert_bind_admits_and_rejects_stale;

    fn sample_view() -> View {
        View {
            revision: "rev-1".into(),
            controls_revision: "ctrl-1".into(),
            project: "work".into(),
            multi_repo: true,
            resolving_with_agent: false,
            selected_model: ModelRef {
                provider: "openai".into(),
                model: "openai/gpt-5.4".into(),
            },
            colliding_runs: vec![
                CollidingRun {
                    id: "run-alpha".into(),
                    title: "Retry backoff".into(),
                    revision: "run-rev-a".into(),
                },
                CollidingRun {
                    id: "run-beta".into(),
                    title: "Rotation jitter".into(),
                    revision: "run-rev-b".into(),
                },
            ],
            conflicts: vec![
                ConflictItem {
                    repo: "api".into(),
                    path: "src/retry.rs".into(),
                    revision: "item-api".into(),
                    colliding_runs: vec![
                        "Retry backoff".into(),
                        "Rotation jitter".into(),
                    ],
                    resolution_state: ResolutionState::ReadyToApply,
                    added: 4,
                    removed: 2,
                    diff_preview: Some("@@ -1,2 +1,4 @@\n+resolved".into()),
                    can_open_editor: true,
                },
                ConflictItem {
                    repo: "web".into(),
                    path: "src/retry.rs".into(),
                    revision: "item-web".into(),
                    colliding_runs: vec!["Rotation jitter".into()],
                    resolution_state: ResolutionState::MarkerlessNeedsChoice,
                    added: 0,
                    removed: 0,
                    diff_preview: None,
                    can_open_editor: true,
                },
                ConflictItem {
                    repo: "docs".into(),
                    path: "README.md".into(),
                    revision: "item-docs".into(),
                    colliding_runs: vec!["Retry backoff".into()],
                    resolution_state: ResolutionState::Unresolved,
                    added: 1,
                    removed: 1,
                    diff_preview: None,
                    can_open_editor: false,
                },
            ],
            local_error: None,
        }
    }

    #[test]
    fn workspace_conflicts_binds_exact_repo_path_side_and_rejects_mismatches() {
        let view = sample_view();

        for (action, rev) in [
            (
                Action::ExcludeRun {
                    run: "run-alpha".into(),
                },
                "run-rev-a",
            ),
            (
                Action::ApplyManualResolution {
                    repo: "web".into(),
                    path: "src/retry.rs".into(),
                    choice: ManualChoice::Delete,
                },
                "item-web",
            ),
            (
                Action::OpenInEditor {
                    repo: "api".into(),
                    path: "src/retry.rs".into(),
                },
                "item-api",
            ),
        ] {
            assert_bind_admits_and_rejects_stale(&view, action, rev);
        }
        let apply_api = assert_bind_admits_and_rejects_stale(
            &view,
            Action::ApplyManualResolution {
                repo: "api".into(),
                path: "src/retry.rs".into(),
                choice: ManualChoice::WorkingCopy,
            },
            "item-api",
        );
        let keep_web = assert_bind_admits_and_rejects_stale(
            &view,
            Action::ApplyManualResolution {
                repo: "web".into(),
                path: "src/retry.rs".into(),
                choice: ManualChoice::KeepPresent,
            },
            "item-web",
        );
        let resolve_agent = assert_bind_admits_and_rejects_stale(
            &view,
            Action::ResolveWithAgent {
                provider: "openai".into(),
                model: "openai/gpt-5.4".into(),
            },
            "ctrl-1",
        );
        assert_ne!(apply_api.revision, keep_web.revision);

        // Wrong choice for each resolution state is rejected.
        assert!(
            view.bind(Action::ApplyManualResolution {
                repo: "api".into(),
                path: "src/retry.rs".into(),
                choice: ManualChoice::KeepPresent,
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ApplyManualResolution {
                repo: "web".into(),
                path: "src/retry.rs".into(),
                choice: ManualChoice::WorkingCopy,
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ApplyManualResolution {
                repo: "docs".into(),
                path: "README.md".into(),
                choice: ManualChoice::WorkingCopy,
            })
            .is_none()
        );

        // Editor launch denied when can_open_editor is false.
        assert!(
            view.bind(Action::OpenInEditor {
                repo: "docs".into(),
                path: "README.md".into(),
            })
            .is_none()
        );

        // Wrong model binding is rejected.
        assert!(
            view.bind(Action::ResolveWithAgent {
                provider: "anthropic".into(),
                model: "anthropic/claude-sonnet-4".into(),
            })
            .is_none()
        );

        // Refreshing conflict revision or resolving_with_agent rejects stale bindings.
        let mut refreshed = view.clone();
        refreshed.conflicts[0].revision = "item-api-v2".into();
        assert!(!refreshed.admits(&apply_api));
        assert!(refreshed.admits(&keep_web));

        let mut resolving = view;
        resolving.resolving_with_agent = true;
        assert!(!resolving.admits(&resolve_agent));
    }
}

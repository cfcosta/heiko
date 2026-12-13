//! Bounded Workspace `Your changes` routing, dependency prompt, discard
//! confirmation, and dirty file list contract for one project.

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = concat!(
    "export type WorkspaceMoveChangeKind = \"added\" | \"modified\" | \"removed\"\n",
    "export type WorkspaceMoveModelRef = {\n",
    "    read model: string,\n",
    "    read effort: string,\n",
    "    read speed: string,\n",
    "}\n",
    "export type WorkspaceMoveTargetRun = {\n",
    "    read id: string,\n",
    "    read title: string,\n",
    "    read revision: string,\n",
    "    read selected: boolean,\n",
    "}\n",
    "export type WorkspaceMoveDirtyFile = {\n",
    "    read repo: string,\n",
    "    read path: string,\n",
    "    read revision: string,\n",
    "    read kind: WorkspaceMoveChangeKind,\n",
    "    read added: number,\n",
    "    read removed: number,\n",
    "    read selected: boolean,\n",
    "    read can_open_editor: boolean,\n",
    "}\n",
    "export type WorkspaceMoveDependencyPrompt = {\n",
    "    read revision: string,\n",
    "    read blocking_runs: { read [number]: string },\n",
    "    read first_run_id: string,\n",
    "    read first_run_title: string,\n",
    "    read paths: { read [number]: string },\n",
    "    read selected_model: WorkspaceMoveModelRef,\n",
    "}\n",
    "export type WorkspaceMoveQueuedSlip = {\n",
    "    read revision: string,\n",
    "    read target_title: string,\n",
    "    read file_count: number,\n",
    "}\n",
    "export type WorkspaceMove = {\n",
    "    read revision: string,\n",
    "    read controls_revision: string,\n",
    "    read project: string,\n",
    "    read multi_repo: boolean,\n",
    "    read dirty_file_count: number,\n",
    "    read dirty_repo_count: number,\n",
    "    read dirty_added: number,\n",
    "    read dirty_removed: number,\n",
    "    read user_commits_above_megamerge: number,\n",
    "    read target_runs: { read [number]: WorkspaceMoveTargetRun },\n",
    "    read target_run: string?,\n",
    "    read target_title: string?,\n",
    "    read can_move_to_run: boolean,\n",
    "    read can_start_new_run: boolean,\n",
    "    read can_discard: boolean,\n",
    "    read confirming_discard: boolean,\n",
    "    read discard_prompt: string?,\n",
    "    read move_pending_title: string?,\n",
    "    read extract_pending: boolean,\n",
    "    read dependency: WorkspaceMoveDependencyPrompt?,\n",
    "    read queued_slip: WorkspaceMoveQueuedSlip?,\n",
    "    read dirty_files: { read [number]: WorkspaceMoveDirtyFile },\n",
    "}\n",
    "export type WorkspaceMoveAction =\n",
    "    | { read kind: \"pick_target_run\", read run: string }\n",
    "    | { read kind: \"move_to_run\", read target_run: string }\n",
    "    | { read kind: \"start_new_run\" }\n",
    "    | { read kind: \"choose_dependency_fork\", read parent_run: string }\n",
    "    | { read kind: \"choose_dependency_move\", read target_run: string }\n",
    "    | { read kind: \"dismiss_dependency\" }\n",
    "    | { read kind: \"cancel_queued_route\" }\n",
    "    | { read kind: \"click_discard\" }\n",
    "    | { read kind: \"confirm_discard\" }\n",
    "    | { read kind: \"cancel_discard\" }\n",
    "    | { read kind: \"select_dirty_file\", read repo: string, read path: string }\n",
    "    | { read kind: \"open_dirty_in_editor\", read repo: string, read path: string }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRef {
    pub model: String,
    pub effort: String,
    pub speed: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetRun {
    pub id: String,
    pub title: String,
    pub revision: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirtyFile {
    pub repo: String,
    pub path: String,
    pub revision: String,
    pub kind: ChangeKind,
    pub added: usize,
    pub removed: usize,
    pub selected: bool,
    pub can_open_editor: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyPrompt {
    pub revision: String,
    pub blocking_runs: Vec<String>,
    pub first_run_id: String,
    pub first_run_title: String,
    pub paths: Vec<String>,
    pub selected_model: ModelRef,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueuedSlip {
    pub revision: String,
    pub target_title: String,
    pub file_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub controls_revision: String,
    pub project: String,
    pub multi_repo: bool,
    pub dirty_file_count: usize,
    pub dirty_repo_count: usize,
    pub dirty_added: usize,
    pub dirty_removed: usize,
    pub user_commits_above_megamerge: usize,
    pub target_runs: Vec<TargetRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_title: Option<String>,
    pub can_move_to_run: bool,
    pub can_start_new_run: bool,
    pub can_discard: bool,
    pub confirming_discard: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_pending_title: Option<String>,
    pub extract_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependency: Option<DependencyPrompt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_slip: Option<QueuedSlip>,
    pub dirty_files: Vec<DirtyFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    PickTargetRun { run: String },
    MoveToRun { target_run: String },
    StartNewRun {},
    ChooseDependencyFork { parent_run: String },
    ChooseDependencyMove { target_run: String },
    DismissDependency {},
    CancelQueuedRoute {},
    ClickDiscard {},
    ConfirmDiscard {},
    CancelDiscard {},
    SelectDirtyFile { repo: String, path: String },
    OpenDirtyInEditor { repo: String, path: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::PickTargetRun { run } => {
                &self.target_runs.iter().find(|row| row.id == *run)?.revision
            }
            Action::MoveToRun { target_run } => {
                if !self.can_move_to_run
                    || self.target_run.as_deref() != Some(target_run.as_str())
                    || !self.target_runs.iter().any(|row| row.id == *target_run)
                {
                    return None;
                }
                &self.controls_revision
            }
            Action::StartNewRun {} => {
                if !self.can_start_new_run {
                    return None;
                }
                &self.controls_revision
            }
            Action::ChooseDependencyFork { parent_run } => {
                let dep = self.dependency.as_ref()?;
                if dep.first_run_id != *parent_run {
                    return None;
                }
                &dep.revision
            }
            Action::ChooseDependencyMove { target_run } => {
                let dep = self.dependency.as_ref()?;
                if dep.first_run_id != *target_run {
                    return None;
                }
                &dep.revision
            }
            Action::DismissDependency {} => &self.dependency.as_ref()?.revision,
            Action::CancelQueuedRoute {} => {
                &self.queued_slip.as_ref()?.revision
            }
            Action::ClickDiscard {} => {
                if !self.can_discard {
                    return None;
                }
                &self.controls_revision
            }
            Action::ConfirmDiscard {} => {
                if !self.can_discard || !self.confirming_discard {
                    return None;
                }
                &self.controls_revision
            }
            Action::CancelDiscard {} => {
                if !self.confirming_discard {
                    return None;
                }
                &self.controls_revision
            }
            Action::SelectDirtyFile { repo, path } => {
                &self
                    .dirty_files
                    .iter()
                    .find(|file| file.repo == *repo && file.path == *path)?
                    .revision
            }
            Action::OpenDirtyInEditor { repo, path } => {
                let file = self
                    .dirty_files
                    .iter()
                    .find(|file| file.repo == *repo && file.path == *path)?;
                if !file.can_open_editor {
                    return None;
                }
                &file.revision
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
            controls_revision: "ctrl-1".into(),
            project: "work".into(),
            multi_repo: true,
            dirty_file_count: 1,
            dirty_repo_count: 1,
            dirty_added: 4,
            dirty_removed: 1,
            user_commits_above_megamerge: 0,
            target_runs: vec![
                TargetRun {
                    id: "run-1".into(),
                    title: "Retry backoff".into(),
                    revision: "target-1".into(),
                    selected: true,
                },
                TargetRun {
                    id: "run-2".into(),
                    title: "Web header".into(),
                    revision: "target-2".into(),
                    selected: false,
                },
            ],
            target_run: Some("run-1".into()),
            target_title: Some("Retry backoff".into()),
            can_move_to_run: true,
            can_start_new_run: true,
            can_discard: true,
            confirming_discard: true,
            discard_prompt: Some("Discard 1 file?".into()),
            move_pending_title: None,
            extract_pending: false,
            dependency: Some(DependencyPrompt {
                revision: "dep-1".into(),
                blocking_runs: vec!["Retry backoff".into()],
                first_run_id: "run-1".into(),
                first_run_title: "Retry backoff".into(),
                paths: vec!["src/lib.rs".into()],
                selected_model: ModelRef {
                    model: "gpt-5.4".into(),
                    effort: "medium".into(),
                    speed: "standard".into(),
                },
            }),
            queued_slip: Some(QueuedSlip {
                revision: "queue-1".into(),
                target_title: "Retry backoff".into(),
                file_count: 1,
            }),
            dirty_files: vec![DirtyFile {
                repo: "api".into(),
                path: "src/lib.rs".into(),
                revision: "file-1".into(),
                kind: ChangeKind::Modified,
                added: 4,
                removed: 1,
                selected: false,
                can_open_editor: true,
            }],
        }
    }

    #[test]
    fn workspace_move_binds_valid_actions_and_rejects_stale_or_dropped_targets()
    {
        let view = sample_view();
        let pick = view
            .bind(Action::PickTargetRun {
                run: "run-2".into(),
            })
            .unwrap();
        let move_run = view
            .bind(Action::MoveToRun {
                target_run: "run-1".into(),
            })
            .unwrap();
        let start_new = view.bind(Action::StartNewRun {}).unwrap();
        let dep_fork = view
            .bind(Action::ChooseDependencyFork {
                parent_run: "run-1".into(),
            })
            .unwrap();
        let dep_move = view
            .bind(Action::ChooseDependencyMove {
                target_run: "run-1".into(),
            })
            .unwrap();
        let dep_dismiss = view.bind(Action::DismissDependency {}).unwrap();
        let cancel_q = view.bind(Action::CancelQueuedRoute {}).unwrap();
        let click_discard = view.bind(Action::ClickDiscard {}).unwrap();
        let confirm_discard = view.bind(Action::ConfirmDiscard {}).unwrap();
        let cancel_discard = view.bind(Action::CancelDiscard {}).unwrap();
        let select_file = view
            .bind(Action::SelectDirtyFile {
                repo: "api".into(),
                path: "src/lib.rs".into(),
            })
            .unwrap();
        let open_editor = view
            .bind(Action::OpenDirtyInEditor {
                repo: "api".into(),
                path: "src/lib.rs".into(),
            })
            .unwrap();

        assert!(view.admits(&pick));
        assert!(view.admits(&move_run));
        assert!(view.admits(&start_new));
        assert!(view.admits(&dep_fork));
        assert!(view.admits(&dep_move));
        assert!(view.admits(&dep_dismiss));
        assert!(view.admits(&cancel_q));
        assert!(view.admits(&click_discard));
        assert!(view.admits(&confirm_discard));
        assert!(view.admits(&cancel_discard));
        assert!(view.admits(&select_file));
        assert!(view.admits(&open_editor));

        // Mismatched targets or missing items are rejected.
        assert!(
            view.bind(Action::MoveToRun {
                target_run: "run-2".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::PickTargetRun {
                run: "missing".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ChooseDependencyFork {
                parent_run: "run-2".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ChooseDependencyMove {
                target_run: "run-2".into(),
            })
            .is_none()
        );

        // Dropped target run invalidates prior MoveToRun binding.
        let mut dropped = view.clone();
        dropped.target_runs.retain(|r| r.id != "run-1");
        dropped.target_run = Some("run-2".into());
        dropped.controls_revision = "ctrl-2".into();
        assert!(!dropped.admits(&move_run));

        // Edits changing controls_revision invalidate prior ConfirmDiscard.
        let mut edited = view.clone();
        edited.controls_revision = "ctrl-3".into();
        assert!(!edited.admits(&confirm_discard));

        // Phone disables OpenDirtyInEditor.
        let mut phone = view;
        phone.dirty_files[0].can_open_editor = false;
        phone.dirty_files[0].revision = "file-2".into();
        assert!(!phone.admits(&open_editor));
        assert!(
            phone
                .bind(Action::OpenDirtyInEditor {
                    repo: "api".into(),
                    path: "src/lib.rs".into(),
                })
                .is_none()
        );
    }
}

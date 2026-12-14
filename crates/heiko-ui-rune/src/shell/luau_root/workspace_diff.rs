//! Combined diff filters, file rows, selection, and retry host adapter for
//! the project Workspace screen.

use heiko_agent::tool::RunId;
use heiko_ui_client::workspace_diff::{
    Action,
    Binding,
    ChangeKind,
    DiffState,
    FileRow,
    FilterRun,
    View,
};
use heiko_ui_state::project_workspace::{
    CombinedDiffLoadState,
    ProjectWorkspaceIntent,
    ProjectWorkspaceSurface,
};

use super::{
    canonical_digest as digest,
    display_capped as display,
    plugin_helpers::{
        CapturedWorkspace,
        capture_workspace_vm,
        map_change_kind,
        run_title_for,
    },
};
use crate::RuneShellState;

#[derive(PartialEq)]
pub(super) struct WorkspaceDiff {
    pub(super) view: View,
}

impl WorkspaceDiff {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let CapturedWorkspace {
            vm,
            project,
            snapshot_revision,
            diff_keys,
            ..
        } = capture_workspace_vm(
            state,
            Some(ProjectWorkspaceSurface::CombinedDiff),
        )?;
        let runs: Vec<FilterRun> = vm
            .runs
            .iter()
            .filter(|row| !row.effective_excluded)
            .map(|row| FilterRun {
                id: row.run.0.to_string(),
                title: display(&row.title, 180),
            })
            .collect();
        let run_filter = vm.run_filter.as_ref().map(|id| id.0.to_string());
        let run_ids: Vec<&str> = runs.iter().map(|r| r.id.as_str()).collect();

        let filters_revision = digest((
            &project,
            snapshot_revision,
            vm.snapshot_loaded,
            &vm.repo_names,
            &vm.repo_filter,
            &run_ids,
            &run_filter,
        ));

        let files: Vec<FileRow> = vm
            .visible_combined_files
            .iter()
            .map(|file| {
                let kind = map_change_kind(
                    file.kind,
                    ChangeKind::Added,
                    ChangeKind::Modified,
                    ChangeKind::Removed,
                );
                let selected = vm
                    .selected_file
                    .as_ref()
                    .is_some_and(|(r, p)| r == &file.repo && p == &file.path);
                let diff_key =
                    diff_keys.get(&file.repo).cloned().unwrap_or_default();
                let touched_by = file
                    .touched_by
                    .iter()
                    .map(|id| run_title_for(&vm.runs, id))
                    .collect();
                let row_revision = digest((
                    &filters_revision,
                    &file.repo,
                    &file.path,
                    &diff_key,
                    kind,
                    file.added,
                    file.removed,
                    selected,
                ));
                FileRow {
                    repo: file.repo.clone(),
                    path: file.path.clone(),
                    revision: row_revision,
                    kind,
                    added: file.added,
                    removed: file.removed,
                    touched_by,
                    selected,
                }
            })
            .collect();

        let selected_state =
            files.iter().find(|file| file.selected).map(|selected| {
                let diff_key =
                    diff_keys.get(&selected.repo).cloned().unwrap_or_default();
                match vm.selected_diff_state.as_ref() {
                    Some(CombinedDiffLoadState::Loaded(_)) => {
                        let loaded_revision = digest((
                            &project,
                            &selected.repo,
                            &selected.path,
                            &diff_key,
                        ));
                        DiffState::Loaded {
                            slot: super::native_diff::SLOT.to_owned(),
                            revision: loaded_revision,
                        }
                    }
                    Some(CombinedDiffLoadState::Unavailable { reason }) => {
                        let clean_reason = reason
                            .as_deref()
                            .filter(|r| !r.is_empty())
                            .map(|r| display(r, 240));
                        let retry_revision = digest((
                            &project,
                            snapshot_revision,
                            &selected.repo,
                            &selected.path,
                            &diff_key,
                            "unavailable",
                            &clean_reason,
                        ));
                        DiffState::Unavailable {
                            reason: clean_reason,
                            retry_revision,
                        }
                    }
                    Some(CombinedDiffLoadState::Failed { message }) => {
                        let clean_message = display(message, 240);
                        let retry_revision = digest((
                            &project,
                            snapshot_revision,
                            &selected.repo,
                            &selected.path,
                            &diff_key,
                            "failed",
                            &clean_message,
                        ));
                        DiffState::Failed {
                            message: clean_message,
                            retry_revision,
                        }
                    }
                    None | Some(CombinedDiffLoadState::Loading) => {
                        DiffState::Loading {}
                    }
                }
            });

        let has_repo_errors = !vm.repo_errors.is_empty();
        let has_omitted_files = !vm.omitted_large_files.is_empty();
        let file_revs: Vec<(&str, &str, &str)> = files
            .iter()
            .map(|f| (f.repo.as_str(), f.path.as_str(), f.revision.as_str()))
            .collect();
        let revision = digest((
            &filters_revision,
            &file_revs,
            &selected_state,
            vm.total_combined_file_count,
            has_repo_errors,
            has_omitted_files,
        ));

        Some(Self {
            view: View {
                revision,
                filters_revision,
                project,
                snapshot_loaded: vm.snapshot_loaded,
                repo_names: vm.repo_names,
                repo_filter: vm.repo_filter,
                runs,
                run_filter,
                total_file_count: vm.total_combined_file_count,
                has_repo_errors,
                has_omitted_files,
                files,
                selected_state,
            },
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::SetRepoFilter { repo } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::SetRepoFilter(repo.clone()),
                );
            }
            Action::SetRunFilter { run } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::SetRunFilter(
                        run.as_ref().map(|id| RunId(id.clone().into())),
                    ),
                );
            }
            Action::ClearFilters {} => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClearFilters,
                );
            }
            Action::SelectFile { repo, path } => {
                let is_selected =
                    self.view.files.iter().any(|f| {
                        f.selected && f.repo == *repo && f.path == *path
                    });
                let next = if is_selected {
                    None
                } else {
                    Some((repo.clone(), path.clone()))
                };
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::SelectFile(next),
                );
            }
            Action::RetryFileDiff { repo, path } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::RetryFileDiff {
                        repo: repo.clone(),
                        path: path.clone(),
                    },
                );
            }
        }
    }
}

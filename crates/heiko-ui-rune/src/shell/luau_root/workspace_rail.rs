//! Workspace header, run rail, banners, empty state, and native launch controls
//! host adapter.

use heiko_agent::tool::RunId;
use heiko_ui_client::workspace_rail::{
    Action,
    Binding,
    ExtractOutcome,
    MoveFeedback,
    OmittedFile,
    OriginSync,
    PrimaryAction,
    QueuedRoute,
    RepoError,
    RunRow,
    RunStatus,
    Surface,
    View,
};
use heiko_ui_state::{
    project_workspace::{
        ProjectWorkspaceIntent,
        ProjectWorkspaceRunRow,
        ProjectWorkspaceSurface,
        WorkspaceExtractOutcome,
        WorkspaceMoveFeedback,
        WorkspacePrimaryAction,
        WorkspaceRunStatus,
    },
    route::Route,
};

use super::{canonical_digest as digest, display_capped as display};
use crate::{
    RuneShellState,
    state::{ShellLayout, resolve_workspace_project_id},
};

pub(super) const SURFACE_SLOT: &str = "native/workspace-surface";

#[derive(PartialEq)]
pub(super) struct WorkspaceRail {
    pub(super) view: View,
    selected_file: Option<(String, String)>,
}

fn run_title_for(runs: &[ProjectWorkspaceRunRow], run_id: &RunId) -> String {
    let raw = runs
        .iter()
        .find(|row| &row.run == run_id)
        .map(|row| row.title.as_str())
        .filter(|title| !title.is_empty())
        .unwrap_or(run_id.0.as_ref());
    display(raw, 180)
}

impl WorkspaceRail {
    pub(super) fn capture(
        state: &RuneShellState,
        compact: bool,
    ) -> Option<Self> {
        let (is_workspace, snapshot_revision) = state.with_workspace(|ws| {
            let is_workspace = matches!(ws.route(), Route::Workspace);
            let rev = resolve_workspace_project_id(ws)
                .and_then(|id| ws.project_workspace(&id))
                .map(|snap| snap.revision)
                .unwrap_or(0);
            (is_workspace, rev)
        });
        if !is_workspace {
            return None;
        }

        let vm = crate::workspace_screen::view_model_for(state);
        let project = vm
            .project
            .as_ref()
            .map(|id| id.0.clone())
            .unwrap_or_default();

        let surface = match vm.surface {
            ProjectWorkspaceSurface::EmptyNoRepos => Surface::EmptyNoRepos,
            ProjectWorkspaceSurface::Conflicts => Surface::Conflicts,
            ProjectWorkspaceSurface::YourChanges => Surface::YourChanges,
            ProjectWorkspaceSurface::CombinedDiff => Surface::CombinedDiff,
        };
        let primary_action = vm.primary_action.map(|action| match action {
            WorkspacePrimaryAction::ResolveConflicts => {
                PrimaryAction::ResolveConflicts
            }
            WorkspacePrimaryAction::MoveToRun => PrimaryAction::MoveToRun,
            WorkspacePrimaryAction::OpenTerminal => PrimaryAction::OpenTerminal,
        });

        let can_launch = state.supports_client_workspace_terminal() && !compact;
        let can_open_terminal = can_launch;
        let can_open_editor = can_launch;
        let has_dirty =
            !vm.dirty_files.is_empty() || vm.user_commits_above_megamerge > 0;
        let has_surface = surface != Surface::EmptyNoRepos;

        let last_notice = vm
            .last_notice
            .as_deref()
            .filter(|n| !n.is_empty())
            .map(|n| display(n, 320));
        let repo_errors: Vec<RepoError> = vm
            .repo_errors
            .iter()
            .map(|(repo, message)| RepoError {
                repo: display(repo, 120),
                message: display(message, 240),
            })
            .collect();
        let omitted_large_files: Vec<OmittedFile> = vm
            .omitted_large_files
            .iter()
            .map(|file| OmittedFile {
                repo: file.repo.clone(),
                path: file.path.clone(),
                size: file.size,
                max_size: file.max_size,
            })
            .collect();
        let move_feedback =
            vm.move_feedback.as_ref().map(|feedback| match feedback {
                WorkspaceMoveFeedback::Pending { target_run } => {
                    MoveFeedback::Pending {
                        target_run: target_run.0.to_string(),
                        target_title: run_title_for(&vm.runs, target_run),
                    }
                }
                WorkspaceMoveFeedback::Queued {
                    target_run,
                    file_count,
                } => MoveFeedback::Queued {
                    target_run: target_run.0.to_string(),
                    target_title: run_title_for(&vm.runs, target_run),
                    file_count: *file_count,
                },
                WorkspaceMoveFeedback::Applied { target_run } => {
                    MoveFeedback::Applied {
                        target_run: target_run.0.to_string(),
                        target_title: run_title_for(&vm.runs, target_run),
                    }
                }
                WorkspaceMoveFeedback::Failed {
                    target_run,
                    message,
                } => MoveFeedback::Failed {
                    target_run: target_run.0.to_string(),
                    target_title: run_title_for(&vm.runs, target_run),
                    message: display(message, 240),
                },
            });
        let extract_outcome =
            vm.extract_outcome.as_ref().map(|outcome| match outcome {
                WorkspaceExtractOutcome::Pending => ExtractOutcome::Pending {},
                WorkspaceExtractOutcome::Created {
                    run,
                    title,
                    file_count,
                } => ExtractOutcome::Created {
                    run: run.0.to_string(),
                    title: display(title, 180),
                    file_count: *file_count,
                },
                WorkspaceExtractOutcome::Failed { message } => {
                    ExtractOutcome::Failed {
                        message: display(message, 240),
                    }
                }
            });

        let has_queued_route =
            vm.runs.iter().any(|row| row.queued_route.is_some());

        let picker_revision = digest((
            &project,
            snapshot_revision,
            surface,
            &vm.repo_names,
            vm.terminal_picker_open,
            can_open_terminal,
            can_open_editor,
            &vm.selected_file,
        ));
        let controls_revision = digest((
            &project,
            snapshot_revision,
            vm.snapshot_loaded,
            surface,
            primary_action,
            vm.resolving_with_agent,
            can_open_terminal,
            can_open_editor,
            repo_errors.len(),
            has_queued_route,
            &move_feedback,
            &extract_outcome,
        ));

        let runs: Vec<RunRow> = vm
            .runs
            .iter()
            .map(|row| {
                let status = match row.status {
                    WorkspaceRunStatus::InProgress => RunStatus::InProgress,
                    WorkspaceRunStatus::InReview => RunStatus::InReview,
                };
                let queued_route =
                    row.queued_route.as_ref().map(|queued| QueuedRoute {
                        target_run: queued.target_run.0.to_string(),
                        commit_title: display(&queued.commit_title, 180),
                        file_count: queued.file_count,
                    });
                let row_revision = digest((
                    &controls_revision,
                    row.run.0.as_ref(),
                    row.effective_excluded,
                    row.optimistic_pending,
                    row.conflicted,
                    row.needs_rebase,
                    &row.main_conflict_paths,
                    &queued_route,
                ));
                RunRow {
                    id: row.run.0.to_string(),
                    revision: row_revision,
                    title: display(&row.title, 180),
                    status,
                    running: row.running,
                    excluded: row.effective_excluded,
                    optimistic_pending: row.optimistic_pending,
                    touched_repos: row.touched_repos.clone(),
                    conflicted: row.conflicted,
                    needs_rebase: row.needs_rebase,
                    main_conflict_paths: row.main_conflict_paths.clone(),
                    queued_route,
                }
            })
            .collect();

        let origin_sync = OriginSync {
            up_to_date: vm.origin_sync.up_to_date,
            behind_commits: vm.origin_sync.behind_commits,
        };
        let run_revs: Vec<(&str, &str)> = runs
            .iter()
            .map(|r| (r.id.as_str(), r.revision.as_str()))
            .collect();
        let revision = digest((
            &controls_revision,
            &picker_revision,
            &run_revs,
            &last_notice,
            &repo_errors,
            &omitted_large_files,
            has_dirty,
            vm.dirty_added,
            vm.dirty_removed,
            vm.user_commits_above_megamerge,
            &origin_sync,
        ));

        Some(Self {
            view: View {
                revision,
                controls_revision,
                picker_revision,
                project,
                snapshot_loaded: vm.snapshot_loaded,
                surface,
                primary_action,
                can_open_terminal,
                can_open_editor,
                resolving_with_agent: vm.resolving_with_agent,
                terminal_picker_open: vm.terminal_picker_open,
                has_dirty,
                dirty_added: vm.dirty_added,
                dirty_removed: vm.dirty_removed,
                user_commits_above_megamerge: vm.user_commits_above_megamerge,
                repo_names: vm.repo_names,
                included_run_count: vm.included_run_count,
                runs,
                origin_sync,
                last_notice,
                repo_errors,
                omitted_large_files,
                move_feedback,
                extract_outcome,
                has_surface,
            },
            selected_file: vm.selected_file,
        })
    }

    pub(super) fn draw_surface(
        &self,
        state: &RuneShellState,
        layout: ShellLayout,
        theme: &heiko_ui_kit_rune::theme::Theme,
    ) -> Option<rune::El> {
        if !self.view.has_surface {
            return None;
        }
        crate::workspace_screen::workspace_surface_body(state, layout, theme)
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::ToggleExclude { run } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ToggleExclude {
                        run: RunId(run.clone().into()),
                    },
                );
            }
            Action::OpenRun { run } => {
                state.navigate_workspace(Route::Run(RunId(run.clone().into())));
            }
            Action::RebaseRun { run } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickRebaseConflictedRun {
                        run: RunId(run.clone().into()),
                    },
                );
            }
            Action::CancelQueuedRoute {} => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::CancelQueuedRoute,
                );
            }
            Action::RetryRefresh {} => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::RetryRefresh,
                );
            }
            Action::UpdateFromMain {} => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickUpdateFromMain,
                );
            }
            Action::ResolveWithAgent {} => {
                let model = state.active_model_choice();
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickResolveWithAgent { model },
                );
            }
            Action::OpenTerminal {} => {
                let intent = if self.view.repo_names.len() > 1 {
                    ProjectWorkspaceIntent::ToggleTerminalPicker
                } else {
                    ProjectWorkspaceIntent::ClickOpenTerminal { repo: None }
                };
                state.dispatch_project_workspace(intent);
            }
            Action::LaunchTerminal { repo } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickOpenTerminal {
                        repo: repo.clone(),
                    },
                );
            }
            Action::CloseTerminalPicker {} => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::CloseTerminalPicker,
                );
            }
            Action::OpenEditor {} => {
                let file = if self.view.surface == Surface::YourChanges {
                    None
                } else {
                    self.selected_file
                };
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickOpenInEditor { file },
                );
            }
            Action::AddRepositories {} => {
                state.navigate_workspace(Route::Repositories);
            }
        }
    }
}

//! Workspace `Your changes` routing, dependency choice, discard confirmation,
//! and dirty file list host adapter.

use heiko_agent::tool::RunId;
use heiko_ui_client::workspace_move::{
    Action,
    Binding,
    ChangeKind,
    DependencyPrompt,
    DirtyFile,
    ModelRef,
    QueuedSlip,
    TargetRun,
    View,
};
use heiko_ui_data::diff::ChangeKind as DataChangeKind;
use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};
use heiko_ui_state::{
    models::{ModelChoice, Speed},
    project_workspace::{
        ProjectWorkspaceIntent,
        ProjectWorkspaceRunRow,
        ProjectWorkspaceSurface,
        ProjectWorkspaceViewModel,
        WorkspaceExtractOutcome,
        WorkspaceMoveFeedback,
    },
    route::Route,
};
use rune::{El, edit_access, row, text_input};

use super::{canonical_digest as digest, display_capped as display};
use crate::{RuneShellState, state::resolve_workspace_project_id};

pub(super) const COMMIT_TITLE_SLOT: &str = "native/workspace-commit-title";

#[derive(PartialEq)]
pub(super) struct WorkspaceMove {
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

fn map_change_kind(kind: DataChangeKind) -> ChangeKind {
    match kind {
        DataChangeKind::Added => ChangeKind::Added,
        DataChangeKind::Modified => ChangeKind::Modified,
        DataChangeKind::Removed => ChangeKind::Removed,
    }
}

fn speed_wire_name(speed: Speed) -> &'static str {
    match speed {
        Speed::Standard => "standard",
        Speed::Fast => "fast",
        Speed::Ultrafast => "ultrafast",
    }
}

fn model_ref(choice: &ModelChoice) -> ModelRef {
    ModelRef {
        model: display(&choice.model, 128),
        effort: choice.effort.label().to_owned(),
        speed: speed_wire_name(choice.speed).to_owned(),
    }
}

fn discard_confirm_prompt(vm: &ProjectWorkspaceViewModel) -> String {
    let files = vm.dirty_file_count;
    let repos = vm.dirty_repo_count;
    let saved = vm.user_commits_above_megamerge;
    let file_noun = if files == 1 { "file" } else { "files" };
    let saved_noun = if saved == 1 { "change" } else { "changes" };

    match (files > 0, saved > 0) {
        (true, true) if repos > 1 => format!(
            "Discard {files} {file_noun} across {repos} repositories and {saved} saved {saved_noun}?"
        ),
        (true, true) => {
            format!(
                "Discard {files} {file_noun} and {saved} saved {saved_noun}?"
            )
        }
        (true, false) if repos > 1 => {
            format!("Discard {files} {file_noun} across {repos} repositories?")
        }
        (true, false) => format!("Discard {files} {file_noun}?"),
        (false, true) => format!("Discard {saved} saved {saved_noun}?"),
        (false, false) => "Discard workspace changes?".to_owned(),
    }
}

/// Renders the native 1-line commit summary `text_input` mounted in
/// [`COMMIT_TITLE_SLOT`] so IME, focus, and newer titles survive resize and
/// stale rejections.
pub(super) fn draw_commit_title(state: &RuneShellState, theme: &Theme) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .h(size::BUTTON_MEDIUM)
        .px(sp(3.0))
        .center_y()
        .fill(theme.card)
        .border(size::LINE, theme.border_strong)
        .radius(radius::CONTROL)
        .child(
            text_input(
                &state.workspace_commit_title.edit,
                text_style(Type::CONTROL),
            )
            .key("ws-commit-title-input")
            .label("Summary")
            .single_line()
            .grow(1.0)
            .min_w(0.0)
            .color(theme.text)
            .placeholder("Summary (optional)", theme.dim)
            .on_edit(edit_access(|state: &mut RuneShellState| {
                &mut state.workspace_commit_title.edit
            })),
        )
}

impl WorkspaceMove {
    pub(super) fn capture(
        state: &RuneShellState,
        compact: bool,
    ) -> Option<Self> {
        let (is_workspace, snapshot_revision, discard_scope) = state
            .with_workspace(|ws| {
                let is_workspace = matches!(ws.route(), Route::Workspace);
                let snap = resolve_workspace_project_id(ws)
                    .and_then(|id| ws.project_workspace(&id));
                let rev = snap.map(|s| s.revision).unwrap_or(0);
                let scope = snap.map(|s| s.discard_scope());
                (is_workspace, rev, scope)
            });
        if !is_workspace {
            return None;
        }

        let vm = crate::workspace_screen::view_model_for(state);
        if vm.surface != ProjectWorkspaceSurface::YourChanges {
            return None;
        }

        let project = vm
            .project
            .as_ref()
            .map(|id| id.0.clone())
            .unwrap_or_default();
        let multi_repo = vm.repo_names.len() > 1;
        let can_open_editor =
            state.supports_client_workspace_terminal() && !compact;

        let target_runs: Vec<TargetRun> = vm
            .runs
            .iter()
            .filter(|row| !row.effective_excluded)
            .map(|row| {
                let id = row.run.0.to_string();
                let title = display(&row.title, 180);
                let selected = vm.target_run.as_ref() == Some(&row.run);
                let revision = digest((
                    &project,
                    snapshot_revision,
                    &id,
                    &title,
                    selected,
                ));
                TargetRun {
                    id,
                    title,
                    revision,
                    selected,
                }
            })
            .collect();

        let target_run = vm
            .target_run
            .as_ref()
            .filter(|run| {
                target_runs.iter().any(|row| row.id == run.0.as_ref())
            })
            .map(|run| run.0.to_string());
        let target_title = vm
            .target_run
            .as_ref()
            .filter(|run| {
                target_runs.iter().any(|row| row.id == run.0.as_ref())
            })
            .map(|run| run_title_for(&vm.runs, run));

        let move_pending_title = match &vm.move_feedback {
            Some(WorkspaceMoveFeedback::Pending { target_run }) => {
                Some(run_title_for(&vm.runs, target_run))
            }
            _ => None,
        };
        let extract_pending = matches!(
            vm.extract_outcome,
            Some(WorkspaceExtractOutcome::Pending)
        );
        let discard_prompt =
            vm.confirming_discard.then(|| discard_confirm_prompt(&vm));

        let active_model = model_ref(&state.active_model_choice());
        let dependency = vm.dependency_block.as_ref().and_then(|block| {
            let first_run = block.blocking_runs.first()?;
            let first_run_id = first_run.0.to_string();
            let first_run_title = run_title_for(&vm.runs, first_run);
            let blocking_runs: Vec<String> = block
                .blocking_runs
                .iter()
                .map(|id| run_title_for(&vm.runs, id))
                .collect();
            let paths: Vec<String> =
                block.paths.iter().map(|p| display(p, 240)).collect();
            let revision = digest((
                &project,
                snapshot_revision,
                &first_run_id,
                &blocking_runs,
                &paths,
                &block.commit_title,
                &active_model,
            ));
            Some(DependencyPrompt {
                revision,
                blocking_runs,
                first_run_id,
                first_run_title,
                paths,
                selected_model: active_model,
            })
        });

        let queued_slip = vm.queued_route.as_ref().map(|queued| {
            let target_title = run_title_for(&vm.runs, &queued.target_run);
            let revision = digest((
                &project,
                snapshot_revision,
                queued.target_run.0.as_ref(),
                &target_title,
                queued.file_count,
            ));
            QueuedSlip {
                revision,
                target_title,
                file_count: queued.file_count,
            }
        });

        let dirty_files: Vec<DirtyFile> = vm
            .dirty_files
            .iter()
            .map(|dirty| {
                let kind = map_change_kind(dirty.kind);
                let selected = vm
                    .selected_file
                    .as_ref()
                    .is_some_and(|(r, p)| r == &dirty.repo && p == &dirty.path);
                let revision = digest((
                    &project,
                    snapshot_revision,
                    &dirty.repo,
                    &dirty.path,
                    kind,
                    dirty.added,
                    dirty.removed,
                    selected,
                    can_open_editor,
                ));
                DirtyFile {
                    repo: dirty.repo.clone(),
                    path: dirty.path.clone(),
                    revision,
                    kind,
                    added: dirty.added,
                    removed: dirty.removed,
                    selected,
                    can_open_editor,
                }
            })
            .collect();

        let target_revs: Vec<(&str, &str)> = target_runs
            .iter()
            .map(|row| (row.id.as_str(), row.revision.as_str()))
            .collect();
        let controls_revision = digest((
            &project,
            snapshot_revision,
            &discard_scope,
            &target_revs,
            &target_run,
            vm.can_move_to_run,
            vm.can_start_new_run,
            vm.can_discard,
            vm.confirming_discard,
            &move_pending_title,
            extract_pending,
        ));
        let file_revs: Vec<(&str, &str, &str)> = dirty_files
            .iter()
            .map(|f| (f.repo.as_str(), f.path.as_str(), f.revision.as_str()))
            .collect();
        let revision = digest((
            &controls_revision,
            multi_repo,
            vm.dirty_file_count,
            vm.dirty_repo_count,
            vm.dirty_added,
            vm.dirty_removed,
            vm.user_commits_above_megamerge,
            &discard_prompt,
            &dependency,
            &queued_slip,
            &file_revs,
        ));

        Some(Self {
            view: View {
                revision,
                controls_revision,
                project,
                multi_repo,
                dirty_file_count: vm.dirty_file_count,
                dirty_repo_count: vm.dirty_repo_count,
                dirty_added: vm.dirty_added,
                dirty_removed: vm.dirty_removed,
                user_commits_above_megamerge: vm.user_commits_above_megamerge,
                target_runs,
                target_run,
                target_title,
                can_move_to_run: vm.can_move_to_run,
                can_start_new_run: vm.can_start_new_run,
                can_discard: vm.can_discard,
                confirming_discard: vm.confirming_discard,
                discard_prompt,
                move_pending_title,
                extract_pending,
                dependency,
                queued_slip,
                dirty_files,
            },
            selected_file: vm.selected_file,
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::PickTargetRun { run } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::PickTargetRun(RunId(
                        run.clone().into(),
                    )),
                );
            }
            Action::MoveToRun { .. } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickMoveToRun,
                );
            }
            Action::StartNewRun {} => {
                let model = state.active_model_choice();
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickStartNewRun {
                        model,
                        request: None,
                    },
                );
            }
            Action::ChooseDependencyFork { parent_run } => {
                let model = state.active_model_choice();
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ChooseDependencyFork {
                        parent_run: RunId(parent_run.clone().into()),
                        model,
                    },
                );
            }
            Action::ChooseDependencyMove { target_run } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ChooseDependencyMove {
                        target_run: RunId(target_run.clone().into()),
                    },
                );
            }
            Action::DismissDependency {} => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::DismissDependency,
                );
            }
            Action::CancelQueuedRoute {} => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::CancelQueuedRoute,
                );
            }
            Action::ClickDiscard {} => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickDiscard,
                );
            }
            Action::ConfirmDiscard {} => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ConfirmDiscard,
                );
            }
            Action::CancelDiscard {} => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::CancelDiscard,
                );
            }
            Action::SelectDirtyFile { repo, path } => {
                let target = (repo.clone(), path.clone());
                let next = if self.selected_file.as_ref() == Some(&target) {
                    None
                } else {
                    Some(target)
                };
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::SelectFile(next),
                );
            }
            Action::OpenDirtyInEditor { repo, path } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickOpenInEditor {
                        file: Some((repo.clone(), path.clone())),
                    },
                );
            }
        }
    }
}

//! Workspace conflicts surface host adapter.

use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_ui_client::workspace_conflicts::{
    Action,
    Binding,
    CollidingRun,
    ConflictItem,
    ManualChoice,
    ModelRef,
    ResolutionState,
    View,
};
use heiko_ui_state::{
    models::ModelChoice,
    project_workspace::{
        ConflictResolutionState,
        ManualConflictChoice,
        ProjectWorkspaceIntent,
        ProjectWorkspaceRunRow,
        ProjectWorkspaceSurface,
    },
    route::Route,
};

use super::{canonical_digest as digest, display_capped as display};
use crate::{RuneShellState, state::resolve_workspace_project_id};

const MAX_DIFF_PREVIEW_LINES: usize = 24;
const MAX_DIFF_PREVIEW_CHARS: usize = 1200;

#[derive(PartialEq)]
pub(super) struct WorkspaceConflicts {
    pub(super) view: View,
    model_choice: ModelChoice,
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

fn bounded_diff_preview(unified: &str) -> Option<String> {
    if unified.trim().is_empty() {
        return None;
    }
    let mut lines = Vec::new();
    let mut remaining = MAX_DIFF_PREVIEW_CHARS;
    let mut truncated = false;
    for line in unified.lines() {
        if lines.len() >= MAX_DIFF_PREVIEW_LINES || remaining == 0 {
            truncated = true;
            break;
        }
        let clean: String = line
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .take(remaining)
            .collect();
        remaining = remaining.saturating_sub(clean.chars().count() + 1);
        lines.push(clean);
    }
    if lines.is_empty() {
        return None;
    }
    if truncated {
        lines.push("\u{2026}".to_owned());
    }
    Some(lines.join("\n"))
}

impl WorkspaceConflicts {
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
        if vm.surface != ProjectWorkspaceSurface::Conflicts {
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

        let model_choice = state.active_model_choice();
        let provider = model_choice
            .model
            .split_once('/')
            .map(|(p, _)| p.to_owned())
            .unwrap_or_default();
        let selected_model = ModelRef {
            provider,
            model: model_choice.model.clone(),
        };

        let mut seen_runs = BTreeSet::new();
        let mut colliding_runs = Vec::new();
        for conflict in &vm.conflicts {
            for run_id in &conflict.colliding_runs {
                if seen_runs.insert(run_id.clone()) {
                    let title = run_title_for(&vm.runs, run_id);
                    let run_revision = digest((
                        &project,
                        snapshot_revision,
                        run_id.0.as_ref(),
                        &title,
                    ));
                    colliding_runs.push(CollidingRun {
                        id: run_id.0.to_string(),
                        title,
                        revision: run_revision,
                    });
                }
            }
        }

        let conflicts: Vec<ConflictItem> = vm
            .conflicts
            .iter()
            .map(|conflict| {
                let resolution_state = match conflict.resolution_state {
                    ConflictResolutionState::Unresolved => {
                        ResolutionState::Unresolved
                    }
                    ConflictResolutionState::ReadyToApply => {
                        ResolutionState::ReadyToApply
                    }
                    ConflictResolutionState::MarkerlessNeedsChoice => {
                        ResolutionState::MarkerlessNeedsChoice
                    }
                };
                let item_runs: Vec<String> = conflict
                    .colliding_runs
                    .iter()
                    .map(|id| run_title_for(&vm.runs, id))
                    .collect();
                let (added, removed, diff_preview, diff_digest) =
                    if let Some(diff) = &conflict.diff {
                        let unified = diff.unified();
                        let preview = bounded_diff_preview(&unified);
                        let diff_hash = digest((
                            diff.added,
                            diff.removed,
                            diff.binary,
                            &unified,
                        ));
                        (diff.added, diff.removed, preview, diff_hash)
                    } else {
                        (0, 0, None, String::new())
                    };
                let item_revision = digest((
                    &project,
                    snapshot_revision,
                    &conflict.repo,
                    &conflict.path,
                    resolution_state,
                    &item_runs,
                    &diff_digest,
                    can_open_editor,
                ));
                ConflictItem {
                    repo: conflict.repo.clone(),
                    path: conflict.path.clone(),
                    revision: item_revision,
                    colliding_runs: item_runs,
                    resolution_state,
                    added,
                    removed,
                    diff_preview,
                    can_open_editor,
                }
            })
            .collect();

        let conflict_revs: Vec<(&str, &str, &str)> = conflicts
            .iter()
            .map(|item| {
                (
                    item.repo.as_str(),
                    item.path.as_str(),
                    item.revision.as_str(),
                )
            })
            .collect();
        let controls_revision = digest((
            &project,
            snapshot_revision,
            vm.resolving_with_agent,
            &model_choice,
            &selected_model,
            &conflict_revs,
        ));

        let local_error = vm
            .last_notice
            .as_deref()
            .filter(|notice| !notice.is_empty())
            .map(|notice| display(notice, 320));

        let run_revs: Vec<(&str, &str)> = colliding_runs
            .iter()
            .map(|run| (run.id.as_str(), run.revision.as_str()))
            .collect();
        let revision =
            digest((&controls_revision, &run_revs, multi_repo, &local_error));

        Some(Self {
            view: View {
                revision,
                controls_revision,
                project,
                multi_repo,
                resolving_with_agent: vm.resolving_with_agent,
                selected_model,
                colliding_runs,
                conflicts,
                local_error,
            },
            model_choice,
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::ExcludeRun { run } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ToggleExclude {
                        run: RunId(run.clone().into()),
                    },
                );
            }
            Action::ApplyManualResolution { repo, path, choice } => {
                let mapped = match choice {
                    ManualChoice::WorkingCopy => {
                        ManualConflictChoice::WorkingCopy
                    }
                    ManualChoice::KeepPresent => {
                        ManualConflictChoice::KeepPresent
                    }
                    ManualChoice::Delete => ManualConflictChoice::Delete,
                };
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ApplyManualResolution {
                        repo: repo.clone(),
                        path: path.clone(),
                        choice: mapped,
                    },
                );
            }
            Action::ResolveWithAgent { .. } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickResolveWithAgent {
                        model: self.model_choice,
                    },
                );
            }
            Action::OpenInEditor { repo, path } => {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickOpenInEditor {
                        file: Some((repo.clone(), path.clone())),
                    },
                );
            }
        }
    }
}

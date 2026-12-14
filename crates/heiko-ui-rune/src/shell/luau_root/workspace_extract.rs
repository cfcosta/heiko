//! Bounded host projection and correlated dispatch for Workspace `Start new run`
//! (#352).

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::workspace_extract::{
    Action,
    Binding,
    ExtractPhase,
    ModelRef,
    View,
};
use heiko_ui_state::{
    project_workspace::{ProjectWorkspaceIntent, WorkspaceExtractOutcome},
    route::Route,
};

use super::{
    canonical_digest as digest,
    display_capped as display,
    plugin_helpers::{CapturedWorkspace, capture_workspace_vm, map_model_ref},
};
use crate::{RuneShellState, state::resolve_workspace_project_id};

/// Tracks the latest native extraction request ID issued per project so
/// `Created` handoffs and `OpenCreatedRun` remain correlated to the active
/// attempt even after `pending_extract` clears.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Tracker {
    requests: BTreeMap<String, String>,
}

impl Tracker {
    pub(super) fn record(&mut self, project: &str, request_id: &str) {
        self.requests
            .insert(project.to_owned(), request_id.to_owned());
    }

    pub(super) fn request_for(&self, project: &str) -> Option<&str> {
        self.requests.get(project).map(String::as_str)
    }

    pub(super) fn matches(
        &self,
        project: &str,
        request_id: Option<&str>,
    ) -> bool {
        match self.request_for(project) {
            Some(expected) => request_id == Some(expected),
            None => request_id.is_none(),
        }
    }
}

#[derive(PartialEq)]
pub(super) struct WorkspaceExtract {
    pub(super) view: View,
}

impl WorkspaceExtract {
    pub(super) fn capture(
        state: &RuneShellState,
        tracker: &Tracker,
    ) -> Option<Self> {
        let CapturedWorkspace {
            vm,
            project,
            snapshot_revision,
            ..
        } = capture_workspace_vm(state, None)?;
        let pending_extract = state.with_workspace(|ws| {
            resolve_workspace_project_id(ws)
                .and_then(|id| ws.project_workspace_view(&id))
                .and_then(|view| view.pending_extract.clone())
        });
        let choice = state.active_model_choice();
        let model = (!choice.model.is_empty()).then(|| {
            map_model_ref(&choice, |model, effort, speed| ModelRef {
                model,
                effort,
                speed,
            })
        });

        let (phase, request_id, created_run, created_title, file_count, error) =
            if let Some(pending) = pending_extract {
                (
                    ExtractPhase::Pending,
                    pending.request.or_else(|| {
                        tracker.request_for(&project).map(str::to_owned)
                    }),
                    None,
                    None,
                    pending.file_count,
                    None,
                )
            } else {
                match &vm.extract_outcome {
                    Some(WorkspaceExtractOutcome::Pending) => (
                        ExtractPhase::Pending,
                        tracker.request_for(&project).map(str::to_owned),
                        None,
                        None,
                        vm.dirty_file_count,
                        None,
                    ),
                    Some(WorkspaceExtractOutcome::Created {
                        run,
                        title,
                        file_count,
                    }) => (
                        ExtractPhase::Created,
                        tracker.request_for(&project).map(str::to_owned),
                        Some(run.0.to_string()),
                        Some(display(title, 180)),
                        *file_count,
                        None,
                    ),
                    Some(WorkspaceExtractOutcome::Failed { message }) => (
                        ExtractPhase::Failed,
                        tracker.request_for(&project).map(str::to_owned),
                        None,
                        None,
                        vm.dirty_file_count,
                        Some(display(message, 240)),
                    ),
                    None => (
                        ExtractPhase::Idle,
                        None,
                        None,
                        None,
                        vm.dirty_file_count,
                        None,
                    ),
                }
            };

        let can_start = vm.can_start_new_run
            && phase != ExtractPhase::Pending
            && !project.is_empty();

        let revision = digest((
            &project,
            snapshot_revision,
            can_start,
            phase,
            &model,
            &request_id,
            &created_run,
            &created_title,
            file_count,
            &error,
        ));

        Some(Self {
            view: View {
                project,
                snapshot_revision,
                revision,
                can_start,
                phase,
                model,
                request_id,
                created_run,
                created_title,
                file_count,
                error,
            },
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(
        self,
        state: &mut RuneShellState,
        binding: &Binding,
        tracker: &mut Tracker,
    ) {
        let Some(live) = Self::capture(state, tracker) else {
            return;
        };
        if !live.admits(binding) {
            return;
        }

        match &binding.action {
            Action::Start {
                project,
                snapshot_revision,
            } => {
                let valid = state.with_workspace(|ws| {
                    let Some(proj_id) = resolve_workspace_project_id(ws) else {
                        return false;
                    };
                    if proj_id.0 != *project {
                        return false;
                    }
                    let rev_matches =
                        ws.project_workspace(&proj_id).is_some_and(|snap| {
                            snap.revision == *snapshot_revision
                        });
                    let not_pending = ws
                        .project_workspace_view(&proj_id)
                        .is_none_or(|view| view.pending_extract.is_none());
                    rev_matches && not_pending
                });
                if !valid {
                    return;
                }
                let model = state.active_model_choice();
                let request_id = uuid::Uuid::new_v4().to_string();
                tracker.record(project, &request_id);
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickStartNewRun {
                        model,
                        request: Some(request_id),
                    },
                );
            }
            Action::OpenCreatedRun {
                project,
                run,
                request_id,
            } => {
                if !tracker.matches(project, request_id.as_deref()) {
                    return;
                }
                let matches_live = state.with_workspace(|ws| {
                    let Some(proj_id) = resolve_workspace_project_id(ws) else {
                        return false;
                    };
                    if proj_id.0 != *project {
                        return false;
                    }
                    ws.project_workspace_view(&proj_id).is_some_and(|view| {
                        matches!(
                            &view.extract_outcome,
                            Some(WorkspaceExtractOutcome::Created {
                                run: created,
                                ..
                            }) if created.0.as_ref() == run.as_str()
                        )
                    })
                });
                if !matches_live {
                    return;
                }
                state.navigate_workspace(Route::Run(RunId(run.clone().into())));
            }
        }
    }
}

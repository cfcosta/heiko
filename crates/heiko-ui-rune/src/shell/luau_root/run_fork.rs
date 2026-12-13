//! Turn checkpoints and fork failure recovery projection for the active run.

use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_ui_client::run_fork::{
    Action,
    Binding,
    FailedForkBanner,
    TurnCheckpoint,
    View,
};
use heiko_ui_state::{
    client_workspace::SelectedRun,
    route::Route,
    view::Item,
    workspace::headless::HeadlessWorkspace,
};

use super::{
    canonical_digest as digest,
    display_capped as capped,
    transcript_page::logical_item_id,
};
use crate::{RuneShellState, ShellAction};

const MAX_TEXT_BYTES: usize = 4096;

#[derive(PartialEq)]
pub(super) struct RunFork {
    pub(super) view: View,
    pub(super) run_id: RunId,
}

impl RunFork {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        selected: &SelectedRun<'_>,
    ) -> Option<Self> {
        let Route::Run(_) = workspace.route() else {
            return None;
        };
        let run = selected.run()?;
        let project = workspace.active_project_id();
        let project_id = project.as_ref().map(|id| id.as_str());

        let status_label = state
            .fork_action_status(run.id.0.as_ref())
            .map(str::to_owned);
        let (pending_request, failure) =
            match state.forks.get(run.id.0.as_ref()) {
                Some(intent) if intent.error.is_none() => {
                    (Some(intent.request.clone()), None)
                }
                Some(intent) => {
                    let error = intent.error.as_deref().unwrap_or_default();
                    (
                        None,
                        Some(FailedForkBanner {
                            request: intent.request.clone(),
                            turn: intent.turn,
                            error: capped(error, MAX_TEXT_BYTES),
                            prompt: capped(&intent.prompt, MAX_TEXT_BYTES),
                            can_edit: !intent.prompt.is_empty()
                                || !intent.images.is_empty(),
                        }),
                    )
                }
                None => (None, None),
            };

        let can_fork = status_label.is_none()
            && pending_request.is_none()
            && failure.is_none();
        let label = status_label
            .clone()
            .unwrap_or_else(|| "Fork here".to_owned());

        let mut seen_ids = BTreeSet::new();
        let mut checkpoints = Vec::new();
        let mut checkpoint_positions = Vec::new();
        for (index, item) in run.items.iter().enumerate() {
            let Item::TurnEnd { turn } = item else {
                continue;
            };
            let base_id = logical_item_id(&run.id, item);
            let id = if seen_ids.insert(base_id.clone()) {
                base_id
            } else {
                let mut suffix = 1usize;
                loop {
                    let candidate = format!("{base_id}:dup{suffix}");
                    if seen_ids.insert(candidate.clone()) {
                        break candidate;
                    }
                    suffix += 1;
                }
            };
            checkpoint_positions.push((index, id.clone(), *turn));
            checkpoints.push(TurnCheckpoint {
                id,
                turn: *turn,
                can_fork,
                label: label.clone(),
            });
        }

        let revision = digest((
            project_id,
            run.id.0.as_ref(),
            &status_label,
            &pending_request,
            &checkpoints,
            &checkpoint_positions,
            &failure,
        ));

        Some(Self {
            view: View {
                run: run.id.0.to_string(),
                revision,
                status_label,
                pending_request,
                checkpoints,
                failure,
            },
            run_id: run.id.clone(),
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        if !self.admits(binding) {
            return;
        }
        match &binding.action {
            Action::ForkAt { turn, .. } => {
                state.apply(ShellAction::ForkActiveRunAt(*turn));
            }
            Action::Retry { request } => {
                if state.forks.get(self.run_id.0.as_ref()).is_some_and(
                    |intent| {
                        intent.request == *request && intent.error.is_some()
                    },
                ) {
                    state.retry_fork(self.run_id.0.as_ref());
                }
            }
            Action::EditDraft { request } => {
                if state.forks.get(self.run_id.0.as_ref()).is_some_and(
                    |intent| {
                        intent.request == *request && intent.error.is_some()
                    },
                ) {
                    state.edit_fork(self.run_id.0.as_ref());
                }
            }
            Action::Dismiss { request } => {
                if state.forks.get(self.run_id.0.as_ref()).is_some_and(
                    |intent| {
                        intent.request == *request && intent.error.is_some()
                    },
                ) {
                    state.dismiss_fork(self.run_id.0.as_ref());
                }
            }
        }
    }
}

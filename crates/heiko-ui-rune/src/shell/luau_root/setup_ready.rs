//! Routes first-task controls through the existing onboarding reducer.

use heiko_ui_client::{
    plan::{VirtualViewport, virtual_window},
    setup_ready::{Action, Binding, CloneRow, CloneState, View},
};
use heiko_ui_state::{
    models::ModelChoice,
    route::Route,
    setup::{CloneState as NativeClone, SetupStep},
    workspace::headless::HeadlessWorkspace,
};

use super::{canonical_digest as digest, display_capped as capped};
use crate::RuneShellState;

pub(super) const LIST: &str = "setup-clones";
pub(super) const TASK: &str = "native/setup-first-task";

pub(super) struct Snapshot {
    retries: std::collections::BTreeMap<String, String>,
    view: View,
    clones: Vec<CloneRow>,
}

impl Snapshot {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        model: &ModelChoice,
    ) -> Option<Self> {
        if workspace.route() != &Route::Setup(SetupStep::Ready) {
            return None;
        }
        let prompt = state.setup_first_task.text();
        let into = workspace
            .adding_into()
            .unwrap_or_else(|| workspace.adding_to.clone());
        let mut retries = std::collections::BTreeMap::new();
        let mut seen = std::collections::BTreeSet::new();
        let clones = workspace
            .setup
            .clones
            .iter()
            .filter_map(|clone| {
                let id = digest((&into, state.setup_revision, &clone.name));
                if !seen.insert(id.clone()) {
                    return None;
                }
                let revision = digest((&id, &clone.id, &clone.state));
                let phase = match &clone.state {
                    NativeClone::Ready => CloneState::Ready,
                    NativeClone::Failed(message) => {
                        retries.insert(id.clone(), clone.name.clone());
                        CloneState::Failed {
                            message: capped(message, 180),
                        }
                    }
                    NativeClone::Cloning { share, detail } => {
                        CloneState::Progress {
                            percent: (share.clamp(0.0, 1.0) * 100.0).round()
                                as u8,
                            detail: capped(detail, 100),
                        }
                    }
                };
                Some(CloneRow {
                    id,
                    revision,
                    name: capped(&clone.name, 128),
                    state: phase,
                })
            })
            .collect::<Vec<_>>();
        let clone_revision =
            digest(clones.iter().map(|clone| &clone.id).collect::<Vec<_>>());
        let waiting = workspace.first_run_wait().map(|wait| {
            capped(&crate::setup_controls::first_run_wait_text(wait), 220)
        });
        let model_label = if workspace.synced.catalog.models.access.signed_in
            && !model.model.is_empty()
        {
            capped(&model.model, 128)
        } else {
            "no model yet".into()
        };
        Some(Self {
            retries,
            view: View {
                revision: digest((state.setup_revision, &into, model, prompt)),
                count: clones.len(),
                clone_revision,
                start: 0,
                anchor_index: None,
                clones: Vec::new(),
                model: model_label,
                waiting,
                can_start: !prompt.trim().is_empty(),
            },
            clones,
        })
    }

    pub(super) fn view(&self, viewport: Option<&VirtualViewport>) -> View {
        let mut view = self.view.clone();
        let window = virtual_window(
            view.count,
            viewport,
            &view.clone_revision,
            |anchor| self.clones.iter().position(|row| row.id == anchor),
        );
        view.anchor_index = window.anchor_index;
        view.start = window.start;
        view.clones = self.clones[window.range].to_vec();
        view
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        if let Action::Retry { row } = &binding.action {
            return self.retries.contains_key(row)
                && self.clones.iter().any(|clone| {
                    &clone.id == row && clone.revision == binding.revision
                });
        }
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::Start {} => crate::setup_controls::submit_first_run(state),
            Action::Skip {} => {
                state.update_workspace(|ws| ((), ws.finish_setup()))
            }
            Action::Retry { row } => {
                if let Some(name) = self.retries.get(row) {
                    state.update_workspace(|ws| {
                        ((), ws.retry_clone(name).into_iter().collect())
                    });
                }
            }
        }
    }
}

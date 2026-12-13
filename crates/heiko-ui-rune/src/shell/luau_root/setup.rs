//! Onboarding navigation and the native provider contribution for the current step.

use heiko_ui_client::{
    route::{Route as ClientRoute, SetupStep as StepId},
    setup::{Action, Binding, Choice, View},
};
use heiko_ui_plugin::points::{SetupAt, SetupView};
use heiko_ui_state::{
    route::Route,
    setup::{SetupStep, Stage},
    workspace::headless::PluginSetupStep,
};
use rune::El;

use super::{
    ContentFrame,
    scoped_plugin::{Mounted, Scope},
};
use crate::{
    RuneShellState,
    plugins::plugin_setup_steps,
    setup_screen::{provider_name, scoped_provider_body},
};

pub(super) const SLOT: &str = "native/setup-provider";
pub(super) const FETCH_PREFIX: &str = "heiko-setup-child/";

#[derive(PartialEq)]
pub(super) struct Snapshot {
    scope: Scope,
    current: SetupStep,
    meta: Vec<PluginSetupStep>,
    provider: Option<SetupView>,
    pub view: View,
}

fn step_id(step: SetupStep) -> StepId {
    let ClientRoute::Setup { step } = ClientRoute::from(&Route::Setup(step))
    else {
        unreachable!("setup route conversion")
    };
    step
}

impl Snapshot {
    pub(super) fn capture(
        state: &RuneShellState,
        route: &Route,
        project: Option<&str>,
    ) -> Option<Self> {
        let Route::Setup(
            current @ (SetupStep::Welcome
            | SetupStep::Repos
            | SetupStep::Plugin { .. }),
        ) = *route
        else {
            return None;
        };
        let contributions = plugin_setup_steps(state);
        let meta = contributions
            .iter()
            .map(|(step, view)| PluginSetupStep {
                step: *step,
                title: view.title.clone(),
                at: view.at,
                disabled: view.disabled.is_some(),
            })
            .collect::<Vec<_>>();
        let stages = Stage::all(
            meta.iter()
                .map(|entry| (entry.step, entry.title.clone(), entry.at)),
        );
        let active = contributions
            .iter()
            .find(|(step, _)| *step == current)
            .map(|(_, view)| view);
        let providers = if active.is_some_and(|view| view.at == SetupAt::Model)
        {
            contributions
                .iter()
                .filter(|(_, view)| view.at == SetupAt::Model)
                .map(|(step, view)| Choice {
                    step: step_id(*step),
                    label: provider_name(view),
                    disabled: view.disabled.clone(),
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let provider = contributions.into_iter().find_map(|(step, view)| {
            (step == current && view.disabled.is_none()).then_some(view)
        });
        let skip = match (&current, &provider) {
            (SetupStep::Plugin { .. }, None) => Some("Continue"),
            (SetupStep::Plugin { .. }, Some(view)) if !view.required => {
                Some("Skip for now")
            }
            _ => None,
        };
        let cancel = state.with_workspace(|ws| {
            ws.setup_goal.map(|_| {
                if ws.project_add_clones.is_empty() {
                    "Cancel"
                } else {
                    "Back to app"
                }
            })
        });
        Some(Self {
            scope: Scope::new(state, route.clone(), project)
                .for_setup(state.setup_revision),
            current,
            meta,
            view: View {
                current: step_id(current),
                revision: state.setup_revision.to_string(),
                active_stage: current.stage(&stages).map(|index| index + 1),
                stages: stages.into_iter().map(|stage| stage.name).collect(),
                providers,
                cancel: cancel.map(str::to_owned),
                skip: skip.map(str::to_owned),
                slot: provider.as_ref().map(|_| SLOT.to_owned()),
            },
            provider,
        })
    }

    pub(super) fn capture_current(state: &RuneShellState) -> Option<Self> {
        let (route, project) = state
            .with_workspace(|ws| (ws.route().clone(), ws.active_project_id()));
        Self::capture(
            state,
            &route,
            project.as_ref().map(|project| project.as_str()),
        )
    }

    pub(super) fn has_provider(&self) -> bool {
        self.provider.is_some()
    }

    pub(super) fn mount(
        &self,
        state: &RuneShellState,
        installation: u64,
    ) -> Option<Mounted> {
        let SetupStep::Plugin { plugin, .. } = self.current else {
            return None;
        };
        self.provider.as_ref()?;
        Mounted::new(
            state,
            self.scope.clone(),
            plugin,
            installation,
            FETCH_PREFIX,
        )
    }

    pub(super) fn matches(&self, mounted: &Mounted) -> bool {
        self.has_provider()
            && matches!(self.current, SetupStep::Plugin { plugin, .. } if mounted.matches(&self.scope, plugin))
    }

    pub(super) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: &Mounted,
    ) -> Option<El> {
        let SetupStep::Plugin { plugin, step } = self.current else {
            return None;
        };
        Some(scoped_provider_body(
            state,
            plugin,
            step,
            self.provider.as_ref()?,
            frame,
            mounted.tree_scope(),
        ))
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        state.update_workspace(|ws| {
            let events = match &binding.action {
                Action::Start {} => ws.start_setup_steps(&self.meta),
                Action::Select { step } => self
                    .meta
                    .iter()
                    .find(|entry| step_id(entry.step) == *step)
                    .map_or_else(Vec::new, |entry| {
                        ws.select_setup_step(entry.step, &self.meta)
                    }),
                Action::Skip {} => match self.current {
                    SetupStep::Plugin { plugin, .. } => {
                        ws.skip_plugin_setup_step(plugin, &self.meta)
                    }
                    _ => Vec::new(),
                },
                Action::Cancel {} => ws.leave_setup(),
            };
            ((), events)
        });
    }
}

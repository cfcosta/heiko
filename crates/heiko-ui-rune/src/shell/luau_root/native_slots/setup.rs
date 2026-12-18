//! Onboarding native provider contribution slot for the current setup step.

use heiko_ui_plugin::points::SetupView;
use heiko_ui_state::{route::Route, setup::SetupStep};
use rune::El;

use crate::{
    RuneShellState,
    plugins::plugin_setup_steps,
    setup_controls::scoped_provider_body,
    shell::{
        ContentFrame,
        luau_root::{
            plugin_helpers::ScopedSlotSpec,
            scoped_plugin::{Mounted, Scope},
        },
    },
};

pub(crate) const SLOT: &str = "native/setup-provider";
pub(crate) const FETCH_PREFIX: &str = "heiko-setup-child/";

#[derive(PartialEq)]
pub(crate) struct SetupProviderSlot {
    scope: Scope,
    current: SetupStep,
    provider: SetupView,
}

impl SetupProviderSlot {
    pub(crate) fn capture(
        state: &RuneShellState,
        route: &Route,
        project: Option<&str>,
    ) -> Option<Self> {
        let Route::Setup(current) = *route else {
            return None;
        };
        let provider = plugin_setup_steps(state).into_iter().find_map(
            |(step, view)| {
                (step == current && view.disabled.is_none()).then_some(view)
            },
        )?;
        Some(Self {
            scope: Scope::new(state, route.clone(), project)
                .for_setup(state.setup_revision),
            current,
            provider,
        })
    }

    pub(crate) fn mount_spec(&self) -> Option<ScopedSlotSpec<'_>> {
        let SetupStep::Plugin { plugin, .. } = self.current else {
            return None;
        };
        Some(ScopedSlotSpec {
            scope: &self.scope,
            provider: plugin,
            fetch_prefix: FETCH_PREFIX,
        })
    }

    pub(crate) fn draw(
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
            &self.provider,
            frame,
            mounted.tree_scope(),
        ))
    }
}

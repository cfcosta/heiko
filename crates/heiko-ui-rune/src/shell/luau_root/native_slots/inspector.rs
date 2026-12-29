// Run inspector scoped plugin panels (`points::INSPECTOR` and `points::PANE`).

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::state::run::InspectorTabView;
use heiko_ui_kit_rune::theme::sp;
use heiko_ui_plugin::tree::Node;
use heiko_ui_state::{plugins::Origin, route::Route, view::RunView};
use rune::{El, ScrollSpec, col};

use crate::{
    RuneShellState,
    shell::luau_root::{
        ContentFrame,
        plugin_helpers::{ScopedSlotSpec, draw_scoped_plugin_node},
        scoped_plugin,
    },
};

pub(crate) const DRAWER: &str = "inspector-drawer";
pub(crate) const PANEL_SLOT: &str = "native/inspector-panel";
pub(crate) const FETCH_PREFIX: &str = "heiko-inspector-panel/";

/// Only the selected tab of an open inspector gets a native mount.
#[derive(PartialEq)]
pub(crate) struct Inspector {
    is_pane: bool,
    run_id: RunId,
    scope: scoped_plugin::Scope,
    id: String,
    owner: &'static str,
    body: Node,
}

impl Inspector {
    pub(crate) fn new(
        state: &RuneShellState,
        run: &RunView,
        is_pane: bool,
        tab: &InspectorTabView,
        body: Node,
    ) -> Self {
        Self {
            is_pane,
            run_id: run.id.clone(),
            scope: scoped_plugin::Scope::new(
                state,
                Route::Run(run.id.clone()),
                run.owner,
            ),
            id: tab.id.clone(),
            owner: tab.owner,
            body,
        }
    }

    pub(crate) fn active_panel_spec(
        &self,
        drawer_open: bool,
    ) -> Option<(&str, ScopedSlotSpec<'_>)> {
        if !self.is_pane && !drawer_open {
            return None;
        }
        Some((
            self.id.as_str(),
            ScopedSlotSpec {
                scope: &self.scope,
                provider: self.owner,
                fetch_prefix: FETCH_PREFIX,
            },
        ))
    }

    pub(crate) fn draw_panel(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: &scoped_plugin::Mounted,
    ) -> Option<El> {
        let width = if frame.layout.allows_inspector() {
            (heiko_ui_kit_rune::theme::size::PROPS - sp(4.0)).max(160.0)
        } else {
            (frame.viewport.0 * 0.88).clamp(220.0, 320.0)
        };
        let body = draw_scoped_plugin_node(
            state,
            Origin {
                run: Some(self.run_id.clone()),
                params: Default::default(),
            },
            self.owner,
            &format!("{}{}", mounted.key(), self.id),
            &self.body,
            width,
            mounted,
        );
        Some(
            col()
                .key(format!("inspector-panel-body-{}", self.id))
                .w_full()
                .h_full()
                .min_w(0.0)
                .min_h(0.0)
                .grow(1.0)
                .px(sp(3.0))
                .py(sp(2.0))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
    }
}

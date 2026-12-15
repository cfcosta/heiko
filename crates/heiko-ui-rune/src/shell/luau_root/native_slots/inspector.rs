// Run inspector scoped plugin panels (`points::INSPECTOR` and `points::PANE`).
use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_kit_rune::theme::sp;
use heiko_ui_plugin::{
    points::{self, AtRun},
    tree::Node,
};
use heiko_ui_state::route::Route;
use rune::{El, ScrollSpec, col};

use crate::{
    RuneShellState,
    shell::luau_root::{
        ContentFrame,
        plugin_helpers::draw_scoped_plugin_node,
        scoped_plugin,
    },
};

pub(crate) const DRAWER: &str = "inspector-drawer";
pub(crate) const PANEL_SLOT: &str = "native/inspector-panel";
pub(crate) const FETCH_PREFIX: &str = "heiko-inspector-panel/";

const MAX_PANELS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    Pane,
    Drawer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) placement: Placement,
    pub(crate) open: bool,
    pub(crate) has_panel_body: bool,
}

#[derive(PartialEq)]
struct SelectedPanel {
    id: String,
    owner: &'static str,
    body: Node,
}

#[derive(PartialEq)]
pub(crate) struct Inspector {
    pub(crate) view: View,
    run_id: RunId,
    scope: scoped_plugin::Scope,
    selected_panel: Option<SelectedPanel>,
}

impl Inspector {
    /// Captures the active plugin panel for the run inspector. Hidden sections
    /// (closed inspector or unselected plugin panels) are omitted so they are
    /// neither mounted nor fetched.
    pub(crate) fn capture(
        state: &RuneShellState,
        allows_inspector: bool,
        drawer_open: bool,
        selected_section: Option<&str>,
    ) -> Option<Self> {
        let (route, project, live_run) = state.with_workspace(|workspace| {
            let Route::Run(_) = workspace.route() else {
                return None;
            };
            let live_run = workspace.selected_client_run().run()?.clone();
            Some((
                workspace.route().clone(),
                workspace.active_project_id().map(|id| id.0),
                live_run,
            ))
        })?;
        let placement = if allows_inspector {
            Placement::Pane
        } else {
            Placement::Drawer
        };
        let open = if allows_inspector {
            state.inspector_open
        } else {
            drawer_open
        };
        let scope = scoped_plugin::Scope::new(state, route, project.as_deref());

        let mut selected_panel = None;
        if open && let Some(selected) = selected_section {
            let at_run = AtRun {
                run: live_run.info(),
            };
            let mut seen = 0usize;
            let mut counts: BTreeMap<(&'static str, &'static str), usize> =
                BTreeMap::new();
            let mut check_candidate =
                |prefix: &'static str, owner: &'static str, body: Node| {
                    if seen >= MAX_PANELS {
                        return;
                    }
                    seen += 1;
                    let occ = counts.entry((prefix, owner)).or_insert(0);
                    let id = if *occ == 0 {
                        format!("{prefix}:{owner}")
                    } else {
                        format!("{prefix}:{owner}:{}", *occ)
                    };
                    *occ += 1;
                    if id == selected {
                        selected_panel =
                            Some(SelectedPanel { id, owner, body });
                    }
                };

            for (owner, node) in crate::plugins::contributions_by(
                state,
                points::INSPECTOR,
                &at_run,
            ) {
                check_candidate("inspector", owner, node);
            }

            for (owner, pane) in
                crate::plugins::contributions_by(state, points::PANE, &at_run)
            {
                check_candidate("pane", owner, pane.body);
            }
        }

        let view = View {
            placement,
            open,
            has_panel_body: selected_panel.is_some(),
        };
        Some(Self {
            view,
            run_id: live_run.id,
            scope,
            selected_panel,
        })
    }

    pub(crate) fn panel_mount_spec(
        &self,
    ) -> Option<(&str, &'static str, &scoped_plugin::Scope)> {
        self.selected_panel
            .as_ref()
            .map(|panel| (panel.id.as_str(), panel.owner, &self.scope))
    }

    pub(crate) fn draw_panel(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: &scoped_plugin::Mounted,
    ) -> Option<El> {
        let panel = self.selected_panel.as_ref()?;
        let width = if frame.layout.allows_inspector() {
            (heiko_ui_kit_rune::theme::size::PROPS - sp(4.0)).max(160.0)
        } else {
            (frame.viewport.0 * 0.88).clamp(220.0, 320.0)
        };
        let body = draw_scoped_plugin_node(
            state,
            Some(self.run_id.clone()),
            Default::default(),
            panel.owner,
            &format!("{}{}", mounted.key(), panel.id),
            &panel.body,
            width,
            frame,
            mounted,
            "This panel could not be displayed.",
        );
        Some(
            col()
                .key(format!("inspector-panel-body-{}", panel.id))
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

// Native plugin-row slot backing the Inbox list.
use std::collections::BTreeSet;

use heiko_ui_client::plan::VirtualViewport;
use heiko_ui_plugin::points::InboxItem as PluginItem;
use heiko_ui_state::route::Route;

use crate::RuneShellState;

pub(crate) const PLUGIN_ROWS: &str = "native/inbox-plugin-rows";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) has_plugin_rows: bool,
    has_run_rows: bool,
}

#[derive(PartialEq)]
pub(crate) struct Page {
    pub(crate) view: View,
    project: String,
    compact: bool,
    plugin_rows: Vec<(&'static str, PluginItem)>,
}

impl Page {
    pub(crate) fn capture<'a>(
        state: &RuneShellState,
        compact: bool,
        _viewport: impl FnOnce(&str) -> Option<&'a VirtualViewport>,
    ) -> Option<Self> {
        let (done, project) = state.with_workspace(|workspace| {
            let Route::Inbox { done, .. } = workspace.route() else {
                return None;
            };
            Some((*done, workspace.active_project_id()))
        })?;
        let project = project.map(|id| id.0).unwrap_or_default();
        let plugin_rows = if done {
            Vec::new()
        } else {
            let plugins = state.plugin_inbox_items();
            let mut seen_plugin_ids = BTreeSet::new();
            let mut ambiguous = BTreeSet::new();
            for (owner, item) in &plugins {
                if !seen_plugin_ids.insert((*owner, item.id.as_str())) {
                    ambiguous.insert((*owner, item.id.as_str()));
                }
            }
            plugins
                .iter()
                .filter(|(owner, item)| {
                    *owner != "heiko-direnv"
                        && !ambiguous.contains(&(*owner, item.id.as_str()))
                })
                .cloned()
                .collect()
        };
        let has_run_rows = !done
            && state.with_workspace(|ws| {
                ws.synced.runs.iter().any(|run| ws.run_in_inbox(run))
            });
        Some(Self {
            view: View {
                has_plugin_rows: !plugin_rows.is_empty(),
                has_run_rows,
            },
            project,
            compact,
            plugin_rows,
        })
    }

    pub(crate) fn draw_plugins(
        &self,
        installation: u64,
        theme: &heiko_ui_kit_rune::theme::Theme,
    ) -> rune::El {
        let mut group = rune::col()
            .key("inbox-plugin-rows")
            .w_full()
            .min_h(0.0)
            .scroll(Default::default())
            .children(self.plugin_rows.iter().map(|(owner, item)| {
                crate::inbox_controls::inbox_plugin_row(
                    owner,
                    item,
                    &self.project,
                    Some(installation),
                    theme,
                )
            }));
        if self.view.has_run_rows {
            group = group.max_h(if self.compact { 192.0 } else { 260.0 });
        } else {
            group = group.grow(1.0);
        }
        group
    }
}

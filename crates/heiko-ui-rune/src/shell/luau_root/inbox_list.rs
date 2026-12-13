//! Inbox rows retain the project's run or plugin identity without exposing previews.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{
    inbox_list::{Action, Binding, Row, View},
    plan::{VirtualViewport, virtual_range},
};
use heiko_ui_plugin::points::InboxItem as PluginItem;
use heiko_ui_state::route::Route;

use crate::{RuneShellState, ShellAction, ShellRoute};

pub(super) const WAITING: &str = "inbox-waiting";
pub(super) const DONE: &str = "inbox-done";
pub(super) const PLUGIN_ROWS: &str = "native/inbox-plugin-rows";

#[derive(PartialEq)]
pub(super) struct Page {
    pub(super) view: View,
    project: String,
    compact: bool,
    run_rows: BTreeMap<String, Target>,
    plugin_rows: Vec<(&'static str, PluginItem)>,
}

#[derive(PartialEq)]
struct Target {
    item: String,
    run: Option<String>,
}

impl Page {
    pub(super) fn capture<'a>(
        state: &RuneShellState,
        compact: bool,
        viewport: impl FnOnce(&str) -> Option<&'a VirtualViewport>,
    ) -> Option<Self> {
        let (done, item, project, loaded) =
            state.with_workspace(|workspace| {
                let Route::Inbox { done, item } = workspace.route() else {
                    return None;
                };
                Some((
                    *done,
                    item.clone(),
                    workspace.active_project_id(),
                    workspace.inbox_history_available(),
                ))
            })?;
        let project = project.map(|id| id.0).unwrap_or_default();
        let mut seen_plugin_ids = BTreeSet::new();
        let mut ambiguous = BTreeSet::new();
        let plugins = state.plugin_inbox_items();
        for (owner, item) in &plugins {
            if !seen_plugin_ids.insert((*owner, item.id.as_str())) {
                ambiguous.insert((*owner, item.id.as_str()));
            }
        }
        let resolved = state.done_inbox_entries_with(&plugins);
        let wait = state.waiting_inbox_items();
        let plugins = plugins
            .iter()
            .filter(|(owner, item)| {
                !ambiguous.contains(&(*owner, item.id.as_str()))
            })
            .collect::<Vec<_>>();
        let showing = if done { DONE } else { WAITING };
        let viewport = viewport(showing);
        let selected = if compact && item.is_none() {
            None
        } else if done {
            match item.as_ref() {
                Some(id) => resolved.iter().find(|entry| &entry.id == id),
                None => resolved.first(),
            }
            .map(|entry| entry.id.as_str())
        } else {
            match item.as_ref() {
                Some(id) => wait
                    .iter()
                    .find(|entry| &entry.id == id || &entry.run_id == id)
                    .copied(),
                None => wait.first().copied(),
            }
            .map(|entry| entry.id.as_str())
        };
        let controls_revision = digest((&project, done, compact));
        let run_ids = if done {
            resolved
                .iter()
                .map(|entry| digest((&project, done, &entry.id, &entry.run_id)))
                .collect::<Vec<_>>()
        } else {
            wait.iter()
                .map(|entry| digest((&project, done, &entry.id, &entry.run_id)))
                .collect::<Vec<_>>()
        };
        let revision = digest((&controls_revision, &run_ids));
        let count = run_ids.len();
        let anchor_index = viewport
            .filter(|viewport| viewport.revision != revision)
            .and_then(|viewport| viewport.anchor.as_ref())
            .and_then(|anchor| run_ids.iter().position(|id| id == &anchor.0));
        let range = virtual_range(count, viewport, anchor_index);
        let start = range.start;
        let mut run_rows = BTreeMap::new();
        let rows = range
            .map(|index| {
                let key = &run_ids[index];
                let (item, run, title, caption) = if done {
                    let entry = &resolved[index];
                    let caption = if entry.resolution.is_empty() {
                        &entry.summary
                    } else {
                        &entry.resolution
                    };
                    (&entry.id, entry.run_id.as_ref(), &entry.title, caption)
                } else {
                    let entry = wait[index];
                    (
                        &entry.id,
                        Some(&entry.run_id),
                        &entry.title,
                        &entry.summary,
                    )
                };
                run_rows.insert(
                    key.clone(),
                    Target {
                        item: item.clone(),
                        run: run.cloned(),
                    },
                );
                Row {
                    id: key.clone(),
                    revision: digest((&controls_revision, key)),
                    title: display(title, 156),
                    caption: display(caption, 190),
                    selected: selected == Some(item.as_str()),
                    selectable: !compact || run.is_some(),
                }
            })
            .collect();
        let plugin_rows = if done {
            Vec::new()
        } else {
            plugins.iter().map(|entry| (*entry).clone()).collect()
        };
        Some(Self {
            view: View {
                revision,
                controls_revision,
                waiting: wait.len() + plugins.len(),
                done: resolved.len(),
                showing_done: done,
                loaded,
                preview: selected.is_some(),
                has_plugin_rows: !plugin_rows.is_empty(),
                count,
                start,
                anchor_index,
                rows,
            },
            project,
            compact,
            run_rows,
            plugin_rows,
        })
    }

    pub(super) fn draw_plugins(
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
                crate::screens::inbox_plugin_row(
                    owner,
                    item,
                    &self.project,
                    Some(installation),
                    theme,
                )
            }));
        if self.view.count > 0 {
            group = group.max_h(if self.compact { 192.0 } else { 260.0 });
        } else {
            group = group.grow(1.0);
        }
        group
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.bind(binding.action.clone()).as_ref() == Some(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::Tab { done } => {
                state.apply(ShellAction::SetInboxDone(*done))
            }
            Action::NewRun {} => {
                state.apply(ShellAction::Navigate(ShellRoute::NewRun))
            }
            Action::Preview { row } => {
                if let Some(target) = self.run_rows.get(row) {
                    state.apply(ShellAction::SelectInboxItem(
                        target.item.clone(),
                    ));
                }
            }
            Action::Select { row } => {
                if let Some(target) = self.run_rows.get(row) {
                    if self.compact {
                        if let Some(run) = &target.run {
                            state.apply(ShellAction::Navigate(
                                ShellRoute::Run(run.clone()),
                            ));
                        }
                    } else {
                        state.apply(ShellAction::SelectInboxItem(
                            target.item.clone(),
                        ));
                    }
                }
            }
        }
    }
}

fn digest(value: impl serde::Serialize) -> String {
    heiko_crdt::canonical::hex_encode(
        &heiko_crdt::canonical::hash_value(
            &serde_json::to_value(value).expect("inbox row"),
        )
        .expect("inbox digest"),
    )
}

fn display(text: &str, limit: usize) -> String {
    let mut text: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect();
    text.truncate(text.floor_char_boundary(limit));
    text
}

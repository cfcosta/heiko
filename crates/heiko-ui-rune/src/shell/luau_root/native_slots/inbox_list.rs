#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Bounded Inbox summaries and selection bindings for one project and tab.

    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub revision: String,
        pub controls_revision: String,
        pub waiting: usize,
        pub done: usize,
        pub showing_done: bool,
        pub loaded: bool,
        pub preview: bool,
        pub has_plugin_rows: bool,
        pub count: usize,
        pub start: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub anchor_index: Option<usize>,
        pub rows: Vec<Row>,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Row {
        pub id: String,
        pub revision: String,
        pub title: String,
        pub caption: String,
        pub selected: bool,
        pub selectable: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub mark: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub timestamp: Option<String>,
    }
}
// Inbox rows retain the project's run or plugin identity without exposing previews.
use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::plan::{VirtualViewport, virtual_window};
use heiko_ui_plugin::points::InboxItem as PluginItem;
use heiko_ui_state::{
    attention::Attention,
    route::Route,
    workspace::headless::run_attention,
};
pub(crate) use types::*;

use crate::{
    RuneShellState,
    ShellAction,
    ShellRoute,
    shell::luau_root::{canonical_digest as digest, display_capped as display},
    state::RunStatus,
};

pub(crate) const WAITING: &str = "inbox-waiting";
pub(crate) const DONE: &str = "inbox-done";
pub(crate) const PLUGIN_ROWS: &str = "native/inbox-plugin-rows";

#[derive(PartialEq)]
pub(crate) struct Page {
    pub(crate) view: View,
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
    pub(crate) fn capture<'a>(
        state: &RuneShellState,
        compact: bool,
        viewport: impl FnOnce(&str) -> Option<&'a VirtualViewport>,
    ) -> Option<Self> {
        let (done, item, project, loaded, run_meta) =
            state.with_workspace(|workspace| {
                let Route::Inbox { done, item } = workspace.route() else {
                    return None;
                };
                let run_meta: BTreeMap<
                    String,
                    (Option<String>, Option<&'static str>),
                > = workspace
                    .synced
                    .runs
                    .iter()
                    .map(|run| {
                        let started = run.started.trim();
                        let timestamp =
                            (!started.is_empty()).then(|| display(started, 32));
                        let mark = match run_attention(run) {
                            Attention::Asks { .. } => Some("ask"),
                            Attention::ReadyToLand { .. }
                            | Attention::Queued(_)
                            | Attention::Landed => Some("landed"),
                            Attention::WouldConflict { .. }
                            | Attention::ConflictsOnMain { .. }
                            | Attention::Failed => Some("failed"),
                            Attention::Working { .. } => Some("running"),
                            Attention::Interrupted
                            | Attention::Dropped
                            | Attention::Idle => None,
                        };
                        (run.id.0.to_string(), (timestamp, mark))
                    })
                    .collect();
                Some((
                    *done,
                    item.clone(),
                    workspace.active_project_id(),
                    workspace.inbox_history_available(),
                    run_meta,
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
                *owner != "heiko-direnv"
                    && !ambiguous.contains(&(*owner, item.id.as_str()))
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
        let window = virtual_window(count, viewport, &revision, |anchor| {
            run_ids.iter().position(|id| id == anchor)
        });
        let start = window.start;
        let anchor_index = window.anchor_index;
        let mut run_rows = BTreeMap::new();
        let rows = window
            .range
            .map(|index| {
                let key = &run_ids[index];
                let (item, run, title, caption, mark, timestamp) = if done {
                    let entry = &resolved[index];
                    let caption = if entry.resolution.is_empty() {
                        &entry.summary
                    } else {
                        &entry.resolution
                    };
                    let timestamp = entry.run_id.as_deref().and_then(|id| {
                        run_meta.get(id).and_then(|(ts, _)| ts.clone())
                    });
                    (
                        &entry.id,
                        entry.run_id.as_ref(),
                        &entry.title,
                        caption,
                        Some("done".to_owned()),
                        timestamp,
                    )
                } else {
                    let entry = wait[index];
                    let meta = run_meta.get(entry.run_id.as_str());
                    let mark = meta
                        .and_then(|(_, mark)| *mark)
                        .unwrap_or_else(|| run_status_mark(entry.status))
                        .to_owned();
                    let timestamp = meta.and_then(|(ts, _)| ts.clone());
                    (
                        &entry.id,
                        Some(&entry.run_id),
                        &entry.title,
                        &entry.summary,
                        Some(mark),
                        timestamp,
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
                    mark,
                    timestamp,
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
        if self.view.count > 0 {
            group = group.max_h(if self.compact { 192.0 } else { 260.0 });
        } else {
            group = group.grow(1.0);
        }
        group
    }
}

fn run_status_mark(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Running => "running",
        RunStatus::Waiting => "ask",
        RunStatus::Failed => "failed",
        RunStatus::Done => "landed",
        RunStatus::Stopped => "stopped",
    }
}

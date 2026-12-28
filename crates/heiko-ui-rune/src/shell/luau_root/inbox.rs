//! The body, editor and client commands share the same preview target.

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::state::nav::{
    InboxListRow,
    InboxListState,
    InboxPreviewAnswer,
    InboxPreviewState,
};
use heiko_ui_plugin::{
    OwnerId,
    points::{InboxAction, InboxItem, InboxOpen},
};
use heiko_ui_state::{plugins::Origin, route::Route};

use super::{
    ScreenScope,
    canonical_digest as digest,
    display_capped as display,
};
use crate::{
    RuneShellState,
    state::{ResolvedInboxItem, WaitingInboxRun, inbox_plugin_resolution_id},
};

#[derive(PartialEq)]
pub(super) struct InboxPreview {
    pub(super) scope: ScreenScope,
    pub(super) target: Target,
}

#[derive(PartialEq)]
pub(super) enum Target {
    Waiting {
        entry: WaitingInboxRun,
        reply: bool,
    },
    Done(ResolvedInboxItem),
    Plugin {
        provider: &'static str,
        item: Box<InboxItem>,
    },
}

pub(super) struct InboxPage {
    pub(super) list: InboxListState,
    pub(super) notices: Option<PluginRows>,
    pub(super) preview: Option<InboxPreview>,
}

#[derive(PartialEq)]
pub(super) struct PluginRows {
    pub(super) scope: ScreenScope,
    pub(super) has_run_rows: bool,
    pub(super) compact: bool,
    pub(super) plugin_rows: Vec<(&'static str, InboxItem)>,
}

impl InboxPage {
    pub(super) fn capture(
        state: &RuneShellState,
        compact: bool,
    ) -> Option<Self> {
        let (done, item, scope, loaded, started) =
            state.with_workspace(|workspace| {
                let Route::Inbox { done, item } = workspace.route() else {
                    return None;
                };
                let started: std::collections::HashMap<RunId, String> =
                    workspace
                        .synced
                        .runs
                        .iter()
                        .filter(|run| workspace.run_in_active_project(run))
                        .filter_map(|run| {
                            let started = run.started.trim();
                            (!started.is_empty())
                                .then(|| (run.id.clone(), display(started, 32)))
                        })
                        .collect();
                Some((
                    *done,
                    item.clone(),
                    ScreenScope::new(
                        state,
                        workspace.route().clone(),
                        workspace.project,
                    ),
                    workspace.inbox_history_available(),
                    started,
                ))
            })?;
        let project = scope.owner;
        let plugins = state.plugin_inbox_items();
        let resolved = state.done_inbox_entries_with(&plugins);
        let wait = state.waiting_inbox_runs();
        let visible_plugins = plugins.len();

        let target = if compact && item.is_none() {
            None
        } else if done {
            match item.as_ref() {
                Some(id) => resolved.iter().find(|e| &e.id == id),
                None => resolved.first(),
            }
            .cloned()
            .map(Target::Done)
        } else if let Some(id) =
            item.as_ref().filter(|id| id.starts_with("inbox-plugin/"))
        {
            plugins
                .iter()
                .find(|(by, i)| inbox_plugin_resolution_id(by, &i.id) == *id)
                .map(|(provider, item)| Target::Plugin {
                    provider,
                    item: Box::new(item.clone()),
                })
        } else {
            match item.as_ref() {
                Some(id) => wait
                    .iter()
                    .find(|e| &e.id == id || e.run_id.0.as_ref() == id),
                None => wait.first(),
            }
            .cloned()
            .map(|entry| {
                let reply = state.with_workspace(|ws| {
                    ws.composer_target()
                        .and_then(|t| t.run())
                        .is_some_and(|r| r.id == entry.run_id)
                });
                Target::Waiting { entry, reply }
            })
        };
        let selected = target.as_ref().and_then(|t| match t {
            Target::Waiting { entry, .. } => Some(entry.id.as_str()),
            Target::Done(e) => Some(e.id.as_str()),
            Target::Plugin { .. } => None,
        });
        let controls_revision = digest((&project, done, compact));
        let mut run_ids = Vec::new();
        let mut rows = Vec::new();
        // A waiting row is a run, and says its state; a resolved one is
        // drawn done, whatever it was.
        let mut push_inbox_row =
            |item_id: &str,
             run: Option<&RunId>,
             title: &str,
             caption: &str,
             status: Option<&'static str>| {
                let key = digest((&project, done, item_id, run));
                rows.push(InboxListRow {
                    id: key.clone(),
                    revision: digest((&controls_revision, &key)),
                    title: display(title, 156),
                    caption: display(caption, 190),
                    selected: selected == Some(item_id),
                    selectable: !compact || run.is_some(),
                    status,
                    timestamp: run.and_then(|id| started.get(id)).cloned(),
                });
                run_ids.push(key);
            };
        if done {
            for entry in &resolved {
                let caption = if entry.resolution.is_empty() {
                    &entry.summary
                } else {
                    &entry.resolution
                };
                push_inbox_row(
                    &entry.id,
                    entry.run_id.as_ref(),
                    &entry.title,
                    caption,
                    None,
                );
            }
        } else {
            for entry in &wait {
                push_inbox_row(
                    &entry.id,
                    Some(&entry.run_id),
                    &entry.title,
                    &entry.summary,
                    Some(entry.display.word()),
                );
            }
        }

        let list = InboxListState {
            revision: digest((&controls_revision, &run_ids)),
            controls_revision,
            waiting: wait.len() + visible_plugins,
            done: resolved.len(),
            showing_done: done,
            loaded,
            preview: selected.is_some(),
            has_plugin_rows: !done && visible_plugins > 0,
            count: run_ids.len(),
            start: 0,
            rows,
        };
        let notices = (!done && visible_plugins > 0).then(|| PluginRows {
            scope: scope.clone(),
            compact,
            has_run_rows: !wait.is_empty(),
            plugin_rows: plugins,
        });
        let preview = target.map(|target| InboxPreview { scope, target });
        Some(Self {
            list,
            notices,
            preview,
        })
    }
}

impl InboxPreview {
    pub(super) fn capture(
        state: &RuneShellState,
        compact: bool,
    ) -> Option<Self> {
        InboxPage::capture(state, compact)?.preview
    }

    pub(super) fn open_run(&self) -> Option<&RunId> {
        match &self.target {
            Target::Waiting { entry, .. } => Some(&entry.run_id),
            Target::Done(entry) => entry.run_id.as_ref(),
            Target::Plugin { item, .. } => item.run.as_ref(),
        }
    }

    pub(super) fn reply_run(&self) -> Option<&RunId> {
        match &self.target {
            Target::Waiting { entry, reply: true } => Some(&entry.run_id),
            _ => None,
        }
    }

    pub(super) fn can_send(&self, state: &RuneShellState) -> bool {
        self.reply_run().is_some()
            && (!state.composer_text().trim().is_empty()
                || state.has_active_composer_images())
    }

    pub(super) fn view(
        &self,
        state: &RuneShellState,
        compact: bool,
    ) -> InboxPreviewState {
        let owner = self.scope.owner;
        let (id, title, caption, answers) = match &self.target {
            Target::Waiting { entry, .. } => {
                (&entry.id, &entry.title, "", vec![])
            }
            Target::Done(entry) => (&entry.id, &entry.title, "", vec![]),
            Target::Plugin { provider, item } => (
                &item.id,
                &item.title,
                item.prompt.as_str(),
                choices(owner, provider, item)
                    .map(|(id, a)| InboxPreviewAnswer {
                        id,
                        label: display(a.label(), 124),
                        primary: a.primary(),
                    })
                    .collect(),
            ),
        };
        let run = self.open_run();
        InboxPreviewState {
            revision: digest((
                owner,
                matches!(self.target, Target::Done(_)),
                id,
                run,
                &answers,
                compact,
            )),
            title: display(title, 156),
            caption: display(caption, 190),
            can_open_run: run.is_some(),
            has_reply: self.reply_run().is_some(),
            can_send: self.can_send(state),
            answers,
        }
    }

    pub(super) fn answer(&self, state: &mut RuneShellState, id: &str) {
        if let Target::Plugin { provider, item } = &self.target {
            apply_choice(state, provider, item, id);
        }
    }
}

#[derive(serde::Serialize)]
pub(super) enum Choice<'a> {
    Answer(&'a InboxAction),
    Open(&'a InboxOpen),
}

impl Choice<'_> {
    pub(super) fn label(&self) -> &str {
        match self {
            Self::Answer(a) => &a.label,
            Self::Open(link) => &link.label,
        }
    }
    pub(super) fn primary(&self) -> bool {
        matches!(self, Self::Answer(a) if a.primary)
    }
}

pub(super) fn choices<'a>(
    owner: OwnerId,
    provider: &'static str,
    item: &'a InboxItem,
) -> impl Iterator<Item = (String, Choice<'a>)> {
    item.actions
        .iter()
        .map(Choice::Answer)
        .chain(item.open.iter().map(Choice::Open))
        .enumerate()
        .map(move |(i, a)| {
            (digest((owner, provider, &item.id, &item.run, i, &a)), a)
        })
}

pub(super) fn origin(owner: OwnerId, item: &InboxItem) -> Origin {
    Origin {
        run: item.run.clone(),
        params: [("project".into(), owner.to_string())].into(),
    }
}

pub(super) fn apply_choice(
    state: &mut RuneShellState,
    plugin: &'static str,
    item: &InboxItem,
    id: &str,
) {
    let owner = state.active_owner();
    let Some((_, action)) =
        choices(owner, plugin, item).find(|(key, _)| key == id)
    else {
        return;
    };
    let action = match action {
        Choice::Answer(action) => action,
        Choice::Open(open) => {
            let route =
                crate::plugins::link_to_route(state, plugin, open.link.clone());
            state.navigate_workspace(route);
            return;
        }
    };
    state.record_resolved_inbox(ResolvedInboxItem {
        id: inbox_plugin_resolution_id(plugin, &item.id),
        run_id: item.run.clone(),
        title: item.title.clone(),
        summary: item.line.clone(),
        resolution: if action.said.trim().is_empty() {
            action.label.clone()
        } else {
            action.said.clone()
        },
    });
    let origin = origin(owner, item);
    crate::plugins::dispatch_plugin_action(
        state,
        plugin,
        &action.action,
        &action.args,
        &origin,
    );
}

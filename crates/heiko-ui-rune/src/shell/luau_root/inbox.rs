//! The body, editor and client commands share the same preview target.

use heiko_agent::tool::RunId;
use heiko_ui_client::{
    bridge::state::nav::{
        InboxListRow,
        InboxListState,
        InboxPreviewAnswer,
        InboxPreviewState,
    },
    route::InboxSelection,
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
    state::{PluginInbox, ResolvedInboxItem, WaitingInboxRun},
};

#[derive(PartialEq)]
pub(super) struct InboxPreview {
    pub(super) scope: ScreenScope,
    pub(super) target: Target,
}

#[derive(PartialEq)]
pub(super) enum Target {
    Waiting(WaitingInboxRun),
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
    pub(super) plugins: PluginInbox,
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
                        .filter(|run| workspace.run_in_active_owner(run))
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
                        workspace.owner,
                    ),
                    workspace.inbox_history_available(),
                    started,
                ))
            })?;
        let owner = scope.owner;
        let plugins = state.plugin_inbox();
        let resolved = state.done_inbox_entries_with(&plugins.items);
        let wait = state.waiting_inbox_runs();
        let visible_plugins = plugins.items.len();

        let target = if compact && item.is_none() {
            None
        } else if done {
            match item.as_ref() {
                Some(id) => resolved.iter().find(|e| &e.id == id),
                None => resolved.first(),
            }
            .cloned()
            .map(Target::Done)
        } else {
            match &item {
                Some(InboxSelection::Notice { provider, id }) => plugins
                    .items
                    .iter()
                    .find(|(by, i)| by == provider && &i.id == id)
                    .map(|(provider, item)| Target::Plugin {
                        provider,
                        item: Box::new(item.clone()),
                    }),
                Some(InboxSelection::Run { id }) => wait
                    .iter()
                    .find(|e| e.run_id.0.as_ref() == id)
                    .cloned()
                    .map(Target::Waiting),
                None => wait.first().cloned().map(Target::Waiting),
            }
        };
        let selected = target.as_ref().and_then(|t| match t {
            Target::Waiting(entry) => Some(InboxSelection::run(&entry.run_id)),
            Target::Done(e) => Some(e.id.clone()),
            Target::Plugin { .. } => None,
        });
        let mut rows = Vec::new();
        // A waiting row is a run, and says its state; a resolved one is
        // drawn done, whatever it was.
        let mut push_inbox_row =
            |item: InboxSelection,
             run: Option<&RunId>,
             title: &str,
             caption: &str,
             status: &'static str| {
                rows.push(InboxListRow {
                    id: digest((owner, done, &item, run)),
                    selected: selected.as_ref() == Some(&item),
                    item,
                    run: run.map(ToString::to_string),
                    title: display(title, 156),
                    caption: display(caption, 190),
                    status,
                    timestamp: run.and_then(|id| started.get(id)).cloned(),
                });
            };
        if done {
            for entry in &resolved {
                let caption = if entry.resolution.is_empty() {
                    &entry.summary
                } else {
                    &entry.resolution
                };
                push_inbox_row(
                    entry.id.clone(),
                    entry.run_id.as_ref(),
                    &entry.title,
                    caption,
                    "done",
                );
            }
        } else {
            for entry in &wait {
                push_inbox_row(
                    InboxSelection::run(&entry.run_id),
                    Some(&entry.run_id),
                    &entry.title,
                    &entry.summary,
                    entry.display.word(),
                );
            }
        }

        let list = InboxListState {
            revision: digest((
                owner,
                done,
                compact,
                rows.iter().map(|row| &row.id).collect::<Vec<_>>(),
            )),
            waiting: wait.len() + visible_plugins,
            done: resolved.len(),
            showing_done: done,
            loaded,
            rows,
        };
        let notices = (!done && visible_plugins > 0).then(|| PluginRows {
            scope: scope.clone(),
            compact,
            has_run_rows: !wait.is_empty(),
            plugins,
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
            Target::Waiting(entry) => Some(&entry.run_id),
            Target::Done(entry) => entry.run_id.as_ref(),
            Target::Plugin { item, .. } => item.run.as_ref(),
        }
    }

    pub(super) fn waiting_run(&self) -> Option<&RunId> {
        match &self.target {
            Target::Waiting(entry) => Some(&entry.run_id),
            _ => None,
        }
    }

    pub(super) fn view(&self) -> InboxPreviewState {
        let owner = self.scope.owner;
        let (title, caption, answers) = match &self.target {
            Target::Waiting(entry) => (&entry.title, "", vec![]),
            Target::Done(entry) => (&entry.title, "", vec![]),
            Target::Plugin { provider, item } => (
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
        InboxPreviewState {
            run: self.open_run().map(ToString::to_string),
            title: display(title, 156),
            caption: display(caption, 190),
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
        params: [("owner".into(), owner.to_string())].into(),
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
        id: InboxSelection::notice(plugin, &item.id),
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

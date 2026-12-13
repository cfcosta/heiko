//! One preview, with its native transcript, reply editor and plugin detail.

use std::rc::Rc;

use heiko_ui_client::inbox_preview::{Action, Answer, Binding, View};
use heiko_ui_plugin::points::InboxItem as PluginItem;
use heiko_ui_state::{plugins::Origin, route::Route};

use super::{ActiveRoot, ContentFrame, scoped_plugin};
use crate::{
    RuneShellState,
    ShellAction,
    ShellRoute,
    state::{InboxItem, ResolvedInboxItem, inbox_plugin_resolution_id},
};

pub(super) const BODY: &str = "native/inbox-preview-body";
pub(super) const REPLY: &str = "native/inbox-preview-reply";
pub(super) const FETCH_PREFIX: &str = "heiko-inbox-preview/";

#[derive(PartialEq)]
pub(super) struct Preview {
    pub(super) view: View,
    scope: scoped_plugin::Scope,
    project: Option<String>,
    target: Target,
    open_run: Option<String>,
}

#[derive(PartialEq)]
enum Target {
    Waiting(InboxItem),
    Done(ResolvedInboxItem),
    Plugin {
        owner: &'static str,
        item: Box<PluginItem>,
    },
}

impl Preview {
    pub(super) fn capture(
        state: &RuneShellState,
        compact: bool,
    ) -> Option<Self> {
        let (route, project) = state.with_workspace(|workspace| {
            (workspace.route().clone(), workspace.active_project_id())
        });
        let Route::Inbox { done, item } = &route else {
            return None;
        };
        if compact && item.is_none() {
            return None;
        }
        let project = project.map(|id| id.0);
        let scope =
            scoped_plugin::Scope::new(state, route.clone(), project.as_deref());
        let target = if *done {
            Target::Done(state.done_preview_item()?)
        } else if let Some(selected) =
            item.as_ref().filter(|id| id.starts_with("inbox-plugin/"))
        {
            let (owner, item) = state.plugin_inbox_items().into_iter().find(
                |(owner, item)| {
                    inbox_plugin_resolution_id(owner, &item.id) == *selected
                },
            )?;
            Target::Plugin {
                owner,
                item: Box::new(item),
            }
        } else {
            Target::Waiting(state.inbox_preview_item()?.clone())
        };
        let (id, run, title, caption) = match &target {
            Target::Waiting(item) => {
                (&item.id, Some(item.run_id.as_str()), &item.title, "")
            }
            Target::Done(item) => {
                (&item.id, item.run_id.as_deref(), &item.title, "")
            }
            Target::Plugin { item, .. } => (
                &item.id,
                item.run.as_ref().map(|id| id.0.as_ref()),
                &item.title,
                item.prompt.as_str(),
            ),
        };
        let (open_run, reply) = state.with_workspace(|workspace| {
            let target_run = run.and_then(|id| {
                workspace.synced.runs.iter().find(|entry| {
                    entry.id.0.as_ref() == id
                        && workspace.run_in_active_project(entry)
                })
            });
            let reply = matches!(target, Target::Waiting(_))
                && target_run.is_some_and(|run| {
                    run.ending.is_none()
                        && workspace.composer_target_run().as_ref()
                            == Some(&run.id)
                });
            (target_run.map(|run| run.id.0.to_string()), reply)
        });
        let answers = match &target {
            Target::Plugin { owner, item } => item
                .actions
                .iter()
                .enumerate()
                .map(|(index, action)| Answer {
                    id: digest((owner, &item.id, index, action)),
                    label: display(&action.label, 124),
                    primary: action.primary,
                })
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        let revision = digest((
            *done,
            item.as_deref(),
            &project,
            id,
            run,
            &answers,
            compact,
        ));
        let view = View {
            revision,
            title: display(title, 156),
            caption: display(caption, 190),
            can_open_run: open_run.is_some(),
            has_reply: reply,
            can_send: reply
                && (!state.composer_text().trim().is_empty()
                    || !state.composer_images.is_empty()),
            answers,
        };
        Some(Self {
            scope,
            project,
            target,
            open_run,
            view,
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::Back {} => state.apply(ShellAction::GoBack),
            Action::OpenRun {} => {
                if let Some(run) = self.open_run {
                    state.apply(ShellAction::Navigate(ShellRoute::Run(run)));
                }
            }
            Action::Send {} => state.apply(ShellAction::SubmitPrompt),
            Action::Answer { id } => {
                if let Target::Plugin { owner, item } = self.target
                    && let Some(index) = self
                        .view
                        .answers
                        .iter()
                        .position(|answer| &answer.id == id)
                    && let Some(action) = item.actions.get(index)
                {
                    crate::screens::apply_inbox_plugin_answer(
                        state,
                        owner,
                        self.project.as_deref().unwrap_or_default(),
                        &item,
                        action,
                    );
                }
            }
        }
    }

    pub(super) fn plugin(
        &self,
    ) -> Option<(&'static str, &scoped_plugin::Scope)> {
        match &self.target {
            Target::Plugin { owner, .. } => Some((*owner, &self.scope)),
            _ => None,
        }
    }

    pub(super) fn draw_body(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        plugin: Option<&scoped_plugin::Mounted>,
    ) -> Option<rune::El> {
        match &self.target {
            Target::Waiting(item) => Some(crate::screens::inbox_waiting_body(
                state,
                item,
                frame.layout,
                frame.theme,
            )),
            Target::Done(item) => Some(crate::screens::inbox_done_body(
                state,
                item,
                frame.layout,
                frame.theme,
            )),
            Target::Plugin { owner, item } => {
                let mounted = plugin?;
                let mut origin = Origin {
                    run: item.run.clone(),
                    params: Default::default(),
                };
                if let Some(project) = &self.project {
                    origin.params.insert("project".into(), project.clone());
                }
                let width = if frame.layout.is_phone() {
                    frame.viewport.0 - 32.0
                } else {
                    frame.viewport.0 - 570.0
                };
                Some(
                    rune::col()
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .scroll(Default::default())
                        .child(crate::plugins::plugin_tree_scoped(
                            state,
                            owner,
                            mounted.key(),
                            &item.detail,
                            origin,
                            width.max(160.0),
                            Some(frame.mount_modal),
                            mounted.tree_scope(),
                        )),
                )
            }
        }
    }

    pub(super) fn reply_authority(
        &self,
        installation: u64,
    ) -> Option<crate::screens::ComposerAuthority> {
        if !self.view.has_reply {
            return None;
        }
        let run = self.open_run.clone()?;
        let scope = self.scope.clone();
        Some(Rc::new(move |state| {
            matches!(&state.window_root, ActiveRoot::Installed { installation: active, .. } if *active == installation)
                && scope.active(state)
                && state.with_workspace(|workspace| {
                    workspace
                        .composer_target_run()
                        .is_some_and(|id| id.0.as_ref() == run)
                        && workspace.synced.runs.iter().any(|entry| {
                            entry.id.0.as_ref() == run && entry.ending.is_none()
                        })
                })
        }))
    }
}

fn digest(value: impl serde::Serialize) -> String {
    heiko_crdt::canonical::hex_encode(
        &heiko_crdt::canonical::hash_value(
            &serde_json::to_value(value).expect("preview authority value"),
        )
        .expect("preview authority digest"),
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

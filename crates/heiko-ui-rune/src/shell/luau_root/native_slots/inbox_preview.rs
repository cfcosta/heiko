#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Actions for one currently previewed inbox item.

    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub revision: String,
        pub title: String,
        pub caption: String,
        pub can_open_run: bool,
        pub has_reply: bool,
        pub can_send: bool,
        pub answers: Vec<Answer>,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Answer {
        pub id: String,
        pub label: String,
        pub primary: bool,
    }
}
// One preview, with its native transcript, reply editor and plugin detail.
use std::rc::Rc;

use heiko_ui_plugin::points::InboxItem as PluginItem;
use heiko_ui_state::{plugins::Origin, route::Route};
pub(crate) use types::*;

pub(crate) use self::types::{Answer, View};
use crate::{
    RuneShellState,
    ShellAction,
    ShellRoute,
    shell::luau_root::{
        ActiveRoot,
        ContentFrame,
        canonical_digest as digest,
        display_capped as display,
        scoped_plugin,
    },
    state::{InboxItem, ResolvedInboxItem, inbox_plugin_resolution_id},
};

pub(crate) const BODY: &str = "native/inbox-preview-body";
pub(crate) const REPLY: &str = "native/inbox-preview-reply";
pub(crate) const FETCH_PREFIX: &str = "heiko-inbox-preview/";

#[derive(PartialEq)]
pub(crate) struct Preview {
    pub(crate) view: View,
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
    pub(crate) fn capture(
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

    pub(crate) fn plugin(
        &self,
    ) -> Option<(&'static str, &scoped_plugin::Scope)> {
        match &self.target {
            Target::Plugin { owner, .. } => Some((*owner, &self.scope)),
            _ => None,
        }
    }

    pub(crate) fn draw_body(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        plugin: Option<&scoped_plugin::Mounted>,
    ) -> Option<rune::El> {
        match &self.target {
            Target::Waiting(item) => {
                Some(crate::inbox_controls::inbox_waiting_body(
                    state,
                    item,
                    frame.layout,
                    frame.theme,
                ))
            }
            Target::Done(item) => Some(crate::inbox_controls::inbox_done_body(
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

    pub(crate) fn reply_authority(
        &self,
        installation: u64,
    ) -> Option<crate::composer::ComposerAuthority> {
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

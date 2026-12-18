// One preview, with its native transcript, reply editor and plugin detail.
use std::rc::Rc;

use heiko_ui_plugin::points::InboxItem as PluginItem;
use heiko_ui_state::{plugins::Origin, route::Route};

use crate::{
    RuneShellState,
    shell::luau_root::{
        ActiveRoot,
        ContentFrame,
        plugin_helpers::{ScopedSlotSpec, draw_scoped_plugin_node},
        scoped_plugin,
    },
    state::{ResolvedInboxItem, WaitingInboxRun, inbox_plugin_resolution_id},
};

pub(crate) const BODY: &str = "native/inbox-preview-body";
pub(crate) const REPLY: &str = "native/inbox-preview-reply";
pub(crate) const FETCH_PREFIX: &str = "heiko-inbox-preview/";

#[derive(PartialEq)]
pub(crate) struct Preview {
    pub(crate) has_reply: bool,
    scope: scoped_plugin::Scope,
    project: Option<String>,
    target: Target,
    open_run: Option<String>,
}

#[derive(PartialEq)]
enum Target {
    Waiting(WaitingInboxRun),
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
            Target::Waiting(state.inbox_preview_run_entry()?)
        };
        let run = match &target {
            Target::Waiting(item) => Some(item.run_id.as_str()),
            Target::Done(item) => item.run_id.as_deref(),
            Target::Plugin { item, .. } => {
                item.run.as_ref().map(|id| id.0.as_ref())
            }
        };
        let (open_run, has_reply) = state.with_workspace(|workspace| {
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
        Some(Self {
            has_reply,
            scope,
            project,
            target,
            open_run,
        })
    }

    pub(crate) fn mount_spec(&self) -> Option<ScopedSlotSpec<'_>> {
        match &self.target {
            Target::Plugin { owner, .. } => Some(ScopedSlotSpec {
                scope: &self.scope,
                provider: owner,
                fetch_prefix: FETCH_PREFIX,
            }),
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
                    &item.run_id,
                    &item.summary,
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
                        .child(draw_scoped_plugin_node(
                            state,
                            origin,
                            owner,
                            mounted.key(),
                            &item.detail,
                            width.max(160.0),
                            mounted,
                        )),
                )
            }
        }
    }

    pub(crate) fn reply_authority(
        &self,
        installation: u64,
    ) -> Option<crate::composer::ComposerAuthority> {
        if !self.has_reply {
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

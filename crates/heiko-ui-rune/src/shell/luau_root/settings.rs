//! Settings page metadata and the lifetime of its provider-owned child.

use std::sync::Arc;

use heiko_ui_client::points::Point;
use heiko_ui_plugin::{
    ENTRY,
    tree::Node,
    wire::{Built, Layout},
};
use heiko_ui_state::{
    plugins::Origin,
    route::{PROJECT_PARAM, Route},
};
use rune::{El, col};

use super::{
    ContentFrame,
    PageEntry,
    Slot,
    scoped_plugin::{Mounted, Scope},
};
use crate::{
    RuneShellState,
    ShellLayout,
    plugin_page::{
        local_plugin_page,
        plugin_page_width,
        remote_plugin_page_body,
    },
    plugins,
};

pub(super) const SLOT: &str = "native/plugin-settings";
pub(super) const FETCH_PREFIX: &str = "heiko-settings-child/";

#[derive(PartialEq)]
enum Body {
    Local {
        provider: &'static str,
        tree: Arc<Node>,
    },
    Remote,
}

#[derive(PartialEq, serde::Serialize)]
pub(super) struct View {
    title: String,
    framed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(PartialEq)]
pub(super) struct Page {
    scope: Scope,
    pub view: View,
    body: Option<Body>,
}

impl Page {
    pub(super) fn capture(
        state: &RuneShellState,
        route: &Route,
        project: Option<&str>,
        pages: &[PageEntry],
        public_slots: &[Slot],
        layout: ShellLayout,
    ) -> Option<Self> {
        let Route::Plugin {
            plugin,
            page,
            params,
        } = route
        else {
            return None;
        };
        let scope = Scope::new(state, route.clone(), project);
        let entry = pages.iter().find(|entry| {
            entry.address.package.as_str() == plugin
                && entry.address.page.as_str() == page
        });
        let is_client_page =
            entry.is_some() || state.declares_client_page(plugin, page);
        let is_settings = page == "settings"
            || (plugin == "heiko-luau-plugins"
                && page == "luau-plugins"
                && params.contains_key(ENTRY)
                && params.get("page").is_none_or(|page| page == "settings"));
        if !is_settings && !is_client_page {
            return None;
        }
        let panel = |title: String, framed, slot, message, body| Self {
            scope: scope.clone(),
            view: View {
                title,
                framed,
                slot,
                message,
            },
            body,
        };
        let native_slot = || Some(SLOT.to_owned());
        let expected_project = params.get(PROJECT_PARAM).map(String::as_str);
        if is_client_page {
            if expected_project.is_none_or(|expected| Some(expected) == project)
                && let Some(entry) = entry
                && let Some(slot) = public_slots.iter().find(|slot| {
                    slot.point == Point::ProjectPage
                        && slot.mount == entry.mount
                })
            {
                return Some(panel(
                    entry.title.clone(),
                    false,
                    Some(slot.name.clone()),
                    None,
                    None,
                ));
            }
            return Some(panel(
                plugin.clone(),
                true,
                None,
                Some("This project page is unavailable.".into()),
                None,
            ));
        }
        if state.remote_page_connection().is_some() {
            let [body, title] = crate::legacy_pages::keys(
                plugin,
                page,
                params,
                Layout::of(layout.is_phone(), state.screen_width()),
            );
            return Some(state.with_workspace(|workspace| {
                let title = match workspace.views.get(&title) {
                    Some(Built::Title { title }) => title.clone(),
                    _ => page.clone(),
                };
                match workspace.views.get(&body) {
                    Some(Built::Page { framed, .. }) => panel(
                        title,
                        *framed,
                        native_slot(),
                        None,
                        Some(Body::Remote),
                    ),
                    Some(_) => panel(
                        title,
                        true,
                        None,
                        Some("This page is unavailable on the phone.".into()),
                        None,
                    ),
                    None => panel(
                        title,
                        true,
                        None,
                        Some("Waiting for the page from your computer.".into()),
                        None,
                    ),
                }
            }));
        }
        Some(match local_plugin_page(state, plugin, page, params) {
            Some((provider, title, Some((tree, framed)))) => panel(
                title,
                framed,
                native_slot(),
                None,
                Some(Body::Local {
                    provider,
                    tree: Arc::new(tree),
                }),
            ),
            Some((_, title, None)) => panel(
                title,
                true,
                None,
                Some("Nothing to show on this page.".into()),
                None,
            ),
            None => panel(
                plugin.clone(),
                true,
                None,
                Some(format!("Plugin '{plugin}' is not installed.")),
                None,
            ),
        })
    }

    pub(super) fn native_child(&self) -> bool {
        self.body.is_some()
    }

    pub(super) fn mount(
        &self,
        state: &RuneShellState,
        installation: u64,
    ) -> Option<Mounted> {
        let Body::Local { provider, .. } = self.body.as_ref()? else {
            return None;
        };
        Mounted::new(
            state,
            self.scope.clone(),
            provider,
            installation,
            FETCH_PREFIX,
        )
    }

    pub(super) fn matches(&self, mounted: &Mounted) -> bool {
        matches!(&self.body, Some(Body::Local { provider, .. })
            if mounted.matches(&self.scope, provider))
    }

    pub(super) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: Option<&Mounted>,
    ) -> Option<El> {
        let Route::Plugin {
            plugin,
            page,
            params,
        } = &self.scope.route
        else {
            return None;
        };
        let body = match self.body.as_ref()? {
            Body::Local { provider, tree } => {
                let mounted = mounted?;
                plugins::plugin_tree_scoped(
                    state,
                    provider,
                    mounted.key(),
                    tree,
                    Origin {
                        run: None,
                        params: params.clone(),
                    },
                    plugin_page_width(state, frame.layout, self.view.framed),
                    Some(frame.mount_modal),
                    mounted.tree_scope(),
                )
            }
            Body::Remote => {
                remote_plugin_page_body(
                    state,
                    plugin,
                    page,
                    params,
                    frame.layout,
                    frame.theme,
                )
                .2
            }
        };
        Some(
            col()
                .key("plugin-settings-child")
                .label(&self.view.title)
                .w_full()
                .h_full()
                .min_h(0.0)
                .min_w(0.0)
                .scroll(Default::default())
                .child(body),
        )
    }
}

//! Plugin and settings page metadata and the lifetime of its provider-owned child.

use std::sync::Arc;

use heiko_ui_plugin::{ENTRY, tree::Node};
use heiko_ui_state::{plugins::Origin, route::Route};
use rune::{El, col};

use crate::{
    RuneShellState,
    plugin_page::{local_plugin_page, plugin_page_width},
    plugins,
    shell::{
        ContentFrame,
        luau_root::scoped_plugin::{Mounted, Scope},
    },
};

pub(crate) const SLOT: &str = "native/plugin-settings";
pub(crate) const FETCH_PREFIX: &str = "heiko-settings-child/";

#[derive(PartialEq)]
struct LocalBody {
    provider: &'static str,
    tree: Arc<Node>,
    content_framed: bool,
}

#[derive(PartialEq, serde::Serialize)]
pub(crate) struct View {
    title: String,
    framed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(PartialEq)]
pub(crate) struct Page {
    scope: Scope,
    pub view: View,
    body: Option<LocalBody>,
}

impl Page {
    pub(crate) fn capture(
        state: &RuneShellState,
        route: &Route,
        project: Option<&str>,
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
        let is_settings = page == "settings"
            || (plugin == "heiko-luau-plugins"
                && page == "luau-plugins"
                && params.contains_key(ENTRY)
                && params.get("page").is_none_or(|page| page == "settings"));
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
        if state.remote_connection().is_some() {
            return Some(panel(
                page.clone(),
                true,
                None,
                Some("This page is unavailable on the phone.".into()),
                None,
            ));
        }
        Some(match local_plugin_page(state, plugin, page, params) {
            Some((provider, title, Some((tree, framed)))) => panel(
                title,
                is_settings && framed,
                native_slot(),
                None,
                Some(LocalBody {
                    provider,
                    tree: Arc::new(tree),
                    content_framed: framed,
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

    pub(crate) fn native_child(&self) -> bool {
        self.body.is_some()
    }

    pub(crate) fn mount(
        &self,
        state: &RuneShellState,
        installation: u64,
    ) -> Option<Mounted> {
        let LocalBody { provider, .. } = self.body.as_ref()?;
        Mounted::new(
            state,
            self.scope.clone(),
            provider,
            installation,
            FETCH_PREFIX,
        )
    }

    pub(crate) fn matches(&self, mounted: &Mounted) -> bool {
        matches!(&self.body, Some(LocalBody { provider, .. })
            if mounted.matches(&self.scope, provider))
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: Option<&Mounted>,
    ) -> Option<El> {
        let Route::Plugin { params, .. } = &self.scope.route else {
            return None;
        };
        let LocalBody {
            provider,
            tree,
            content_framed,
        } = self.body.as_ref()?;
        let mounted = mounted?;
        let body = plugins::plugin_tree_scoped(
            state,
            provider,
            mounted.key(),
            tree,
            Origin {
                run: None,
                params: params.clone(),
            },
            plugin_page_width(state, frame.layout, *content_framed),
            Some(frame.mount_modal),
            mounted.tree_scope(),
        );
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

//! Plugin and settings page native provider-owned child slot.

use std::sync::Arc;

use heiko_ui_plugin::tree::Node;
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
pub(crate) struct Page {
    scope: Scope,
    title: String,
    provider: &'static str,
    tree: Arc<Node>,
    content_framed: bool,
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
        if state.remote_connection().is_some() {
            return None;
        }
        let (provider, title, Some((tree, content_framed))) =
            local_plugin_page(state, plugin, page, params)?
        else {
            return None;
        };
        Some(Self {
            scope: Scope::new(state, route.clone(), project),
            title,
            provider,
            tree: Arc::new(tree),
            content_framed,
        })
    }

    pub(crate) fn native_child(&self) -> bool {
        true
    }

    pub(crate) fn mount(
        &self,
        state: &RuneShellState,
        installation: u64,
    ) -> Option<Mounted> {
        Mounted::new(
            state,
            self.scope.clone(),
            self.provider,
            installation,
            FETCH_PREFIX,
        )
    }

    pub(crate) fn matches(&self, mounted: &Mounted) -> bool {
        mounted.matches(&self.scope, self.provider)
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
        let mounted = mounted?;
        let body = plugins::plugin_tree_scoped(
            state,
            self.provider,
            mounted.key(),
            &self.tree,
            Origin {
                run: None,
                params: params.clone(),
            },
            plugin_page_width(state, frame.layout, self.content_framed),
            Some(frame.mount_modal),
            mounted.tree_scope(),
        );
        Some(
            col()
                .key("plugin-settings-child")
                .label(&self.title)
                .w_full()
                .h_full()
                .min_h(0.0)
                .min_w(0.0)
                .scroll(Default::default())
                .child(body),
        )
    }
}

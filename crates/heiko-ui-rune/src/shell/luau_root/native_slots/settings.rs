//! Plugin and settings page native provider-owned child slot.

use std::sync::Arc;

use heiko_ui_plugin::tree::Node;
use heiko_ui_state::{plugins::Origin, route::Route};
use rune::{El, col};

use crate::{
    RuneShellState,
    format::plugin_page_width,
    plugins::local_plugin_page,
    shell::{
        ContentFrame,
        luau_root::{
            plugin_helpers::{ScopedSlotSpec, draw_scoped_plugin_node},
            scoped_plugin::{Mounted, Scope},
        },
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
        owner: heiko_ui_plugin::OwnerId,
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
            scope: Scope::new(state, route.clone(), owner),
            title,
            provider,
            tree: Arc::new(tree),
            content_framed,
        })
    }

    pub(crate) fn mount_spec(&self) -> ScopedSlotSpec<'_> {
        ScopedSlotSpec {
            scope: &self.scope,
            provider: self.provider,
            fetch_prefix: FETCH_PREFIX,
        }
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: &Mounted,
    ) -> Option<El> {
        let Route::Plugin { params, .. } = &self.scope.route else {
            return None;
        };
        let body = draw_scoped_plugin_node(
            state,
            Origin {
                run: None,
                params: params.clone(),
            },
            self.provider,
            mounted.key(),
            &self.tree,
            plugin_page_width(state, frame.layout, self.content_framed),
            mounted,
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

//! Local plugin page rendering helpers for Luau settings and plugin detail slices.

use std::collections::BTreeMap;

use heiko_ui_kit_rune::theme::size;
use heiko_ui_plugin::tree::Node;
use heiko_ui_state::plugins::registry;

use crate::{
    format::content_width,
    plugins::with_plugin,
    state::{RuneShellState, ShellLayout},
};

pub(crate) type LocalPluginPage = (&'static str, String, Option<(Node, bool)>);

pub(crate) fn local_plugin_page(
    s: &RuneShellState,
    plugin: &str,
    page: &str,
    params: &BTreeMap<String, String>,
) -> Option<LocalPluginPage> {
    let erased = registry().get(plugin)?;
    let (drawn, _) = with_plugin(s, erased.as_ref(), None, params, |p, env| {
        p.draw_page(page, env)
    });
    let (title, _) = with_plugin(s, erased.as_ref(), None, params, |p, env| {
        p.page_title(page, env)
    });
    Some((
        erased.name(),
        title.unwrap_or_else(|| page.to_owned()),
        drawn,
    ))
}

pub(crate) fn plugin_page_width(
    s: &RuneShellState,
    layout: ShellLayout,
    framed: bool,
) -> f32 {
    if framed {
        content_width(s, layout)
    } else if layout.is_phone() {
        s.screen_width()
    } else {
        (s.screen_width() - size::SIDEBAR).max(320.0)
    }
}

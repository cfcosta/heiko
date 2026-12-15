//! Local and remote plugin page rendering helpers for Luau settings and plugin detail slices.

use std::collections::BTreeMap;

use heiko_ui_kit_rune::theme::{Theme, Type, size, sp, text_style};
use heiko_ui_plugin::tree::Node;
use heiko_ui_state::plugins::{Origin, registry};
use rune::{El, ScrollSpec, col, el, text};

use crate::{
    format::content_width,
    plugins::{plugin_tree_with_modals, with_plugin},
    state::{RuneShellState, ShellLayout},
};

/// Renders an external or legacy plugin page (`Route::Plugin`) inside a Luau
/// window's compatibility body slot.
pub(crate) fn render_plugin_page(
    s: &RuneShellState,
    plugin: &str,
    page: &str,
    params: &BTreeMap<String, String>,
    frame: &crate::shell::ContentFrame<'_>,
) -> El {
    let layout = frame.layout;
    let t = frame.theme;
    let body = if let Some(client_el) =
        s.draw_client_page(plugin, page, layout.is_phone())
    {
        client_el
    } else if let Some((name, title, drawn)) =
        local_plugin_page(s, plugin, page, params)
    {
        match drawn {
            Some((node, framed)) => {
                let width = plugin_page_width(s, layout, framed);
                let origin = Origin {
                    run: None,
                    params: params.clone(),
                };
                let tree_el = plugin_tree_with_modals(
                    s,
                    name,
                    &format!("page-{name}-{page}"),
                    &node,
                    origin,
                    width,
                    Some(frame.mount_modal),
                );
                col()
                    .label(title)
                    .w_full()
                    .h_full()
                    .min_w(0.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(tree_el)
            }
            None => text("This page is unavailable.")
                .font(text_style(Type::BODY))
                .color(t.muted),
        }
    } else if layout.is_phone() {
        let (title, _framed, remote) =
            remote_plugin_page_body(s, plugin, page, params, layout, t);
        if title.is_empty() {
            remote
        } else {
            col()
                .w_full()
                .h_full()
                .min_w(0.0)
                .min_h(0.0)
                .gap(sp(2.0))
                .child(text(title).font(text_style(Type::BODY)).color(t.text))
                .child(remote)
        }
    } else {
        col().w_full().padding(sp(4.0)).child(
            text(format!("Plugin page {plugin}/{page}"))
                .font(text_style(Type::BODY))
                .color(t.muted),
        )
    };
    el().key("legacy-root-body")
        .w_full()
        .min_w(0.0)
        .min_h(0.0)
        .grow(1.0)
        .child(body)
}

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

pub(crate) fn remote_plugin_page_body(
    s: &RuneShellState,
    plugin: &str,
    page: &str,
    params: &BTreeMap<String, String>,
    layout: ShellLayout,
    theme: &Theme,
) -> (String, bool, El) {
    use heiko_ui_plugin::wire::{Built, Layout};

    let [body, title] = crate::legacy_pages::keys(
        plugin,
        page,
        params,
        Layout::of(layout.is_phone(), s.screen_width()),
    );
    s.with_workspace(|workspace| {
        let title = match workspace.views.get(&title) {
            Some(Built::Title { title }) => title.as_str(),
            _ => page,
        }
        .to_owned();
        let (base, tree, framed) = match workspace.views.get(&body) {
            Some(base @ Built::Page { tree, framed }) => (base, tree, *framed),
            answer => {
                let message = match answer {
                    Some(_) => "This page is unavailable on the phone.",
                    None => "Waiting for the page from your computer.",
                };
                return (
                    title,
                    true,
                    text(message)
                        .font(text_style(Type::BODY))
                        .color(theme.muted),
                );
            }
        };
        use heiko_ui_plugin::{tree::Act, wire::legacy_page::HANDLE_ACTION};
        let draw = heiko_ui_tree_rune::Draw::<RuneShellState>::new(
            &heiko_ui_data::theme::Palette::HEIKO,
            format!("remote-page-{plugin}-{page}"),
        )
        .width(plugin_page_width(s, layout, framed))
        .compact(layout.is_phone());
        let rendered = if let Some((capture, private)) =
            s.legacy_bound_tree(&body, base)
        {
            let tree = private.clone().with_bound_phone_controls(
                &mut |action, args| {
                    if action == HANDLE_ACTION {
                        args.as_str().map(str::to_owned)
                    } else {
                        None
                    }
                },
            );
            draw.on_act(std::rc::Rc::new(move |state, act| {
                if let Act::Plugin { action, args } = act
                    && action == HANDLE_ACTION
                    && let Some(handle) = args.as_str()
                {
                    state.activate_legacy_page(
                        &body,
                        capture,
                        handle.to_owned(),
                    );
                }
            }))
            .draw(&tree)
        } else {
            draw.draw(&tree.clone().into_read_only())
        };
        (title, framed, rendered)
    })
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

//! Onboarding native provider contribution slot and setup inputs for Luau setup slices.

use heiko_ui_kit_rune::{
    assets::{Icon, icon},
    pieces,
    theme::{IconSize, Theme, Type, size, sp, text_style},
};
use heiko_ui_plugin::points::SetupView;
use heiko_ui_state::{
    plugins::{Origin, registry},
    route::Route,
    setup::{SetupPage, SetupStep},
};
use rune::{El, ScrollSpec, col, edit_access, row, text, text_input};

use crate::{
    RuneShellState,
    plugins::{TreeScope, plugin_setup_steps, plugin_tree_scoped},
    shell::{
        ContentFrame,
        luau_root::{
            plugin_helpers::{ScopedSlotSpec, draw_bordered_input_col},
            scoped_plugin::{Mounted, Scope},
        },
    },
};

pub(crate) const SLOT: &str = "native/setup-provider";
pub(crate) const FETCH_PREFIX: &str = "heiko-setup-child/";

const STEP_WIDTH: f32 = 880.0;

#[derive(PartialEq)]
pub(crate) struct SetupProviderSlot {
    scope: Scope,
    current: SetupPage,
    provider: SetupView,
}

impl SetupProviderSlot {
    pub(crate) fn capture(
        state: &RuneShellState,
        route: &Route,
        owner: heiko_ui_plugin::OwnerId,
    ) -> Option<Self> {
        let Route::Setup(SetupStep::Plugin(current)) = *route else {
            return None;
        };
        let provider = plugin_setup_steps(state).into_iter().find_map(
            |(step, view)| {
                (step == current && view.disabled.is_none()).then_some(view)
            },
        )?;
        Some(Self {
            scope: Scope::new(state, route.clone(), owner)
                .for_setup(state.setup_revision()),
            current,
            provider,
        })
    }

    pub(crate) fn mount_spec(&self) -> Option<ScopedSlotSpec<'_>> {
        Some(ScopedSlotSpec {
            scope: &self.scope,
            provider: self.current.plugin,
            fetch_prefix: FETCH_PREFIX,
        })
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: &Mounted,
    ) -> Option<El> {
        let SetupPage { plugin, step, .. } = self.current;
        Some(scoped_provider_body(
            state,
            plugin,
            step,
            &self.provider,
            frame,
            mounted.tree_scope(),
        ))
    }
}

fn headline(title: &str, sub: &str, compact: bool, t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .gap(sp(2.0))
        .child(pieces::page_title(title, compact, t))
        .child(
            text(sub)
                .font(text_style(Type::BODY))
                .color(t.text_soft)
                .wrap(),
        )
}

#[allow(clippy::too_many_arguments)]
fn provider_body(
    s: &RuneShellState,
    plugin: &'static str,
    step: &'static str,
    view: &SetupView,
    content_w: f32,
    compact: bool,
    t: &Theme,
    scope: TreeScope,
) -> El {
    let out = col().w_full().min_w(0.0).child(headline(
        &view.heading,
        &view.detail,
        compact,
        t,
    ));

    let id = format!("{plugin}-setup-{step}");
    let tree_el = plugin_tree_scoped(
        s,
        plugin,
        &id,
        &view.body,
        Origin::default(),
        content_w,
        scope,
    );

    let mut body_col = col()
        .w_full()
        .min_w(0.0)
        .mt(sp(6.0))
        .gap(sp(5.0))
        .child(tree_el);

    let reads: Vec<String> = registry()
        .get(plugin)
        .map(|erased| erased.reads().to_vec())
        .unwrap_or_default();
    if !reads.is_empty() {
        let mut reach_row = row()
            .key("setup-reach")
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .gap(sp(1.5))
            .child(
                text("Reads outside your repositories")
                    .font(text_style(Type::CAPTION))
                    .color(t.dim),
            );
        for path in reads {
            reach_row = reach_row.child(pieces::name_tag(path, t));
        }
        body_col = body_col.child(reach_row);
    }

    out.child(body_col)
}

fn scoped_provider_body(
    state: &RuneShellState,
    plugin: &'static str,
    step: &'static str,
    view: &SetupView,
    frame: &ContentFrame<'_>,
    scope: TreeScope,
) -> El {
    let compact = frame.layout.is_phone();
    let width = STEP_WIDTH;
    let content_w = if compact {
        (state.screen_width() - sp(8.0)).max(200.0)
    } else {
        width.min((state.screen_width() - sp(12.0)).max(240.0))
    };
    col()
        .w_full()
        .min_w(0.0)
        .min_h(0.0)
        .items_center()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(col().w_full().max_w(width).child(provider_body(
            state,
            plugin,
            step,
            view,
            content_w,
            compact,
            frame.theme,
            scope,
        )))
}

pub(crate) fn setup_repo_filter(s: &RuneShellState, t: &Theme) -> El {
    filter_field(
        t,
        &s.repo_filter.edit,
        "input-repo-filter",
        "Filter your repositories",
        |st| &mut st.repo_filter.edit,
    )
}

pub(crate) fn provider_search(s: &RuneShellState, t: &Theme) -> El {
    filter_field(
        t,
        &s.provider_filter.edit,
        "input-provider-search",
        "Search providers",
        |st| &mut st.provider_filter.edit,
    )
}

fn filter_field(
    t: &Theme,
    edit: &rune::TextEdit,
    key: &'static str,
    label: &'static str,
    of: fn(&mut RuneShellState) -> &mut rune::TextEdit,
) -> El {
    draw_bordered_input_col(
        t,
        row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .gap(sp(2.0))
            .child(icon(Icon::Search, IconSize::BASE, t.dim))
            .child(
                text_input(edit, text_style(Type::BODY))
                    .key(key)
                    .label(label)
                    .color(t.text)
                    .placeholder(label, t.dim)
                    .w_full()
                    .min_w(0.0)
                    .on_edit(edit_access(of)),
            ),
    )
    .min_h(size::BUTTON)
    .justify_center()
}

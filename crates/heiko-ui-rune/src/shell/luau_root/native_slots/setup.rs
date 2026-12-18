//! Onboarding native provider contribution slot and setup inputs for Luau setup slices.

use heiko_ui_kit_rune::{
    assets::{Icon, State, icon},
    pieces::{self, SquareLook},
    theme::{
        IconSize,
        Theme,
        Type,
        Weight,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_plugin::points::{LinkState, SetupView};
use heiko_ui_state::{
    plugins::{Origin, registry},
    route::Route,
    setup::SetupStep,
};
use rune::{
    El,
    ScrollSpec,
    col,
    edit_access,
    el,
    hairline,
    row,
    text,
    text_input,
};

use crate::{
    RuneShellState,
    plugins::{TreeScope, plugin_setup_steps, plugin_tree_scoped},
    shell::{
        ContentFrame,
        luau_root::{
            plugin_helpers::ScopedSlotSpec,
            scoped_plugin::{Mounted, Scope},
        },
    },
};

pub(crate) const SLOT: &str = "native/setup-provider";
pub(crate) const FETCH_PREFIX: &str = "heiko-setup-child/";

const WIDTH: f32 = 560.0;
const STEP_WIDTH: f32 = 880.0;

#[derive(PartialEq)]
pub(crate) struct SetupProviderSlot {
    scope: Scope,
    current: SetupStep,
    provider: SetupView,
}

impl SetupProviderSlot {
    pub(crate) fn capture(
        state: &RuneShellState,
        route: &Route,
        project: Option<&str>,
    ) -> Option<Self> {
        let Route::Setup(current) = *route else {
            return None;
        };
        let provider = plugin_setup_steps(state).into_iter().find_map(
            |(step, view)| {
                (step == current && view.disabled.is_none()).then_some(view)
            },
        )?;
        Some(Self {
            scope: Scope::new(state, route.clone(), project)
                .for_setup(state.setup_revision),
            current,
            provider,
        })
    }

    pub(crate) fn mount_spec(&self) -> Option<ScopedSlotSpec<'_>> {
        let SetupStep::Plugin { plugin, .. } = self.current else {
            return None;
        };
        Some(ScopedSlotSpec {
            scope: &self.scope,
            provider: plugin,
            fetch_prefix: FETCH_PREFIX,
        })
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: &Mounted,
    ) -> Option<El> {
        let SetupStep::Plugin { plugin, step } = self.current else {
            return None;
        };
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

fn link_card(view: &SetupView, t: &Theme) -> Option<El> {
    let link = view.link.as_ref()?;
    let (color, state_opt) = match link.state {
        LinkState::Idle => (t.border_strong, None),
        LinkState::Waiting => (t.accent_text, Some(State::Working)),
        LinkState::Connected => (t.green, Some(State::Met)),
        LinkState::Declined => (t.accent_text, Some(State::Asks)),
        LinkState::Blocked | LinkState::Failed => (t.red, Some(State::Failing)),
    };
    let service = view
        .tab
        .clone()
        .filter(|tab| !tab.is_empty())
        .unwrap_or_else(|| view.title.clone());
    let initial: String = service.chars().take(1).collect();

    let mut wire_col = col().grow(1.0).min_w(48.0).items_center().gap(sp(1.0));
    if let Some(above) = &link.above {
        wire_col = wire_col.child(
            text(above)
                .font(text_style(Type::CAPTION))
                .color(t.dim)
                .truncate(),
        );
    }
    let mut line_row = row()
        .w_full()
        .center()
        .gap(sp(1.5))
        .child(hairline(color).grow(1.0));
    if let Some(st) = state_opt {
        line_row = line_row.child(pieces::status_icon(st, t));
    }
    line_row = line_row.child(hairline(color).grow(1.0));
    wire_col = wire_col.child(line_row);
    if let Some(below) = &link.below {
        wire_col = wire_col.child(
            text(below)
                .font(text_style(Type::CAPTION))
                .color(color)
                .truncate(),
        );
    }

    Some(
        row()
            .key("setup-link")
            .w_full()
            .min_w(0.0)
            .center_y()
            .gap(sp(3.0))
            .px(sp(4.0))
            .py(sp(3.5))
            .fill(t.card)
            .border(size::LINE, t.border)
            .radius(radius::CARD)
            .child(
                row()
                    .center_y()
                    .shrink_by(0.0)
                    .gap(sp(2.0))
                    .child(pieces::brand_mark(t))
                    .child(
                        text("heiko")
                            .font(text_style_weighted(
                                Type::CONTROL,
                                Weight::SEMIBOLD,
                            ))
                            .color(t.text),
                    ),
            )
            .child(wire_col)
            .child(
                row()
                    .center_y()
                    .shrink_by(0.0)
                    .gap(sp(2.0))
                    .child(pieces::project_square(initial, SquareLook::Dim, t))
                    .child(
                        text(service)
                            .font(text_style_weighted(
                                Type::CONTROL,
                                Weight::SEMIBOLD,
                            ))
                            .color(t.text),
                    ),
            ),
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
    let mut out = col().w_full().min_w(0.0).child(headline(
        &view.heading,
        &view.detail,
        compact,
        t,
    ));

    if let Some(card) = link_card(view, t) {
        out = out.child(el().w_full().mt(sp(6.0)).child(card));
    }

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
    let width = if view.link.is_some() {
        WIDTH
    } else {
        STEP_WIDTH
    };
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

pub(crate) fn setup_project_name(s: &RuneShellState, t: &Theme) -> El {
    col()
        .key("project-name")
        .w_full()
        .min_w(0.0)
        .gap(sp(2.0))
        .mb(sp(6.0))
        .child(pieces::sub_heading("Project", t))
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .min_h(size::BUTTON)
                .px(sp(3.0))
                .py(sp(2.0))
                .center_y()
                .radius(radius::CONTROL)
                .fill(t.card)
                .border(size::LINE, t.border_strong)
                .child(
                    text_input(
                        &s.synced_edit(crate::SyncedField::SetupProjectName)
                            .edit,
                        text_style(Type::BODY),
                    )
                    .key("input-project-name")
                    .color(t.text)
                    .placeholder("Project name", t.dim)
                    .w_full()
                    .min_w(0.0)
                    .on_edit(edit_access(
                        |st: &mut RuneShellState| {
                            &mut st
                                .synced_edit_mut(
                                    crate::SyncedField::SetupProjectName,
                                )
                                .edit
                        },
                    )),
                ),
        )
}

pub(crate) fn setup_repo_filter(s: &RuneShellState, t: &Theme) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .min_h(size::BUTTON)
        .px(sp(3.0))
        .py(sp(1.5))
        .center_y()
        .gap(sp(2.0))
        .radius(radius::CONTROL)
        .fill(t.card)
        .border(size::LINE, t.border)
        .child(icon(Icon::Search, IconSize::BASE, t.dim))
        .child(
            text_input(
                &s.synced_edit(crate::SyncedField::SetupRepoFilter).edit,
                text_style(Type::BODY),
            )
            .key("input-repo-filter")
            .color(t.text)
            .placeholder("Filter your repositories", t.dim)
            .w_full()
            .min_w(0.0)
            .on_edit(edit_access(|st: &mut RuneShellState| {
                &mut st
                    .synced_edit_mut(crate::SyncedField::SetupRepoFilter)
                    .edit
            })),
        )
}

pub(crate) fn first_task_field(
    s: &RuneShellState,
    compact: bool,
    t: &Theme,
    on_submit: impl Fn(&mut RuneShellState, &mut rune::Tx) + 'static,
) -> El {
    text_input(
        &s.synced_edit(crate::SyncedField::SetupFirstTask).edit,
        text_style(Type::COMPOSER_LARGE),
    )
    .key("setup-first-task")
    .color(t.text)
    .placeholder(
        "Describe the task, for example: honor Retry-After on 429s and add tests.",
        t.dim,
    )
    .w_full()
    .min_w(0.0)
    .min_h(if compact { 64.0 } else { 72.0 })
    .on_edit(edit_access(|st: &mut RuneShellState| {
        &mut st
            .synced_edit_mut(crate::SyncedField::SetupFirstTask)
            .edit
    }))
    .on_input_change(|state: &mut RuneShellState, _tx| {
        // An edit must disarm the launch before clone/catalog replies.
        state.update_workspace(|_| ((), Vec::new()));
    })
    .on_submit(on_submit)
}

fn add_local_folder(
    s: &RuneShellState,
    project: heiko_ui_plugin::ProjectId,
    t: &Theme,
) -> El {
    use crate::shell::luau_root::ui_state::setup_helpers;
    pieces::btn_with(
        None,
        "Add local folder",
        None,
        pieces::BtnKind::Secondary,
        pieces::BtnSize::Base,
        setup_helpers::pending(s),
        t,
    )
    .key("add-local-folder")
    .on_press_tx(move |state: &mut RuneShellState, tx| {
        if let Some(effect) =
            setup_helpers::choose_folder(state, project.clone())
        {
            crate::effect::apply_rune_effects(vec![effect], tx);
        }
    })
}

pub(crate) fn repository_add_actions(
    s: &RuneShellState,
    layout: crate::state::ShellLayout,
    t: &Theme,
) -> El {
    use crate::shell::luau_root::ui_state::setup_helpers::{self, Flow};
    let add_btn = pieces::btn(
        "Add a repository",
        pieces::BtnKind::Secondary,
        pieces::BtnSize::Base,
        t,
    )
    .key("add-repository")
    .on_press(|state: &mut RuneShellState| {
        let steps = crate::plugins::plugin_setup_meta(state);
        state.update_workspace(|ws| ((), ws.pick_repos(&steps)));
    });
    let mut actions = row().w_full().justify_end().gap(sp(2.0));
    if setup_helpers::supports_folder(s)
        && !layout.is_phone()
        && let Some(project) = s.selected_project()
    {
        actions = actions.child(add_local_folder(
            s,
            heiko_ui_plugin::ProjectId::from(project.as_str()),
            t,
        ));
        let (message, color) = match &s.local_repo_add {
            Flow::Idle | Flow::Choosing(_) => (
                "Add an existing Git or Jujutsu checkout in place. A Git folder gets a colocated .jj directory.".to_owned(),
                t.muted,
            ),
            Flow::Adding(_) => ("Adding local repository…".to_owned(), t.muted),
            Flow::Finished {
                result: Ok(name), ..
            } => (format!("Added {name}"), t.green),
            Flow::Finished {
                result: Err(error),
                ..
            } => (format!("Could not add local folder: {error}"), t.red),
        };
        col()
            .w_full()
            .min_w(0.0)
            .gap(sp(2.0))
            .child(actions.child(add_btn))
            .child(
                text(message)
                    .key("local-repo-status")
                    .font(text_style(Type::CAPTION))
                    .color(color)
                    .wrap(),
            )
    } else {
        actions.child(add_btn)
    }
}

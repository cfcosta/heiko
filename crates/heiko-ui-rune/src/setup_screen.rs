//! Full-screen Onboarding / Setup flow for Heiko's Rune frontend (ADR 0075):
//! Welcome, plugin sign-in / import steps (`points::SETUP`), repository picker
//! (`Repos`), and `Ready` with clone progress and first-run composer.

use heiko_ui_kit_rune::{
    assets::{Icon, State, icon},
    pieces::{self, BtnKind, BtnSize, ComposerLook, Phrase, SquareLook},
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
use heiko_ui_plugin::points::{LinkState, SetupAt, SetupView};
use heiko_ui_state::{
    plugins::{Origin, registry},
    setup::{CloneState, RepoClone, ReposState, SetupStep, Stage},
    workspace::{AddTo, headless::FirstRunWait},
};
use rune::{
    Cursor,
    El,
    ScrollSpec,
    col,
    edit_access,
    el,
    hairline,
    row,
    text,
    text_input,
    tok,
};

use crate::{
    plugins::{
        TreeScope,
        plugin_setup_meta,
        plugin_setup_steps,
        plugin_tree,
        plugin_tree_scoped,
    },
    state::RuneShellState,
};

const WIDTH: f32 = 560.0;
const STEP_WIDTH: f32 = 880.0;
const CLONE_BARS: usize = 20;

/// Renders the full-screen Setup flow for `step` (no sidebar, with Setup's own
/// top bar and stage progress).
pub fn render_setup_shell(
    s: &RuneShellState,
    step: SetupStep,
    compact: bool,
    titlebar_inset: f32,
    t: &Theme,
) -> El {
    let steps_with_views = plugin_setup_steps(s);
    let stages: Vec<Stage> = Stage::all(
        steps_with_views
            .iter()
            .map(|(st, view)| (*st, view.title.clone(), view.at)),
    );
    let active_view = steps_with_views
        .iter()
        .find(|(st, _)| *st == step)
        .map(|(_, v)| v);

    let wide = matches!(step, SetupStep::Plugin { .. })
        && active_view.as_ref().is_some_and(|v| v.link.is_none());
    let max_col_w = if wide { STEP_WIDTH } else { WIDTH };
    let content_w = if compact {
        (s.screen_width() - sp(8.0)).max(200.0)
    } else {
        max_col_w.min((s.screen_width() - sp(12.0)).max(240.0))
    };

    let mut body = match step {
        SetupStep::Welcome => welcome(compact, t),
        SetupStep::Repos => repos(s, compact, t),
        SetupStep::Plugin { plugin, step: sub } => plugin_step(
            s,
            plugin,
            sub,
            active_view,
            &steps_with_views,
            content_w,
            compact,
            t,
        ),
        SetupStep::Ready => ready(s, compact, t),
    };

    if let Some(in_progress) = s.with_workspace(|ws| {
        ws.setup_goal.map(|_| !ws.project_add_clones.is_empty())
    }) {
        let back = pieces::btn(
            if in_progress { "Back to app" } else { "Cancel" },
            BtnKind::Ghost,
            btn_size(compact),
            t,
        )
        .key("setup-cancel")
        .on_press(|state: &mut RuneShellState| {
            state.update_workspace(|ws| ((), ws.leave_setup()));
        });
        body = col()
            .w_full()
            .min_w(0.0)
            .child(row().w_full().justify_end().child(back))
            .child(body);
    }

    let bar = if compact {
        phone_bar(step, &stages, titlebar_inset, t)
    } else {
        top_bar(step, &stages, titlebar_inset, t)
    };

    let (pad_x, pad_top, pad_bot) = if compact {
        (sp(4.0), sp(6.0), sp(8.0))
    } else if matches!(step, SetupStep::Repos) {
        (sp(6.0), sp(8.0), sp(8.0))
    } else {
        (sp(6.0), sp(14.0), sp(12.0))
    };

    col()
        .key("setup-root")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.bg)
        .child(bar)
        .child(
            col()
                .key("setup-body")
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .items_center()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .w_full()
                        .max_w(max_col_w)
                        .min_w(0.0)
                        .px(pad_x)
                        .pt(pad_top)
                        .pb(pad_bot)
                        .child(body),
                ),
        )
}

fn stage_mark(n: usize, at: Option<usize>, t: &Theme) -> El {
    match at {
        Some(at) if n < at => pieces::status_icon(State::Met, t),
        Some(at) if n == at => {
            pieces::project_square((n + 1).to_string(), SquareLook::Filled, t)
        }
        _ => pieces::project_square((n + 1).to_string(), SquareLook::Dim, t),
    }
}

fn top_bar(
    step: SetupStep,
    stages: &[Stage],
    titlebar_inset: f32,
    t: &Theme,
) -> El {
    let at = step.stage(stages);
    let mut path = vec!["Setup".to_owned()];
    if let Some(idx) = at {
        path.push(stages[idx].name.clone());
    }
    let stage_els: Vec<El> = stages
        .iter()
        .enumerate()
        .map(|(n, stage)| {
            let color = match at {
                Some(cur) if n == cur => t.text,
                _ => t.dim,
            };
            row()
                .center_y()
                .shrink_by(0.0)
                .gap(sp(2.0))
                .child(stage_mark(n, at, t))
                .child(
                    text(&stage.name)
                        .font(text_style_weighted(
                            Type::CONTROL,
                            Weight::SEMIBOLD,
                        ))
                        .color(color),
                )
        })
        .collect();

    let mut bar = pieces::top_bar(t)
        .key("setup-topbar")
        .min_w(0.0)
        .justify_between()
        .window_drag();
    if titlebar_inset > 0.0 {
        bar = bar.pl(titlebar_inset + sp(4.0));
    }
    bar.child(
        row()
            .center_y()
            .gap(sp(3.0))
            .min_w(0.0)
            .child(pieces::brand_mark(t))
            .child(pieces::crumbs(None, &path, t)),
    )
    .child(
        row()
            .center_y()
            .gap(sp(4.0))
            .shrink_by(0.0)
            .children(stage_els),
    )
}

fn phone_bar(
    step: SetupStep,
    stages: &[Stage],
    titlebar_inset: f32,
    t: &Theme,
) -> El {
    let at = step.stage(stages);
    let title = at
        .map(|i| stages[i].name.clone())
        .unwrap_or_else(|| "Setup".to_owned());
    let place = at.map(|i| format!("{}/{}", i + 1, stages.len()));

    let mut bar = row()
        .key("setup-phone-bar")
        .w_full()
        .h(size::PHONE_TOP)
        .min_w(0.0)
        .px(sp(3.5))
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .fill(t.panel)
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .window_drag();
    if titlebar_inset > 0.0 {
        bar = bar.pl(titlebar_inset + sp(3.0));
    }
    bar = bar.child(
        row()
            .center_y()
            .gap(sp(2.0))
            .min_w(0.0)
            .child(pieces::brand_mark(t))
            .child(
                text(title)
                    .font(text_style(Type::PHONE_BAR))
                    .color(t.bright)
                    .truncate(),
            ),
    );
    if let Some(p) = place {
        bar = bar.child(
            text(p)
                .font(text_style(Type::NUM))
                .color(t.dim)
                .shrink_by(0.0),
        );
    }
    bar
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

fn group(heading: &str, meta: Option<String>, t: &Theme) -> El {
    let mut header = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .justify_between()
        .gap(sp(3.0))
        .pb(sp(2.0))
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.border)
        .child(pieces::sub_heading(heading, t));
    if let Some(m) = meta {
        header = header.child(
            text(m)
                .font(text_style(Type::CAPTION))
                .color(t.dim)
                .shrink_by(0.0),
        );
    }
    col().w_full().min_w(0.0).child(header)
}

fn step_row(
    n: usize,
    name: &'static str,
    detail: &'static str,
    compact: bool,
    t: &Theme,
) -> El {
    let words = if compact {
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(sp(0.5))
            .child(
                text(name)
                    .font(text_style_weighted(Type::BODY, Weight::SEMIBOLD))
                    .color(t.text)
                    .wrap(),
            )
            .child(
                text(detail)
                    .font(text_style(Type::BODY))
                    .color(t.text_soft)
                    .wrap(),
            )
    } else {
        row()
            .grow(1.0)
            .min_w(0.0)
            .center_y()
            .gap(sp(3.0))
            .child(
                text(name)
                    .w(170.0)
                    .shrink_by(0.0)
                    .font(text_style_weighted(Type::BODY, Weight::SEMIBOLD))
                    .color(t.text),
            )
            .child(
                text(detail)
                    .grow(1.0)
                    .min_w(0.0)
                    .font(text_style(Type::BODY))
                    .color(t.text_soft)
                    .wrap(),
            )
    };

    row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(3.0))
        .min_h(size::SETTING_ROW)
        .py(sp(2.0))
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.border)
        .child(pieces::project_square(
            (n + 1).to_string(),
            SquareLook::Dim,
            t,
        ))
        .child(words)
}

fn action_row(compact: bool, items: Vec<El>) -> El {
    if compact {
        col().w_full().min_w(0.0).gap(sp(2.0)).children(items)
    } else {
        row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .flex_wrap()
            .gap(sp(2.0))
            .children(items)
    }
}

fn btn_size(compact: bool) -> BtnSize {
    if compact {
        BtnSize::Touch
    } else {
        BtnSize::Medium
    }
}

fn welcome(compact: bool, t: &Theme) -> El {
    let steps = [
        ("Connect a provider", "Runs use your configured model plan."),
        (
            "Connect a forge",
            "Clone what you pick, open pull requests.",
        ),
        ("Pick repositories", "Choose repositories to work on."),
    ];
    let mut rows = group("Steps", None, t).mt(sp(8.0));
    for (n, (name, detail)) in steps.into_iter().enumerate() {
        rows = rows.child(step_row(n, name, detail, compact, t));
    }

    let get_started =
        pieces::btn("Get started", BtnKind::Primary, btn_size(compact), t)
            .key("get-started")
            .on_press(|state: &mut RuneShellState| {
                let meta = plugin_setup_meta(state);
                state.update_workspace(|ws| {
                    let events = ws.start_setup_steps(&meta);
                    ((), events)
                });
            });
    let get_started = if compact {
        get_started.w_full().justify_center()
    } else {
        get_started
    };

    col()
        .w_full()
        .min_w(0.0)
        .child(headline(
            "Set up heiko",
            "Connect a model provider and choose repositories to work in.",
            compact,
            t,
        ))
        .child(rows)
        .child(action_row(compact, vec![get_started]).mt(sp(7.0)))
}

pub(crate) fn provider_name(view: &SetupView) -> String {
    view.tab
        .clone()
        .filter(|tab| !tab.is_empty())
        .unwrap_or_else(|| view.title.clone())
}

fn link_card(view: &SetupView, t: &Theme) -> Option<El> {
    let link = view.link.as_ref()?;
    let (color, state_opt) = match link.state {
        LinkState::Idle => (t.border_strong, None),
        LinkState::Waiting => (t.accent_text, Some(State::Working)),
        LinkState::Connected => (t.green, Some(State::Met)),
        LinkState::Declined => (t.accent_text, Some(State::Asks)),
        LinkState::Blocked => (t.red, Some(State::Failing)),
        LinkState::Failed => (t.red, Some(State::Failing)),
    };
    let service = provider_name(view);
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
fn plugin_step(
    s: &RuneShellState,
    plugin: &'static str,
    step: &'static str,
    view: Option<&SetupView>,
    all_steps: &[(SetupStep, SetupView)],
    content_w: f32,
    compact: bool,
    t: &Theme,
) -> El {
    let skip_label = if view.is_some() {
        "Skip for now"
    } else {
        "Continue"
    };
    let skip_btn =
        pieces::btn(skip_label, BtnKind::Ghost, btn_size(compact), t)
            .key("setup-skip")
            .on_press(move |state: &mut RuneShellState| {
                let meta = plugin_setup_meta(state);
                state.update_workspace(|ws| {
                    let events = ws.skip_plugin_setup_step(plugin, &meta);
                    ((), events)
                });
            });

    let Some(view) = view else {
        return col().w_full().min_w(0.0).child(skip_btn);
    };

    let mut out = col().w_full().min_w(0.0);

    // Provider tabs when multiple `SetupAt::Model` providers exist.
    if view.at == SetupAt::Model {
        let model_steps: Vec<&(SetupStep, SetupView)> = all_steps
            .iter()
            .filter(|(_, v)| v.at == SetupAt::Model)
            .collect();
        if model_steps.len() > 1 {
            let mut tabs = row()
                .w_full()
                .min_w(0.0)
                .flex_wrap()
                .gap(sp(1.0))
                .pb(sp(2.0))
                .mb(sp(6.0))
                .border_sides([0.0, 0.0, size::LINE, 0.0], t.border);
            for (other, other_view) in model_steps {
                let SetupStep::Plugin {
                    plugin: other_plugin,
                    ..
                } = *other
                else {
                    continue;
                };
                let label = provider_name(other_view);
                let active = other_plugin == plugin;
                let disabled = other_view.disabled.is_some();
                let mut tab = row()
                    .key(format!("setup-provider-{other_plugin}"))
                    .role("tab")
                    .label(label.clone())
                    .center_y()
                    .gap(sp(1.5))
                    .h(size::TAB)
                    .px(sp(2.5))
                    .radius(radius::CONTROL)
                    .fill(if active {
                        t.card
                    } else {
                        rune::Color::TRANSPARENT
                    })
                    .child(text(&label).font(text_style(Type::CONTROL)).color(
                        if disabled {
                            t.muted
                        } else if active {
                            t.text
                        } else {
                            t.dim
                        },
                    ));
                if let Some(reason) = &other_view.disabled {
                    tab = tab.opacity(0.55).child(
                        text(reason)
                            .font(text_style(Type::CAPTION))
                            .color(t.muted),
                    );
                } else {
                    let target = *other;
                    tab = tab
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .hover_fill(t.card)
                        .on_press(move |state: &mut RuneShellState| {
                            let meta = plugin_setup_meta(state);
                            state.update_workspace(|ws| {
                                let events =
                                    ws.select_setup_step(target, &meta);
                                ((), events)
                            });
                        });
                }
                tabs = tabs.child(tab);
            }
            out = out.child(tabs);
        }
    }

    out = out.child(provider_body(
        s, plugin, step, view, content_w, compact, t, None,
    ));
    if !view.required {
        out = out.child(action_row(compact, vec![skip_btn]));
    }
    out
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
    scope: Option<(&dyn Fn(El), TreeScope)>,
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
    let tree_el = if let Some((mount, scope)) = scope {
        plugin_tree_scoped(
            s,
            plugin,
            &id,
            &view.body,
            Origin::default(),
            content_w,
            Some(mount),
            scope,
        )
    } else {
        plugin_tree(s, plugin, &id, &view.body, Origin::default(), content_w)
    };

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

pub(crate) fn scoped_provider_body(
    state: &RuneShellState,
    plugin: &'static str,
    step: &'static str,
    view: &SetupView,
    frame: &crate::shell::ContentFrame<'_>,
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
        .h_full()
        .min_h(0.0)
        .items_center()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(col().w_full().max_w(width).px(sp(4.0)).pb(sp(8.0)).child(
            provider_body(
                state,
                plugin,
                step,
                view,
                content_w,
                compact,
                frame.theme,
                Some((frame.mount_modal, scope)),
            ),
        ))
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
                        &s.setup_project_name.edit,
                        text_style(Type::BODY),
                    )
                    .key("input-project-name")
                    .color(t.text)
                    .placeholder("Project name", t.dim)
                    .w_full()
                    .min_w(0.0)
                    .on_edit(edit_access(
                        |st: &mut RuneShellState| {
                            &mut st.setup_project_name.edit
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
            text_input(&s.setup_repo_filter.edit, text_style(Type::BODY))
                .key("input-repo-filter")
                .color(t.text)
                .placeholder("Filter your repositories", t.dim)
                .w_full()
                .min_w(0.0)
                .on_edit(edit_access(|st: &mut RuneShellState| {
                    &mut st.setup_repo_filter.edit
                })),
        )
}

fn repos(s: &RuneShellState, compact: bool, t: &Theme) -> El {
    if let Some(clones) = s.with_workspace(|ws| {
        (!ws.project_add_clones.is_empty())
            .then(|| ws.project_add_clones.clone())
    }) {
        return col()
            .w_full()
            .min_w(0.0)
            .child(headline("Add repositories", "Clone progress", compact, t))
            .child(clone_progress(clones, t));
    }
    let filter = s.setup_repo_filter.text().to_owned();
    let (
        shown,
        hidden,
        total_len,
        selected_count,
        repos_state,
        adding_to,
        into,
    ) = s.with_workspace(|ws| {
        let (shown_refs, hidden) = ws.setup.shown(&filter, s.repos_expanded);
        let shown: Vec<_> = shown_refs.into_iter().cloned().collect();
        let total = ws.setup.repos.len();
        let selected = ws.setup.selected().count();
        let rstate = ws.setup.repos_state.clone();
        let adding = ws.adding_to.clone();
        // Compute `adding_into` taking `s.setup_project_name` into account.
        let into = match &ws.adding_to {
            AddTo::New(saved) => {
                let typed = s.setup_project_name.text().trim();
                let name = if typed.is_empty() {
                    saved.trim()
                } else {
                    typed
                };
                (!name.is_empty()).then(|| AddTo::New(name.to_owned()))
            }
            _ => ws.adding_into(),
        };
        (shown, hidden, total, selected, rstate, adding, into)
    });

    let header_meta = match &repos_state {
        ReposState::Loading | ReposState::Failed(_) if total_len == 0 => None,
        _ => Some(format!("{selected_count} of {total_len}")),
    };

    let make_retry = || {
        pieces::btn("Try again", BtnKind::Secondary, BtnSize::Small, t)
            .key("repos-retry")
            .on_press(|state: &mut RuneShellState| {
                state.update_workspace(|ws| {
                    let ev = ws.retry_repos();
                    ((), vec![ev])
                });
            })
    };

    let status_row = match &repos_state {
        ReposState::Loading if total_len == 0 => Some(
            row()
                .w_full()
                .min_w(0.0)
                .center_y()
                .gap(sp(2.0))
                .py(sp(4.0))
                .child(pieces::status_icon(State::Working, t))
                .child(
                    text("Loading repositories from GitHub")
                        .font(text_style(Type::BODY))
                        .color(t.text_soft),
                ),
        ),
        ReposState::Failed(error) => {
            let message = format!("Could not load repositories: {error}");
            Some(
                row()
                    .w_full()
                    .min_w(0.0)
                    .center_y()
                    .justify_between()
                    .gap(sp(3.0))
                    .py(sp(4.0))
                    .child(
                        text(&message)
                            .key("repos-error")
                            .role("text")
                            .label(message.clone())
                            .font(text_style(Type::BODY))
                            .color(t.red)
                            .wrap()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(make_retry()),
            )
        }
        ReposState::Ready if total_len == 0 => Some(
            row()
                .w_full()
                .min_w(0.0)
                .center_y()
                .justify_between()
                .gap(sp(3.0))
                .py(sp(4.0))
                .child(
                    text("No repositories found.")
                        .font(text_style(Type::BODY))
                        .color(t.dim),
                )
                .child(make_retry()),
        ),
        _ => None,
    };

    let mut list_col = col().w_full().min_w(0.0).mt(sp(6.0));

    if matches!(adding_to, AddTo::New(_)) {
        list_col = list_col.child(setup_project_name(s, t));
    }
    let search_row = setup_repo_filter(s, t);

    list_col =
        list_col
            .child(group("Repositories", header_meta, t).child(
                el().w_full().pt(sp(3.0)).pb(sp(1.0)).child(search_row),
            ));

    if let Some(sr) = status_row {
        list_col = list_col.child(sr);
    }

    let mut repo_rows = col().key("setup-repo-rows").w_full().min_w(0.0);
    if !compact {
        repo_rows = repo_rows
            .max_h(340.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .border_sides([0.0, 0.0, size::LINE, 0.0], t.border);
    }

    for (n, repo) in shown.into_iter().enumerate() {
        let name = repo.name.clone();
        let remote = repo.identity().1.map(str::to_owned);
        let mut text_col = col().grow(1.0).min_w(0.0).gap(sp(0.5)).child(
            text(&repo.name)
                .font(text_style_weighted(Type::BODY, Weight::SEMIBOLD))
                .color(t.text)
                .truncate(),
        );
        let description = if repo.available {
            &repo.description
        } else {
            "Unavailable · previously selected"
        };
        if !description.is_empty() {
            text_col = text_col.child(
                text(description)
                    .font(text_style(Type::CAPTION))
                    .color(t.dim)
                    .truncate(),
            );
        }
        let check_box = row()
            .size(16.0, 16.0)
            .shrink_by(0.0)
            .center()
            .radius(radius::TAG)
            .fill(if repo.selected { t.accent } else { t.card })
            .border(
                size::LINE,
                if repo.selected {
                    t.accent
                } else {
                    t.border_strong
                },
            );
        repo_rows = repo_rows.child(
            row()
                .key(format!("setup-repo-{n}"))
                .role("button")
                .label(repo.name.clone())
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .center_y()
                .gap(sp(3.0))
                .min_h(size::SETTING_ROW)
                .py(sp(2.0))
                .border_sides([0.0, 0.0, size::LINE, 0.0], t.border)
                .cursor(Cursor::Pointer)
                .hover_fill(t.card)
                .on_press(move |state: &mut RuneShellState| {
                    state.update_workspace(|ws| {
                        ws.setup.toggle_identity(&name, remote.as_deref());
                        ((), Vec::new())
                    });
                })
                .child(check_box)
                .child(text_col)
                .child(
                    text(&repo.branch)
                        .font(text_style(Type::NUM))
                        .color(t.dim)
                        .shrink_by(0.0),
                ),
        );
    }

    if hidden > 0 || s.repos_expanded {
        let label = if s.repos_expanded {
            "Show fewer".to_owned()
        } else {
            format!("Show {hidden} more")
        };
        repo_rows = repo_rows.child(
            row().w_full().py(sp(2.0)).child(
                pieces::btn(label, BtnKind::Ghost, BtnSize::Small, t)
                    .key("repos-more")
                    .on_press(|state: &mut RuneShellState| {
                        state.repos_expanded = !state.repos_expanded;
                    }),
            ),
        );
    }
    list_col = list_col.child(repo_rows);

    let can_create_empty = matches!(into, Some(AddTo::New(_)));
    let can_submit = into.is_some()
        && (selected_count > 0 || can_create_empty)
        && s.with_workspace(|ws| {
            ws.setup.selected().all(|repo| repo.available)
        });
    let action_label = match (&adding_to, selected_count) {
        (AddTo::New(_), 0) => "Create project".to_owned(),
        (AddTo::Project(_), 0) => "Add repositories".to_owned(),
        (AddTo::Own, 0) => "Clone repositories".to_owned(),
        (_, 1) => "Clone 1 repository".to_owned(),
        (_, n) => format!("Clone {n} repositories"),
    };

    let mut clone_btn =
        pieces::btn(action_label, BtnKind::Primary, btn_size(compact), t)
            .key("clone")
            .on_press(move |state: &mut RuneShellState| {
                if !can_submit {
                    return;
                }
                let typed = state.setup_project_name.text().to_owned();
                let meta = plugin_setup_meta(state);
                state.update_workspace(|ws| {
                    if !typed.trim().is_empty() {
                        ws.set_project_name(&typed);
                    }
                    let events = ws.clone_selected(&meta);
                    ((), events)
                });
            });
    if !can_submit {
        clone_btn = clone_btn.opacity(0.5);
    }

    let skip_btn =
        pieces::btn("Skip for now", BtnKind::Ghost, btn_size(compact), t)
            .key("repos-skip")
            .on_press(|state: &mut RuneShellState| {
                let meta = plugin_setup_meta(state);
                state.update_workspace(|ws| {
                    let events = ws.skip_repos(&meta);
                    ((), events)
                });
            });

    let title = match &adding_to {
        AddTo::New(_) => "New project",
        AddTo::Project(_) => "Add a repository",
        AddTo::Own => "Pick repositories",
    };

    col()
        .w_full()
        .min_w(0.0)
        .child(headline(
            title,
            "Choose repositories for this project.",
            compact,
            t,
        ))
        .child(list_col)
        .child(
            action_row(
                compact,
                if matches!(adding_to, AddTo::Project(_)) {
                    vec![clone_btn]
                } else {
                    vec![clone_btn, skip_btn]
                },
            )
            .mt(sp(5.0)),
        )
}

/// Starts the first run in the project being set up (issue #109): at
/// once when it is cloned, else once it is; the task stays typed while
/// it waits.
pub(crate) fn submit_first_run(state: &mut RuneShellState) {
    let prompt = state.setup_first_task.text().to_owned();
    let model = state.active_model_choice();
    let now = heiko_ui_state::class_a::now_nanos();
    state.update_workspace(|ws| ((), ws.start_first_run(prompt, model, now)));
}

/// What the first run waits on, in words.
fn first_run_waiting(s: &RuneShellState) -> Option<String> {
    s.with_workspace(|ws| ws.first_run_wait())
        .map(first_run_wait_text)
}

pub(crate) fn first_run_wait_text(wait: FirstRunWait) -> String {
    match wait {
        FirstRunWait::Project => {
            "Starts once the new project is created.".to_owned()
        }
        FirstRunWait::Cloning(name) => {
            format!("Starts once {name} finishes cloning.")
        }
        FirstRunWait::CloneFailed(name, _) => format!(
            "Waiting: {name} did not clone. Retry the clone; your task \
             is kept."
        ),
    }
}

fn clone_progress(clones: Vec<RepoClone>, t: &Theme) -> El {
    let mut clone_group = group("Cloning", None, t).mt(sp(8.0));
    for (n, clone) in clones.into_iter().enumerate() {
        let failed = matches!(clone.state, CloneState::Failed(_));
        let (st, line, lit) = match &clone.state {
            CloneState::Cloning { share, detail } => {
                let clamped = share.clamp(0.0, 1.0);
                let bars = (clamped * CLONE_BARS as f32).round() as usize;
                let text_line = if detail.is_empty() {
                    format!("{:.0}%", clamped * 100.0)
                } else {
                    detail.clone()
                };
                (
                    State::Working,
                    text_line,
                    if clamped > 0.0 { bars.max(1) } else { 0 },
                )
            }
            CloneState::Ready => (State::Met, String::new(), CLONE_BARS),
            CloneState::Failed(err) => {
                (State::Failing, err.clone(), CLONE_BARS)
            }
        };
        let color = pieces::status_color(st, t);
        let retry_name = clone.name.clone();
        let mut top_line = row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .gap(sp(2.0))
            .child(pieces::status_icon(st, t))
            .child(
                text(&clone.name)
                    .font(text_style_weighted(Type::BODY, Weight::SEMIBOLD))
                    .color(t.text)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                text(&line)
                    .font(text_style(Type::NUM))
                    .color(if failed { t.red } else { t.dim })
                    .max_w(170.0)
                    .wrap(),
            );
        if failed {
            top_line = top_line.child(
                pieces::btn(
                    "Retry clone",
                    BtnKind::Secondary,
                    BtnSize::Small,
                    t,
                )
                .key(format!("clone-retry-{n}"))
                .on_press(move |state: &mut RuneShellState| {
                    state.update_workspace(|ws| {
                        let ev = ws.retry_clone(&retry_name);
                        ((), ev.into_iter().collect())
                    });
                }),
            );
        }
        let bar_cells: Vec<El> = (0..CLONE_BARS)
            .map(|i| {
                el().grow(1.0).h(6.0).radius(radius::TAG).fill(if i < lit {
                    color
                } else {
                    t.border
                })
            })
            .collect();
        clone_group = clone_group.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(2.0))
                .py(sp(3.0))
                .border_sides([0.0, 0.0, size::LINE, 0.0], t.border)
                .child(top_line)
                .child(row().w_full().min_w(0.0).gap(2.0).children(bar_cells)),
        );
    }
    clone_group
}

pub(crate) fn first_task_field(
    s: &RuneShellState,
    compact: bool,
    t: &Theme,
    on_submit: impl Fn(&mut RuneShellState, &mut rune::Tx) + 'static,
) -> El {
    text_input(&s.setup_first_task.edit, text_style(Type::COMPOSER_LARGE))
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
                &mut st.setup_first_task.edit
            }))
            .on_input_change(|state: &mut RuneShellState, _tx| {
                // An edit must disarm the launch before clone/catalog replies.
                state.update_workspace(|_| ((), Vec::new()));
            })
            .on_submit(on_submit)
}

fn ready(s: &RuneShellState, compact: bool, t: &Theme) -> El {
    let (clones, model_name) = s.with_workspace(|ws| {
        let clones = ws.setup.clones.clone();
        let models = &ws.synced.catalog.models;
        let model = models
            .access
            .signed_in
            .then(|| models.default_for("coder").model)
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "no model yet".to_owned());
        (clones, model)
    });

    let mut out = col().w_full().min_w(0.0).child(headline(
        "Start your first run",
        "Describe a task.",
        compact,
        t,
    ));

    if !clones.is_empty() {
        out = out.child(clone_progress(clones, t));
    }

    let first_input =
        first_task_field(s, compact, t, |state, _| submit_first_run(state));

    let start_btn =
        pieces::btn("Start run", BtnKind::Primary, BtnSize::Medium, t)
            .key("first-run")
            .motion(tok::motion::SNAPPY)
            .on_press(submit_first_run);

    let composer = pieces::composer_shell(
        first_input,
        pieces::with_sentence(
            vec![
                Phrase::Said("with".to_owned()),
                Phrase::Word(pieces::word(model_name, t)),
            ],
            t,
        ),
        Vec::new(),
        vec![start_btn],
        ComposerLook::New,
        t,
    );

    let skip_to_app =
        pieces::btn("Skip to app", BtnKind::Ghost, BtnSize::Medium, t)
            .key("setup-ready-skip")
            .on_press(|state: &mut RuneShellState| {
                state.update_workspace(|ws| {
                    let events = ws.finish_setup();
                    ((), events)
                });
            });

    if let Some(waiting) = first_run_waiting(s) {
        out = out.child(
            text(waiting)
                .key("first-run-waiting")
                .font(text_style(Type::CAPTION))
                .color(t.muted)
                .wrap()
                .mt(sp(7.0)),
        );
    }
    out.child(el().w_full().mt(sp(7.0)).child(composer)).child(
        row()
            .w_full()
            .min_w(0.0)
            .mt(sp(3.0))
            .center_y()
            .justify_between()
            .gap(sp(4.0))
            .child(
                row()
                    .center_y()
                    .gap(sp(1.5))
                    .child(pieces::kbd("⏎", t))
                    .child(
                        text("to start")
                            .font(text_style(Type::CAPTION))
                            .color(t.dim),
                    ),
            )
            .child(skip_to_app),
    )
}

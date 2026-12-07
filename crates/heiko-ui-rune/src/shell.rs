//! Responsive Rune application shell: rail-and-tree sidebar (Desktop/Narrow),
//! top breadcrumb bar, optional right inspector (Desktop), single-column phone
//! layout with bottom tab bar and slide-over drawer, and `Ctrl+K` search overlay.

use heiko_ui_data::theme::{Palette, Type, radius, size};
use rune::{
    Cx,
    El,
    Key,
    KeyEvent,
    ScrollSpec,
    Tx,
    col,
    edit_access,
    el,
    hairline,
    row,
    text,
    text_input,
};

use crate::{
    screens::{color, inspector_panel, render_screen, sp, text_style},
    state::{RunStatus, RuneShellState, ShellAction, ShellLayout, ShellRoute},
};

/// Top-level Rune view function for Heiko's shell.
pub fn view(s: &RuneShellState, cx: &mut Cx<RuneShellState>) -> El {
    let p = Palette::HEIKO;
    let (width, height) = cx.window_size();
    let layout = ShellLayout::from_width(width);
    cx.foreground(color(p.text));

    let base = if layout.is_phone() {
        phone_shell(s, layout)
    } else {
        desktop_shell(s, layout)
    };

    let mut root = el()
        .key("shell-root")
        .w_full()
        .h_full()
        .fill(color(p.panel))
        .child(base);

    if layout.is_phone() && s.phone_drawer_open {
        root = root.child(phone_drawer_overlay(s, width, height));
    }

    if s.search_open {
        root = root.child(search_palette_overlay(s, width, height));
    }

    root
}

/// Global keyboard shortcuts (`Ctrl+K` search, `Escape` close overlays, `Alt+Left` back).
pub fn handle_key(s: &mut RuneShellState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    if ev.is_command('k')
        || ((ev.mods.ctrl || ev.mods.cmd)
            && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case("k")))
    {
        s.apply(ShellAction::ToggleSearch);
        return true;
    }
    match &ev.key {
        Key::Escape => {
            if s.search_open {
                s.apply(ShellAction::CloseSearch);
                return true;
            }
            if s.phone_drawer_open {
                s.apply(ShellAction::ClosePhoneDrawer);
                return true;
            }
            false
        }
        Key::Left if ev.mods.alt => {
            s.apply(ShellAction::GoBack);
            true
        }
        _ => false,
    }
}

fn desktop_shell(s: &RuneShellState, layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    let mut shell = row()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(color(p.panel))
        .child(sidebar(s, size::SIDEBAR, false));

    let content_panel = col()
        .key("shell-content")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .padding(sp(2.0))
        .child(
            col()
                .w_full()
                .h_full()
                .min_w(0.0)
                .min_h(0.0)
                .fill(color(p.bg))
                .radius(radius::LARGE)
                .border(size::LINE, color(p.border))
                .clip_rounded(radius::LARGE)
                .child(breadcrumb_bar(s, layout))
                .child(
                    el().w_full()
                        .grow(1.0)
                        .min_w(0.0)
                        .min_h(0.0)
                        .child(render_screen(s, layout)),
                ),
        );

    shell = shell.child(content_panel);

    if layout.allows_inspector() && s.inspector_open {
        shell = shell.child(inspector_panel(s));
    }

    shell
}

fn phone_shell(s: &RuneShellState, layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(color(p.bg))
        .child(phone_header(s))
        .child(
            el().key("phone-content")
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .child(render_screen(s, layout)),
        )
        .child(phone_tab_bar(s))
}

fn breadcrumb_bar(s: &RuneShellState, layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    let has_back = !s.back_stack.is_empty();
    let project_label =
        s.selected_project.as_deref().unwrap_or("heiko").to_owned();
    let route_label = match &s.route {
        ShellRoute::Run(id) => s
            .runs
            .iter()
            .find(|r| &r.id == id)
            .map(|r| r.title.clone())
            .unwrap_or_else(|| id.clone()),
        other => other.title().to_owned(),
    };

    let mut right = row().items_center().gap(sp(2.0));
    if layout.allows_inspector() {
        let label = if s.inspector_open {
            "Hide inspector"
        } else {
            "Inspector"
        };
        right = right.child(
            el().key("btn-inspector")
                .role("button")
                .label(label)
                .focusable(true)
                .h(size::BUTTON_SMALL)
                .px(sp(2.5))
                .center()
                .radius(radius::CONTROL)
                .fill(if s.inspector_open {
                    color(p.raised)
                } else {
                    color(p.card)
                })
                .border(size::LINE, color(p.border))
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::ToggleInspector);
                })
                .child(
                    text(label)
                        .font(text_style(Type::LABEL))
                        .color(color(p.text_soft)),
                ),
        );
    }

    row()
        .key("shell-topbar")
        .w_full()
        .h(size::TOP_BAR)
        .min_w(0.0)
        .px(sp(4.0))
        .items_center()
        .justify_between()
        .gap(sp(2.0))
        .border_sides([0.0, 0.0, 0.0, size::LINE], color(p.hairline))
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .items_center()
                .gap(sp(2.0))
                .child(
                    el().key("btn-back")
                        .role("button")
                        .label("Back")
                        .focusable(true)
                        .disabled(!has_back)
                        .h(size::BUTTON_SMALL)
                        .px(sp(2.0))
                        .center()
                        .radius(radius::CONTROL)
                        .fill(color(p.card))
                        .border(size::LINE, color(p.border))
                        .on_press(|state: &mut RuneShellState| {
                            state.apply(ShellAction::GoBack);
                        })
                        .child(
                            text("Back").font(text_style(Type::LABEL)).color(
                                if has_back {
                                    color(p.text_soft)
                                } else {
                                    color(p.dim)
                                },
                            ),
                        ),
                )
                .child(
                    text(format!("{project_label} / {route_label}"))
                        .font(text_style(Type::CONTROL))
                        .color(color(p.text))
                        .truncate(),
                ),
        )
        .child(right)
}

fn sidebar(s: &RuneShellState, width: f32, in_drawer: bool) -> El {
    let p = Palette::HEIKO;
    let key_prefix = if in_drawer { "drawer-" } else { "" };

    let brand = row()
        .w_full()
        .h(size::BRAND_ROW)
        .min_w(0.0)
        .items_center()
        .justify_between()
        .gap(sp(2.0))
        .child(
            text("heiko")
                .font(text_style(Type::BRAND))
                .color(color(p.bright)),
        )
        .child(
            el().key(format!("{key_prefix}btn-search"))
                .role("button")
                .label("Search")
                .focusable(true)
                .h(size::BUTTON_SMALL)
                .px(sp(2.0))
                .center()
                .radius(radius::CONTROL)
                .fill(color(p.card))
                .border(size::LINE, color(p.border))
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::OpenSearch);
                })
                .child(
                    text("Ctrl+K")
                        .font(text_style(Type::COUNT))
                        .color(color(p.muted)),
                ),
        );

    let mut projects_col = col().w_full().min_w(0.0).gap(sp(1.0)).child(
        text("Projects")
            .font(text_style(Type::MICRO))
            .color(color(p.dim)),
    );
    for proj in &s.projects {
        let proj_id = proj.id.clone();
        let selected = s.selected_project.as_deref() == Some(proj.id.as_str());
        let mark = color(p.mark(&proj.name));
        let letter = proj
            .name
            .chars()
            .next()
            .map(|c| c.to_ascii_uppercase().to_string())
            .unwrap_or_else(|| "P".to_owned());
        projects_col = projects_col.child(
            row()
                .key(format!("{key_prefix}project-{}", proj.id))
                .role("button")
                .label(proj.name.clone())
                .focusable(true)
                .w_full()
                .h(size::ROW)
                .min_w(0.0)
                .px(sp(2.0))
                .items_center()
                .justify_between()
                .gap(sp(2.0))
                .radius(radius::SELECTED)
                .fill(if selected {
                    color(p.selected)
                } else {
                    rune::Color::TRANSPARENT
                })
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::SelectProject(proj_id.clone()));
                })
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .items_center()
                        .gap(sp(2.0))
                        .child(
                            el().size(size::SQUARE, size::SQUARE)
                                .center()
                                .radius(radius::SMALL)
                                .fill(mark)
                                .child(
                                    text(letter)
                                        .font(text_style(Type::SQUARE))
                                        .color(color(p.roles.on_primary)),
                                ),
                        )
                        .child(
                            text(&proj.name)
                                .font(text_style(Type::CONTROL))
                                .color(if selected {
                                    color(p.bright)
                                } else {
                                    color(p.text_soft)
                                })
                                .truncate(),
                        ),
                )
                .child(
                    text(proj.active_runs.to_string())
                        .font(text_style(Type::COUNT))
                        .color(color(p.dim)),
                ),
        );
    }

    let attention = s.attention_count();
    let primary_nav = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(1.0))
        .child(nav_row(
            format!("{key_prefix}nav-inbox"),
            "Inbox",
            s.route == ShellRoute::Inbox,
            (attention > 0).then(|| attention.to_string()),
            ShellRoute::Inbox,
        ))
        .child(nav_row(
            format!("{key_prefix}nav-new-run"),
            "New run",
            s.route == ShellRoute::NewRun,
            None,
            ShellRoute::NewRun,
        ));

    let mut runs_col = col().w_full().min_w(0.0).gap(sp(1.0)).child(
        text("Runs")
            .font(text_style(Type::MICRO))
            .color(color(p.dim)),
    );
    for run in &s.runs {
        let run_id = run.id.clone();
        let active = s.route == ShellRoute::Run(run.id.clone());
        let dot_color = match run.status {
            RunStatus::Running => color(p.roles.live),
            RunStatus::Waiting => color(p.roles.waiting),
            RunStatus::Failed => color(p.red),
            RunStatus::Done | RunStatus::Stopped => color(p.dim),
        };
        let mut run_row = row()
            .key(format!("{key_prefix}nav-run-{}", run.id))
            .role("button")
            .label(run.title.clone())
            .focusable(true)
            .w_full()
            .h(size::ROW)
            .min_w(0.0)
            .px(sp(2.0))
            .items_center()
            .justify_between()
            .gap(sp(2.0))
            .radius(radius::SELECTED)
            .fill(if active {
                color(p.selected)
            } else {
                rune::Color::TRANSPARENT
            })
            .on_press(move |state: &mut RuneShellState| {
                state.apply(ShellAction::Navigate(ShellRoute::Run(
                    run_id.clone(),
                )));
            })
            .child(
                row()
                    .grow(1.0)
                    .min_w(0.0)
                    .items_center()
                    .gap(sp(2.0))
                    .child(
                        el().size(size::DOT, size::DOT)
                            .radius(radius::FULL)
                            .fill(dot_color),
                    )
                    .child(
                        text(&run.title)
                            .font(text_style(Type::CONTROL))
                            .color(if active {
                                color(p.bright)
                            } else {
                                color(p.text_soft)
                            })
                            .truncate(),
                    ),
            );
        if run.needs_attention {
            run_row = run_row.child(
                el().size(size::DOT, size::DOT)
                    .radius(radius::FULL)
                    .fill(color(p.accent_text)),
            );
        }
        runs_col = runs_col.child(run_row);
    }

    let bottom_nav = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(1.0))
        .child(hairline(color(p.hairline)).w_full())
        .child(nav_row(
            format!("{key_prefix}nav-history"),
            "History",
            s.route == ShellRoute::History,
            None,
            ShellRoute::History,
        ))
        .child(nav_row(
            format!("{key_prefix}nav-plugins"),
            "Plugins",
            s.route == ShellRoute::Plugins,
            None,
            ShellRoute::Plugins,
        ))
        .child(nav_row(
            format!("{key_prefix}nav-models"),
            "Models",
            s.route == ShellRoute::Models,
            None,
            ShellRoute::Models,
        ))
        .child(nav_row(
            format!("{key_prefix}nav-repositories"),
            "Repositories",
            s.route == ShellRoute::Repositories,
            None,
            ShellRoute::Repositories,
        ))
        .child(nav_row(
            format!("{key_prefix}nav-setup"),
            "Setup",
            s.route == ShellRoute::Setup,
            None,
            ShellRoute::Setup,
        ))
        .child(nav_row(
            format!("{key_prefix}nav-pairing"),
            "Pairing",
            s.route == ShellRoute::Pairing,
            None,
            ShellRoute::Pairing,
        ));

    col()
        .key(if in_drawer {
            "phone-drawer-panel"
        } else {
            "shell-sidebar"
        })
        .w(width)
        .h_full()
        .shrink_by(0.0)
        .padding(sp(3.0))
        .gap(sp(3.0))
        .fill(color(p.panel))
        .child(brand)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .gap(sp(3.0))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(projects_col)
                .child(primary_nav)
                .child(runs_col),
        )
        .child(bottom_nav)
}

fn nav_row(
    key: String,
    label: &'static str,
    active: bool,
    badge: Option<String>,
    target: ShellRoute,
) -> El {
    let p = Palette::HEIKO;
    let mut item = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .w_full()
        .h(size::ROW)
        .min_w(0.0)
        .px(sp(2.0))
        .items_center()
        .justify_between()
        .gap(sp(2.0))
        .radius(radius::SELECTED)
        .fill(if active {
            color(p.selected)
        } else {
            rune::Color::TRANSPARENT
        })
        .on_press(move |state: &mut RuneShellState| {
            state.apply(ShellAction::Navigate(target.clone()));
        })
        .child(
            text(label)
                .font(text_style(Type::CONTROL))
                .color(if active {
                    color(p.bright)
                } else {
                    color(p.text_soft)
                })
                .truncate(),
        );

    if let Some(count) = badge {
        item = item.child(
            el().min_w(size::BADGE_MIN)
                .h(size::BADGE)
                .px(sp(1.5))
                .center()
                .radius(radius::SMALL)
                .fill(color(p.accent_soft))
                .child(
                    text(count)
                        .font(text_style(Type::COUNT))
                        .color(color(p.accent_text)),
                ),
        );
    }

    item
}

fn phone_header(s: &RuneShellState) -> El {
    let p = Palette::HEIKO;
    let has_back = !s.back_stack.is_empty();
    let left_btn = if has_back {
        el().key("btn-back")
            .role("button")
            .label("Back")
            .focusable(true)
            .h(size::ICON_BUTTON_TOUCH)
            .px(sp(2.5))
            .center()
            .radius(radius::CONTROL)
            .fill(color(p.card))
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::GoBack);
            })
            .child(
                text("Back")
                    .font(text_style(Type::CONTROL))
                    .color(color(p.text)),
            )
    } else {
        el().key("phone-drawer-btn")
            .role("button")
            .label("Menu")
            .focusable(true)
            .h(size::ICON_BUTTON_TOUCH)
            .px(sp(2.5))
            .center()
            .radius(radius::CONTROL)
            .fill(color(p.card))
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::TogglePhoneDrawer);
            })
            .child(
                text("Menu")
                    .font(text_style(Type::CONTROL))
                    .color(color(p.text)),
            )
    };

    row()
        .key("phone-header")
        .w_full()
        .h(size::PHONE_TOP)
        .min_w(0.0)
        .px(sp(3.0))
        .items_center()
        .justify_between()
        .gap(sp(2.0))
        .fill(color(p.panel))
        .border_sides([0.0, 0.0, 0.0, size::LINE], color(p.hairline))
        .child(left_btn)
        .child(
            text(s.route.title())
                .font(text_style(Type::PHONE_BAR))
                .color(color(p.bright))
                .truncate(),
        )
        .child(
            el().key("btn-search")
                .role("button")
                .label("Search")
                .focusable(true)
                .h(size::ICON_BUTTON_TOUCH)
                .px(sp(2.5))
                .center()
                .radius(radius::CONTROL)
                .fill(color(p.card))
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::OpenSearch);
                })
                .child(
                    text("Find")
                        .font(text_style(Type::CONTROL))
                        .color(color(p.text_soft)),
                ),
        )
}

fn phone_tab_bar(s: &RuneShellState) -> El {
    let p = Palette::HEIKO;
    let active_run_route = s
        .runs
        .first()
        .map(|r| ShellRoute::Run(r.id.clone()))
        .unwrap_or(ShellRoute::History);

    row()
        .key("phone-tabbar")
        .w_full()
        .h(size::PHONE_NAV)
        .min_w(0.0)
        .px(sp(2.0))
        .items_center()
        .justify_between()
        .gap(sp(1.0))
        .fill(color(p.panel))
        .border_sides([0.0, size::LINE, 0.0, 0.0], color(p.hairline))
        .child(phone_tab(
            "tab-inbox",
            "Inbox",
            s.route == ShellRoute::Inbox,
            ShellAction::Navigate(ShellRoute::Inbox),
        ))
        .child(phone_tab(
            "tab-new-run",
            "New",
            s.route == ShellRoute::NewRun,
            ShellAction::Navigate(ShellRoute::NewRun),
        ))
        .child(phone_tab(
            "tab-runs",
            "Runs",
            matches!(s.route, ShellRoute::Run(_) | ShellRoute::History),
            ShellAction::Navigate(active_run_route),
        ))
        .child(phone_tab(
            "tab-more",
            "More",
            s.phone_drawer_open,
            ShellAction::TogglePhoneDrawer,
        ))
}

fn phone_tab(
    key: &'static str,
    label: &'static str,
    active: bool,
    action: ShellAction,
) -> El {
    let p = Palette::HEIKO;
    el().key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .h(size::TOUCH)
        .center()
        .radius(radius::CONTROL)
        .fill(if active {
            color(p.selected)
        } else {
            rune::Color::TRANSPARENT
        })
        .on_press(move |state: &mut RuneShellState| {
            state.apply(action.clone());
        })
        .child(
            text(label)
                .font(text_style(Type::NAV))
                .color(if active {
                    color(p.accent_text)
                } else {
                    color(p.muted)
                })
                .truncate(),
        )
}

fn phone_drawer_overlay(s: &RuneShellState, width: f32, height: f32) -> El {
    let p = Palette::HEIKO;
    let drawer_w = (width * 0.82).clamp(200.0, 280.0).min(width);
    row()
        .key("phone-drawer")
        .absolute(0.0, 0.0)
        .w(width)
        .h(height)
        .raise()
        .fill(color(p.scrim))
        .child(sidebar(s, drawer_w, true))
        .child(
            el().key("phone-drawer-scrim")
                .grow(1.0)
                .h_full()
                .min_w(0.0)
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::ClosePhoneDrawer);
                }),
        )
}

fn search_palette_overlay(s: &RuneShellState, width: f32, height: f32) -> El {
    let p = Palette::HEIKO;
    let query = s.search_input.text.trim().to_ascii_lowercase();
    let modal_w = (width - sp(8.0)).clamp(240.0, 520.0).min(width);

    let routes: &[(&str, ShellRoute)] = &[
        ("Inbox", ShellRoute::Inbox),
        ("New run", ShellRoute::NewRun),
        ("History", ShellRoute::History),
        ("Models", ShellRoute::Models),
        ("Plugins", ShellRoute::Plugins),
        ("Repositories", ShellRoute::Repositories),
        ("Setup", ShellRoute::Setup),
        ("Pairing", ShellRoute::Pairing),
    ];

    let mut results = col().w_full().min_w(0.0).gap(sp(1.0));
    for (title, route) in routes {
        if query.is_empty() || title.to_ascii_lowercase().contains(&query) {
            let target = route.clone();
            results = results.child(
                row()
                    .key(format!("search-route-{}", route.slug()))
                    .role("button")
                    .label(*title)
                    .focusable(true)
                    .w_full()
                    .h(size::MENU_ROW)
                    .min_w(0.0)
                    .px(sp(2.5))
                    .items_center()
                    .justify_between()
                    .radius(radius::CONTROL)
                    .fill(color(p.card))
                    .on_press(move |state: &mut RuneShellState| {
                        state.apply(ShellAction::Navigate(target.clone()));
                    })
                    .child(
                        text(*title)
                            .font(text_style(Type::CONTROL))
                            .color(color(p.text))
                            .truncate(),
                    )
                    .child(
                        text("screen")
                            .font(text_style(Type::MICRO))
                            .color(color(p.dim)),
                    ),
            );
        }
    }

    for run in &s.runs {
        if query.is_empty() || run.title.to_ascii_lowercase().contains(&query) {
            let target = ShellRoute::Run(run.id.clone());
            results = results.child(
                row()
                    .key(format!("search-run-{}", run.id))
                    .role("button")
                    .label(run.title.clone())
                    .focusable(true)
                    .w_full()
                    .h(size::MENU_ROW)
                    .min_w(0.0)
                    .px(sp(2.5))
                    .items_center()
                    .justify_between()
                    .gap(sp(2.0))
                    .radius(radius::CONTROL)
                    .fill(color(p.card))
                    .on_press(move |state: &mut RuneShellState| {
                        state.apply(ShellAction::Navigate(target.clone()));
                    })
                    .child(
                        text(&run.title)
                            .font(text_style(Type::CONTROL))
                            .color(color(p.text))
                            .truncate(),
                    )
                    .child(
                        text(run.status.label())
                            .font(text_style(Type::MICRO))
                            .color(color(p.muted)),
                    ),
            );
        }
    }

    let modal = col()
        .key("search-palette-dialog")
        .w(modal_w)
        .max_h((height - size::DIALOG_TOP - sp(8.0)).max(200.0))
        .padding(sp(3.5))
        .gap(sp(3.0))
        .radius(radius::LARGE)
        .fill(color(p.panel))
        .border(size::LINE, color(p.border_strong))
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .items_center()
                .justify_between()
                .gap(sp(2.0))
                .child(
                    text_input(&s.search_input, text_style(Type::BODY))
                        .key("search-input")
                        .label("Search")
                        .single_line()
                        .grow(1.0)
                        .min_w(0.0)
                        .color(color(p.text))
                        .placeholder("Jump to a screen or run", color(p.dim))
                        .on_edit(edit_access(|state: &mut RuneShellState| {
                            &mut state.search_input
                        })),
                )
                .child(
                    el().key("search-close")
                        .role("button")
                        .label("Close")
                        .focusable(true)
                        .h(size::BUTTON_SMALL)
                        .px(sp(2.0))
                        .center()
                        .radius(radius::CONTROL)
                        .fill(color(p.card))
                        .on_press(|state: &mut RuneShellState| {
                            state.apply(ShellAction::CloseSearch);
                        })
                        .child(
                            text("Esc")
                                .font(text_style(Type::COUNT))
                                .color(color(p.muted)),
                        ),
                ),
        )
        .child(hairline(color(p.hairline)).w_full())
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(results),
        );

    col()
        .key("search-palette")
        .absolute(0.0, 0.0)
        .w(width)
        .h(height)
        .pt(size::DIALOG_TOP)
        .items_center()
        .raise()
        .fill(color(p.scrim))
        .on_background_press(|state: &mut RuneShellState| {
            state.apply(ShellAction::CloseSearch);
        })
        .child(modal)
}

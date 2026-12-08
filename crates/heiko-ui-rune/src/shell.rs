//! Responsive Rune application shell matching Heiko's flat-printed ADR 0075
//! design language: rail-and-tree sidebar (Desktop/Narrow), single rounded
//! content panel with breadcrumb bar and embedded right inspector (Desktop),
//! single-column phone layout with bottom tab bar and slide-over drawer, and
//! `Ctrl+K` search overlay — all with Rune's `tok::motion::SNAPPY` springs.

use heiko_ui_kit_rune::{
    assets::{Icon, State, icon},
    pieces::{self, SquareLook},
    theme::{IconSize, Theme, Type, radius, size, sp, text_style},
};
use heiko_ui_plugin::points::{self, AtApp, AtProject};
use heiko_ui_state::route::{IssuesView, Route};
use rune::{
    Color,
    Cursor,
    Cx,
    El,
    Key,
    KeyEvent,
    ScrollSpec,
    Transition,
    Tx,
    col,
    edit_access,
    el,
    hairline,
    row,
    spacer,
    text,
    text_input,
    tok,
};

use crate::{
    plugins::{contributions_by, link_to_route, plugin_setup_meta},
    screens::{inspector_panel, render_screen, run_state},
    setup_screen::render_setup_shell,
    state::{RunSummary, RuneShellState, ShellAction, ShellLayout, ShellRoute},
};

/// Top-level Rune view function for Heiko's shell.
pub fn view(s: &RuneShellState, cx: &mut Cx<RuneShellState>) -> El {
    let t = Theme::heiko();
    let (width, height) = cx.window_size();
    let effective_width = if s.phone_preview { 390.0 } else { width };
    let layout = ShellLayout::from_width(effective_width);
    cx.foreground(t.text);

    let ws_route = s
        .workspace_backed
        .then(|| s.with_workspace(|ws| ws.route().clone()));

    let base = if let Some(Route::Setup(step)) = ws_route {
        render_setup_shell(s, step, layout.is_phone(), &t)
    } else if layout.is_phone() {
        phone_shell(s, layout, &t)
    } else {
        desktop_shell(s, layout, &t)
    };

    if s.phone_preview {
        let mut phone_frame = el()
            .key("phone-preview-frame")
            .w(390.0)
            .h(844.0)
            .radius(radius::LARGE)
            .border(size::LINE, t.border_strong)
            .fill(t.bg)
            .child(base);
        if s.overlay.is_phone_drawer() {
            phone_frame =
                phone_frame.child(phone_drawer_overlay(s, 390.0, 844.0, &t));
        }
        if s.overlay.is_search() {
            phone_frame =
                phone_frame.child(search_palette_overlay(s, 390.0, 844.0, &t));
        }
        return col()
            .key("shell-root")
            .w_full()
            .h_full()
            .center()
            .fill(t.panel)
            .child(phone_frame);
    }

    let [safe_top, safe_right, safe_bottom, safe_left] = cx.safe_area();
    let safe_bottom = safe_bottom.max(cx.keyboard_inset());

    let mut root = el()
        .key("shell-root")
        .w_full()
        .h_full()
        .pt(safe_top)
        .pr(safe_right)
        .pb(safe_bottom)
        .pl(safe_left)
        .fill(t.panel)
        .child(base);

    if layout.is_phone() && s.overlay.is_phone_drawer() {
        root = root.child(phone_drawer_overlay(s, width, height, &t));
    }

    if s.overlay.is_search() {
        root = root.child(search_palette_overlay(s, width, height, &t));
    }

    root
}

/// Global keyboard shortcuts (`Ctrl+K` search, `Ctrl+N` new run, `Escape` close overlays, `Alt+Left` back).
pub fn handle_key(s: &mut RuneShellState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    if ev.is_command('k')
        || ((ev.mods.ctrl || ev.mods.cmd)
            && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case("k")))
    {
        s.apply(ShellAction::ToggleSearch);
        return true;
    }
    if ev.is_command('n')
        || ((ev.mods.ctrl || ev.mods.cmd)
            && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case("n")))
    {
        s.apply(ShellAction::Navigate(ShellRoute::NewRun));
        return true;
    }
    match &ev.key {
        Key::Escape => {
            if s.composer_popover.is_open()
                || s.overlay != crate::machines::ShellOverlay::None
            {
                s.apply(ShellAction::DismissTopOverlay);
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

fn desktop_shell(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
    let is_inbox = if s.workspace_backed {
        s.with_workspace(|ws| matches!(ws.route(), Route::Inbox { .. }))
    } else {
        s.route == ShellRoute::Inbox
    };
    let is_run_route = if s.workspace_backed {
        s.with_workspace(|ws| matches!(ws.route(), Route::Run(_)))
    } else {
        matches!(s.route, ShellRoute::Run(_))
    };
    let content_inner = if is_inbox {
        el().w_full()
            .grow(1.0)
            .min_w(0.0)
            .min_h(0.0)
            .child(render_screen(s, layout))
    } else {
        let mut body_row =
            row().w_full().grow(1.0).min_w(0.0).min_h(0.0).child(
                el().grow(1.0)
                    .h_full()
                    .min_w(0.0)
                    .min_h(0.0)
                    .child(render_screen(s, layout)),
            );

        if layout.allows_inspector()
            && s.inspector_open
            && ((!s.workspace_backed && s.route != ShellRoute::NewRun)
                || is_run_route)
        {
            body_row = body_row.child(
                inspector_panel(s)
                    .motion(tok::motion::SNAPPY)
                    .transition(Transition::opacity()),
            );
        }

        col()
            .w_full()
            .h_full()
            .min_w(0.0)
            .min_h(0.0)
            .child(breadcrumb_bar(s, layout, t))
            .child(body_row)
    };

    let content_panel = pieces::content_panel(t)
        .key("shell-content")
        .h_full()
        .child(content_inner);

    row()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.panel)
        .child(sidebar(s, size::SIDEBAR, false, t))
        .child(content_panel)
}

fn phone_shell(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.bg)
        .child(phone_header(s, t))
        .child(
            el().key("phone-content")
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .child(render_screen(s, layout)),
        )
        .child(phone_tab_bar(s, t))
}

fn breadcrumb_bar(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
    let project_label = s
        .selected_project
        .as_deref()
        .and_then(|id| s.projects.iter().find(|p| p.id == id))
        .map(|p| p.name.clone())
        .or_else(|| s.selected_project.clone())
        .unwrap_or_else(|| "heiko".to_owned());

    let route_label = match &s.route {
        ShellRoute::Run(id) => s
            .runs
            .iter()
            .find(|r| &r.id == id)
            .map(|r| r.title.clone())
            .unwrap_or_else(|| id.clone()),
        other => other.title().to_owned(),
    };

    let mut actions: Vec<El> = Vec::new();
    let is_run = matches!(s.route, ShellRoute::Run(_));

    if layout.allows_inspector() && s.route != ShellRoute::NewRun {
        actions.push(
            top_bar_action(
                "btn-inspector",
                "Details",
                if s.inspector_open {
                    t.text
                } else {
                    t.text_soft
                },
                t,
            )
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::ToggleInspector);
            }),
        );
    }

    if is_run {
        actions.push(
            top_bar_action("btn-fork", "Fork", t.text_soft, t).on_press(
                |state: &mut RuneShellState| {
                    state.apply(ShellAction::ForkActiveRun);
                },
            ),
        );
        actions.push(
            top_bar_action("run-stop-btn", "Cancel the run", t.text_soft, t)
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::StopActiveRun);
                }),
        );
    }

    let mut bar = pieces::top_bar(t)
        .key("shell-topbar")
        .min_w(0.0)
        .justify_between()
        .child(pieces::crumbs(None, &[project_label, route_label], t));

    if !actions.is_empty() {
        bar = bar.child(pieces::bar_actions(actions));
    }
    bar
}

fn top_bar_action(
    key: &'static str,
    label: &'static str,
    ink: Color,
    t: &Theme,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .center_y()
        .h(size::BUTTON_SMALL)
        .px(sp(2.0))
        .radius(radius::CONTROL)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .motion(tok::motion::SNAPPY)
        .child(text(label).font(text_style(Type::CONTROL)).color(ink))
}

fn project_initials(name: &str, used_first_letters: &[char]) -> String {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return "P".to_owned();
    };
    let upper = first.to_ascii_uppercase();
    if used_first_letters.contains(&upper)
        && let Some(second) = chars.next()
    {
        return format!("{upper}{}", second.to_ascii_lowercase());
    }
    upper.to_string()
}

fn sidebar(s: &RuneShellState, width: f32, in_drawer: bool, t: &Theme) -> El {
    let key_prefix = if in_drawer { "drawer-" } else { "" };

    // 1. Brand header: violet `=` mark + `heiko` wordmark (no Ctrl+K pill).
    let brand_el = pieces::brand(t);

    // 2. Compact project switcher row: `[H] heiko-agent   [D] [Ho] [+]`
    let current_project = s
        .selected_project
        .as_deref()
        .and_then(|id| s.projects.iter().find(|p| p.id == id))
        .or_else(|| s.projects.first());

    let mut used_letters: Vec<char> = Vec::new();
    let mut project_row = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(1.5))
        .h(size::ROW)
        .px(sp(1.0))
        .mb(sp(1.5));

    if let Some(cur) = current_project {
        let cur_initials = project_initials(&cur.name, &used_letters);
        if let Some(ch) = cur.name.chars().next() {
            used_letters.push(ch.to_ascii_uppercase());
        }
        let cur_id = cur.id.clone();
        project_row = project_row.child(
            row()
                .key(format!("{key_prefix}project-{}", cur.id))
                .role("button")
                .label(cur.name.clone())
                .focusable(true)
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .gap(sp(2.0))
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::SelectProject(cur_id.clone()));
                })
                .child(pieces::project_square(
                    cur_initials,
                    SquareLook::Current,
                    t,
                ))
                .child(
                    text(&cur.name)
                        .font(text_style(Type::CONTROL))
                        .color(t.text)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        );
    }

    for proj in &s.projects {
        if current_project.is_some_and(|c| c.id == proj.id) {
            continue;
        }
        let initials = project_initials(&proj.name, &used_letters);
        if let Some(ch) = proj.name.chars().next() {
            used_letters.push(ch.to_ascii_uppercase());
        }
        let proj_id = proj.id.clone();
        project_row = project_row.child(
            pieces::project_square(initials, SquareLook::Dim, t)
                .key(format!("{key_prefix}project-{}", proj.id))
                .role("button")
                .label(proj.name.clone())
                .focusable(true)
                .cursor(Cursor::Pointer)
                .hover_fill(t.border_strong)
                .motion(tok::motion::SNAPPY)
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::SelectProject(proj_id.clone()));
                }),
        );
    }

    // Trailing `+` square button on the project switcher row.
    project_row = project_row.child(
        row()
            .key(format!("{key_prefix}btn-add-project"))
            .role("button")
            .label("Add project")
            .focusable(true)
            .center()
            .size(size::SQUARE, size::SQUARE)
            .radius(radius::TAG)
            .fill(t.raised)
            .hover_fill(t.border_strong)
            .cursor(Cursor::Pointer)
            .motion(tok::motion::SNAPPY)
            .on_press(|state: &mut RuneShellState| {
                if state.workspace_backed {
                    let meta = plugin_setup_meta(state);
                    state.update_workspace(|ws| {
                        let events = ws.new_project(&meta);
                        ((), events)
                    });
                } else {
                    state
                        .apply(ShellAction::Navigate(ShellRoute::Repositories));
                }
            })
            .child(icon(Icon::Plus, IconSize::SMALL, t.text_soft)),
    );

    // 3. Quick rows: `+ New run [ctrl n]`, `Search [ctrl k]`, `Inbox [count]`
    let attention = s.attention_count();
    let quick_rows = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(0.5))
        .child(
            pieces::side_row(
                Some(icon(Icon::Plus, IconSize::BASE, t.dim)),
                "New run",
                Some(pieces::kbd("ctrl n", t)),
                s.route == ShellRoute::NewRun,
                t,
            )
            .key(format!("{key_prefix}nav-new-run"))
            .role("button")
            .label("New run")
            .focusable(true)
            .motion(tok::motion::SNAPPY)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::Navigate(ShellRoute::NewRun));
            }),
        )
        .child(
            pieces::side_row(
                Some(icon(Icon::Search, IconSize::BASE, t.dim)),
                "Search",
                Some(pieces::kbd("ctrl k", t)),
                s.overlay.is_search(),
                t,
            )
            .key(format!("{key_prefix}btn-search"))
            .role("button")
            .label("Search")
            .focusable(true)
            .motion(tok::motion::SNAPPY)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::OpenSearch);
            }),
        )
        .child(
            pieces::side_row(
                None,
                "Inbox",
                (attention > 0)
                    .then(|| pieces::badge(attention.to_string(), true, t)),
                s.route == ShellRoute::Inbox,
                t,
            )
            .key(format!("{key_prefix}nav-inbox"))
            .role("button")
            .label("Inbox")
            .focusable(true)
            .motion(tok::motion::SNAPPY)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::Navigate(ShellRoute::Inbox));
            }),
        );

    // 4. `Runs` rail-and-tree section with colored SVG status marks.
    let runs_section = render_runs_tree(s, key_prefix, t);

    // 5. `Project` section with right-aligned dim counts.
    let repo_count = s.repositories.len();
    let project_section = if s.workspace_backed {
        let mut sec = col().w_full().min_w(0.0);
        if let Some(proj_id) = s.selected_project.clone() {
            let ws_route = s.with_workspace(|ws| ws.route().clone());
            sec = sec
                .child(pieces::side_section("Project", t))
                .child(sidebar_nav_item(
                    format!("{key_prefix}nav-repositories"),
                    "Repositories",
                    (repo_count > 0)
                        .then(|| pieces::row_meta(repo_count.to_string(), t)),
                    ws_route == Route::Repositories,
                    ShellRoute::Repositories,
                    t,
                ))
                .child(
                    pieces::side_row(
                        None,
                        "Issues",
                        None,
                        matches!(
                            ws_route,
                            Route::Issues { .. } | Route::Issue { .. }
                        ),
                        t,
                    )
                    .key(format!("{key_prefix}nav-issues"))
                    .role("button")
                    .label("Issues")
                    .focusable(true)
                    .motion(tok::motion::SNAPPY)
                    .on_press(
                        |state: &mut RuneShellState| {
                            state.navigate_workspace(Route::Issues {
                                view: IssuesView::Board,
                                column: None,
                                filters: Default::default(),
                            });
                        },
                    ),
                );
            let at = AtProject {
                project: proj_id.into(),
            };
            for (idx, (plugin, entry)) in
                contributions_by(s, points::SIDEBAR_PROJECT, &at)
                    .into_iter()
                    .enumerate()
            {
                if entry.label.eq_ignore_ascii_case("Issues") {
                    continue;
                }
                let link = entry.to.clone();
                let label = entry.label.clone();
                let trailing = entry.detail.map(|d| pieces::row_meta(d, t));
                sec = sec.child(
                    pieces::side_row(None, &label, trailing, false, t)
                        .key(format!("{key_prefix}nav-plugin-{plugin}-{idx}"))
                        .role("button")
                        .label(label)
                        .focusable(true)
                        .motion(tok::motion::SNAPPY)
                        .on_press(move |state: &mut RuneShellState| {
                            let target =
                                link_to_route(state, plugin, link.clone());
                            state.navigate_workspace(target);
                        }),
                );
            }
        }
        sec
    } else {
        col()
            .w_full()
            .min_w(0.0)
            .child(pieces::side_section("Project", t))
            .child(sidebar_nav_item(
                format!("{key_prefix}nav-repositories"),
                "Repositories",
                (repo_count > 0)
                    .then(|| pieces::row_meta(repo_count.to_string(), t)),
                s.route == ShellRoute::Repositories,
                ShellRoute::Repositories,
                t,
            ))
            .child(sidebar_static_item(
                format!("{key_prefix}nav-issues"),
                "Issues",
                Some(pieces::row_meta("3", t)),
                t,
            ))
            .child(sidebar_static_item(
                format!("{key_prefix}nav-suggestions"),
                "Suggestions",
                Some(pieces::row_meta("2", t)),
                t,
            ))
            .child(sidebar_static_item(
                format!("{key_prefix}nav-constitution"),
                "Constitution",
                None,
                t,
            ))
            .child(sidebar_static_item(
                format!("{key_prefix}nav-memory"),
                "Memory",
                Some(pieces::row_meta("8", t)),
                t,
            ))
            .child(sidebar_static_item(
                format!("{key_prefix}nav-mcp"),
                "MCP servers",
                None,
                t,
            ))
    };

    // 6. Bottom footer nav: Plugins, History, Phones, Models and accounts (+ plugin EVERYWHERE entries).
    let mut bottom_nav = pieces::side_foot()
        .w_full()
        .min_w(0.0)
        .gap(sp(0.5))
        .child(sidebar_nav_item(
            format!("{key_prefix}nav-plugins"),
            "Plugins",
            None,
            s.route == ShellRoute::Plugins,
            ShellRoute::Plugins,
            t,
        ))
        .child(sidebar_nav_item(
            format!("{key_prefix}nav-history"),
            "History",
            None,
            s.route == ShellRoute::History,
            ShellRoute::History,
            t,
        ))
        .child({
            let phones_plugin = if !in_drawer
                && s.workspace_backed
                && let Some(erased) =
                    heiko_ui_state::plugins::registry().get("heiko-phones")
                && let Some(first_page) = erased.pages().first()
            {
                Some(first_page.name.to_owned())
            } else {
                None
            };
            if let Some(page) = phones_plugin {
                let is_active = s.with_workspace(|ws| {
                    matches!(
                        ws.route(),
                        Route::Plugin { plugin, .. } if plugin == "heiko-phones"
                    )
                });
                pieces::side_row(None, "Phones", None, is_active, t)
                    .key(format!("{key_prefix}nav-pairing"))
                    .role("button")
                    .label("Phones")
                    .focusable(true)
                    .motion(tok::motion::SNAPPY)
                    .on_press(move |state: &mut RuneShellState| {
                        state.navigate_workspace(Route::Plugin {
                            plugin: "heiko-phones".to_owned(),
                            page: page.clone(),
                            params: Default::default(),
                        });
                    })
            } else {
                sidebar_nav_item(
                    format!("{key_prefix}nav-pairing"),
                    "Phones",
                    None,
                    s.route == ShellRoute::Pairing,
                    ShellRoute::Pairing,
                    t,
                )
            }
        })
        .child(sidebar_nav_item(
            format!("{key_prefix}nav-models"),
            "Models and accounts",
            None,
            s.route == ShellRoute::Models,
            ShellRoute::Models,
            t,
        ));
    if s.workspace_backed {
        for (idx, (plugin, entry)) in
            contributions_by(s, points::EVERYWHERE, &AtApp)
                .into_iter()
                .enumerate()
        {
            if entry.label.eq_ignore_ascii_case("Phones") {
                continue;
            }
            let link = entry.to.clone();
            let label = entry.label.clone();
            let trailing = entry.detail.map(|d| pieces::row_meta(d, t));
            bottom_nav = bottom_nav.child(
                pieces::side_row(None, &label, trailing, false, t)
                    .key(format!("{key_prefix}nav-app-{plugin}-{idx}"))
                    .role("button")
                    .label(label)
                    .focusable(true)
                    .motion(tok::motion::SNAPPY)
                    .on_press(move |state: &mut RuneShellState| {
                        let target = link_to_route(state, plugin, link.clone());
                        state.navigate_workspace(target);
                    }),
            );
        }
    }

    pieces::sidebar(t)
        .key(if in_drawer {
            "phone-drawer-panel"
        } else {
            "shell-sidebar"
        })
        .w(width)
        .shrink_by(0.0)
        .child(brand_el)
        .child(project_row)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(quick_rows)
                .child(runs_section)
                .child(project_section),
        )
        .child(bottom_nav)
}

fn render_runs_tree(s: &RuneShellState, key_prefix: &str, t: &Theme) -> El {
    let mut section = col()
        .w_full()
        .min_w(0.0)
        .child(pieces::side_section("Runs", t));

    if s.runs.is_empty() {
        return section;
    }

    let first = &s.runs[0];
    let rest = &s.runs[1..];
    let tree_children: Vec<&RunSummary> = rest
        .iter()
        .filter(|r| r.project_id == first.project_id)
        .collect();
    let standalone: Vec<&RunSummary> = rest
        .iter()
        .filter(|r| r.project_id != first.project_id)
        .collect();

    section = section.child(run_side_row(first, s, key_prefix, true, t));

    if !tree_children.is_empty() {
        let child_rows: Vec<El> = tree_children
            .iter()
            .map(|r| run_side_row(r, s, key_prefix, false, t))
            .collect();
        section = section.child(pieces::side_tree(child_rows, t));
    }

    for run in standalone {
        section = section.child(run_side_row(run, s, key_prefix, false, t));
    }

    if !s.workspace_backed {
        section = section.child(
            row().w_full().mt(sp(1.0)).px(sp(2.0)).child(
                text("1 older run")
                    .font(text_style(Type::CAPTION))
                    .color(t.dim),
            ),
        );
    }

    section
}

fn run_side_row(
    run: &RunSummary,
    s: &RuneShellState,
    key_prefix: &str,
    is_root: bool,
    t: &Theme,
) -> El {
    let run_id = run.id.clone();
    let active = s.route == ShellRoute::Run(run.id.clone());
    let st = run_state(run);
    let glyph = pieces::status_icon(st, t);

    let mut r = pieces::side_row(Some(glyph), &run.title, None, active, t)
        .key(format!("{key_prefix}nav-run-{}", run.id))
        .role("button")
        .label(run.title.clone())
        .focusable(true)
        .motion(tok::motion::SNAPPY)
        .on_press(move |state: &mut RuneShellState| {
            state.apply(ShellAction::Navigate(ShellRoute::Run(run_id.clone())));
        });

    if is_root && !active {
        r = r.child(el().w(0.0).h(0.0));
    }
    r
}

fn sidebar_nav_item(
    key: String,
    label: &'static str,
    trailing: Option<El>,
    active: bool,
    target: ShellRoute,
    t: &Theme,
) -> El {
    pieces::side_row(None, label, trailing, active, t)
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .motion(tok::motion::SNAPPY)
        .on_press(move |state: &mut RuneShellState| {
            if state.workspace_backed {
                let ws_target =
                    crate::bridge::shell_route_to_workspace(&target);
                state.navigate_workspace(ws_target);
            } else {
                state.apply(ShellAction::Navigate(target.clone()));
            }
        })
}

fn sidebar_static_item(
    key: String,
    label: &'static str,
    trailing: Option<El>,
    t: &Theme,
) -> El {
    pieces::side_row(None, label, trailing, false, t)
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .motion(tok::motion::SNAPPY)
}

fn phone_header(s: &RuneShellState, t: &Theme) -> El {
    let has_back = !s.back_stack.is_empty();
    let project_name = s
        .selected_project
        .as_deref()
        .and_then(|id| s.projects.iter().find(|p| p.id == id))
        .map(|p| p.name.clone())
        .or_else(|| s.selected_project.clone())
        .unwrap_or_else(|| "heiko".to_owned());
    let initials = project_initials(&project_name, &[]);

    let left = if has_back {
        row()
            .key("btn-back")
            .role("button")
            .label("Back")
            .focusable(true)
            .center_y()
            .gap(sp(1.5))
            .h(size::ICON_BUTTON_TOUCH)
            .px(sp(1.5))
            .radius(radius::CONTROL)
            .cursor(Cursor::Pointer)
            .hover_fill(t.card)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::GoBack);
            })
            .child(icon(Icon::Back, IconSize::LARGE, t.text_soft))
            .child(
                text(s.route.title())
                    .font(text_style(Type::PHONE_BAR))
                    .color(t.bright)
                    .truncate(),
            )
    } else {
        row()
            .key("phone-drawer-btn")
            .role("button")
            .label("Menu")
            .focusable(true)
            .center_y()
            .gap(sp(2.0))
            .h(size::ICON_BUTTON_TOUCH)
            .cursor(Cursor::Pointer)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::TogglePhoneDrawer);
            })
            .child(pieces::project_square(initials, SquareLook::Filled, t))
            .child(
                text(project_name)
                    .font(text_style(Type::PHONE_BAR))
                    .color(t.bright)
                    .truncate(),
            )
            .child(icon(Icon::Down, IconSize::SMALL, t.dim))
    };

    let mut right = row().center_y().gap(sp(1.0));
    if matches!(s.route, ShellRoute::Run(_)) {
        right = right.child(
            top_bar_action("run-stop-btn", "Cancel", t.text_soft, t).on_press(
                |state: &mut RuneShellState| {
                    state.apply(ShellAction::StopActiveRun);
                },
            ),
        );
    }
    right = right
        .child(
            row()
                .key("btn-search")
                .role("button")
                .label("Search")
                .focusable(true)
                .center()
                .size(size::ICON_BUTTON_TOUCH, size::ICON_BUTTON_TOUCH)
                .radius(radius::CONTROL)
                .cursor(Cursor::Pointer)
                .hover_fill(t.card)
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::OpenSearch);
                })
                .child(icon(Icon::Search, IconSize::LARGE, t.text_soft)),
        )
        .child(
            row()
                .key("phone-new-run-btn")
                .role("button")
                .label("New run")
                .focusable(true)
                .center()
                .size(size::ICON_BUTTON_TOUCH, size::ICON_BUTTON_TOUCH)
                .radius(radius::CONTROL)
                .cursor(Cursor::Pointer)
                .hover_fill(t.card)
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::Navigate(ShellRoute::NewRun));
                })
                .child(icon(Icon::Plus, IconSize::LARGE, t.text_soft)),
        );

    row()
        .key("phone-header")
        .w_full()
        .h(size::PHONE_TOP)
        .min_w(0.0)
        .px(sp(3.5))
        .items_center()
        .justify_between()
        .gap(sp(2.0))
        .fill(t.panel)
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .child(left)
        .child(right)
}

fn phone_tab_bar(s: &RuneShellState, t: &Theme) -> El {
    let active_run_route = s
        .runs
        .first()
        .map(|r| ShellRoute::Run(r.id.clone()))
        .unwrap_or(ShellRoute::History);
    let attention = s.attention_count();

    row()
        .key("phone-tabbar")
        .w_full()
        .h(size::PHONE_NAV)
        .min_w(0.0)
        .px(sp(2.0))
        .items_center()
        .justify_between()
        .gap(sp(1.0))
        .fill(t.panel)
        .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
        .child(phone_tab(
            "tab-inbox",
            Icon::Note,
            "Inbox",
            (attention > 0).then(|| attention.to_string()),
            s.route == ShellRoute::Inbox,
            ShellAction::Navigate(ShellRoute::Inbox),
            t,
        ))
        .child(phone_tab(
            "tab-new-run",
            Icon::Runs,
            "Issues",
            None,
            s.route == ShellRoute::NewRun,
            ShellAction::Navigate(ShellRoute::NewRun),
            t,
        ))
        .child(phone_tab(
            "tab-runs",
            Icon::Goal,
            "Runs",
            None,
            matches!(s.route, ShellRoute::Run(_) | ShellRoute::History),
            ShellAction::Navigate(active_run_route),
            t,
        ))
        .child(phone_tab(
            "tab-more",
            Icon::Plus,
            "More",
            None,
            s.overlay.is_phone_drawer(),
            ShellAction::TogglePhoneDrawer,
            t,
        ))
}

fn phone_tab(
    key: &'static str,
    glyph: Icon,
    label: &'static str,
    badge: Option<String>,
    active: bool,
    action: ShellAction,
    t: &Theme,
) -> El {
    let ink = if active { t.accent_text } else { t.dim };
    let mut top =
        row()
            .center()
            .gap(sp(1.0))
            .child(icon(glyph, IconSize::LARGE, ink));
    if let Some(count) = badge {
        top = top.child(pieces::badge(count, true, t));
    }

    col()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .h(size::TOUCH)
        .center()
        .gap(sp(0.75))
        .radius(radius::CONTROL)
        .cursor(Cursor::Pointer)
        .motion(tok::motion::SNAPPY)
        .on_press(move |state: &mut RuneShellState| {
            state.apply(action.clone());
        })
        .child(top)
        .child(
            text(label)
                .font(text_style(Type::NAV))
                .color(ink)
                .truncate(),
        )
}

fn phone_drawer_overlay(
    s: &RuneShellState,
    width: f32,
    height: f32,
    t: &Theme,
) -> El {
    let drawer_w = (width * 0.82).clamp(200.0, 280.0).min(width);
    row()
        .key("phone-drawer")
        .absolute(0.0, 0.0)
        .w(width)
        .h(height)
        .raise()
        .fill(t.scrim)
        .transition(Transition::opacity())
        .child(
            sidebar(s, drawer_w, true, t)
                .motion(tok::motion::SNAPPY)
                .transition(
                    Transition::offset(-drawer_w, 0.0)
                        .combined(Transition::opacity()),
                ),
        )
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

fn search_palette_overlay(
    s: &RuneShellState,
    width: f32,
    height: f32,
    t: &Theme,
) -> El {
    let query = s.search_input.text.trim().to_ascii_lowercase();
    let modal_w = (width - sp(8.0)).clamp(240.0, 520.0).min(width);

    let routes: &[(&str, ShellRoute)] = &[
        ("Inbox", ShellRoute::Inbox),
        ("New run", ShellRoute::NewRun),
        ("History", ShellRoute::History),
        ("Models and accounts", ShellRoute::Models),
        ("Plugins", ShellRoute::Plugins),
        ("Repositories", ShellRoute::Repositories),
        ("Setup", ShellRoute::Setup),
        ("Phones", ShellRoute::Pairing),
    ];

    let mut results = col().w_full().min_w(0.0).gap(sp(0.5));
    for (title, route) in routes {
        if query.is_empty() || title.to_ascii_lowercase().contains(&query) {
            let target = route.clone();
            results = results.child(
                pieces::menu_row(
                    None,
                    *title,
                    Some(pieces::row_meta("screen", t)),
                    false,
                    t,
                )
                .key(format!("search-route-{}", route.slug()))
                .role("button")
                .label(*title)
                .focusable(true)
                .motion(tok::motion::SNAPPY)
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::Navigate(target.clone()));
                }),
            );
        }
    }

    for run in &s.runs {
        if query.is_empty() || run.title.to_ascii_lowercase().contains(&query) {
            let target = ShellRoute::Run(run.id.clone());
            let st: State = run_state(run);
            results = results.child(
                pieces::menu_row(
                    Some(pieces::status_icon(st, t)),
                    &run.title,
                    Some(pieces::row_meta(run.status.label(), t)),
                    false,
                    t,
                )
                .key(format!("search-run-{}", run.id))
                .role("button")
                .label(run.title.clone())
                .focusable(true)
                .motion(tok::motion::SNAPPY)
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::Navigate(target.clone()));
                }),
            );
        }
    }

    if s.workspace_backed {
        for (plugin, entry) in contributions_by(s, points::SEARCH, &AtApp) {
            if query.is_empty()
                || entry.label.to_ascii_lowercase().contains(&query)
            {
                let link = entry.to.clone();
                results = results.child(
                    pieces::menu_row(
                        Some(icon(entry.icon, IconSize::BASE, t.muted)),
                        &entry.label,
                        Some(pieces::row_meta(plugin, t)),
                        false,
                        t,
                    )
                    .key(format!("search-plugin-{plugin}-{}", entry.label))
                    .role("button")
                    .label(entry.label.clone())
                    .focusable(true)
                    .motion(tok::motion::SNAPPY)
                    .on_press(
                        move |state: &mut RuneShellState| {
                            let target =
                                link_to_route(state, plugin, link.clone());
                            state.navigate_workspace(target);
                        },
                    ),
                );
            }
        }
    }

    let modal = col()
        .key("search-palette-dialog")
        .w(modal_w)
        .max_h((height - size::DIALOG_TOP - sp(8.0)).max(200.0))
        .padding(sp(3.5))
        .gap(sp(2.5))
        .radius(radius::LARGE)
        .fill(t.raised)
        .border(size::LINE, t.border_strong)
        .motion(tok::motion::SNAPPY)
        .transition(Transition::scale(0.97).combined(Transition::opacity()))
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .center_y()
                .gap(sp(2.0))
                .child(icon(Icon::Search, IconSize::BASE, t.dim))
                .child(
                    text_input(&s.search_input, text_style(Type::BODY))
                        .key("search-input")
                        .label("Search")
                        .single_line()
                        .grow(1.0)
                        .min_w(0.0)
                        .color(t.text)
                        .placeholder("Jump to a screen or run", t.dim)
                        .on_edit(edit_access(|state: &mut RuneShellState| {
                            &mut state.search_input
                        })),
                )
                .child(
                    pieces::kbd("esc", t)
                        .key("search-close")
                        .role("button")
                        .label("Close")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .on_press(|state: &mut RuneShellState| {
                            state.apply(ShellAction::CloseSearch);
                        }),
                ),
        )
        .child(hairline(t.hairline).w_full())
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
        )
        .child(spacer().h(0.0));

    col()
        .key("search-palette")
        .absolute(0.0, 0.0)
        .w(width)
        .h(height)
        .pt(size::DIALOG_TOP)
        .items_center()
        .raise()
        .fill(t.scrim)
        .transition(Transition::opacity())
        .on_background_press(|state: &mut RuneShellState| {
            state.apply(ShellAction::CloseSearch);
        })
        .child(modal)
}

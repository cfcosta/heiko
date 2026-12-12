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
use heiko_ui_state::{
    project_workspace::WorkspaceSidebarIndicator,
    route::{IssuesView, Route},
};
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

    let titlebar_inset = if s.phone_preview {
        0.0
    } else {
        cx.titlebar_inset()
    };

    let modals = std::cell::RefCell::new(Vec::new());
    let mount_modal = |modal| modals.borrow_mut().push(modal);
    let base = if let Some(Route::Setup(step)) = ws_route {
        render_setup_shell(s, step, layout.is_phone(), titlebar_inset, &t)
    } else if layout.is_phone() {
        phone_shell(s, layout, titlebar_inset, &t, &mount_modal)
    } else {
        desktop_shell(s, layout, titlebar_inset, &t, &mount_modal)
    };

    if s.phone_preview {
        let mut phone_frame = el()
            .key("phone-preview-frame")
            .w(390.0)
            .h(844.0)
            .radius(radius::LARGE)
            .border(size::LINE, t.border_strong)
            .fill(t.bg)
            .child(base)
            .children(modals.into_inner());
        if s.overlay.is_phone_drawer() {
            phone_frame =
                phone_frame.child(phone_drawer_overlay(s, 390.0, 844.0, &t));
        }
        if s.overlay.is_inspector() {
            phone_frame = phone_frame
                .child(inspector_drawer_overlay(s, 390.0, 844.0, layout, &t));
        }
        if s.overlay.is_search() {
            phone_frame = phone_frame
                .child(search_palette_overlay(s, 390.0, 844.0, layout, &t));
        }
        return col()
            .key("shell-root")
            .w_full()
            .h_full()
            .center()
            .fill(t.panel)
            .on_paste_content(|state: &mut RuneShellState, content, _tx| {
                if state.has_active_composer() {
                    state.attach_clipboard_content(content);
                }
            })
            .child(phone_frame);
    }

    let [safe_top, safe_right, safe_bottom, safe_left] = cx.safe_area();
    let safe_top = safe_top.max(cx.full_screen_top_inset());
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
        .on_paste_content(|state: &mut RuneShellState, content, _tx| {
            if state.has_active_composer() {
                state.attach_clipboard_content(content);
            }
        })
        .child(base)
        .children(modals.into_inner());

    if layout.is_phone() && s.overlay.is_phone_drawer() {
        root = root.child(phone_drawer_overlay(s, width, height, &t));
    }

    if !layout.allows_inspector() && s.overlay.is_inspector() {
        root =
            root.child(inspector_drawer_overlay(s, width, height, layout, &t));
    }

    if s.overlay.is_search() {
        root = root.child(search_palette_overlay(s, width, height, layout, &t));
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
                || !s.slash_suggestions().is_empty()
                || s.overlay != crate::machines::ShellOverlay::None
                || !s.transient_plugin_ui.is_empty()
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

fn desktop_shell(
    s: &RuneShellState,
    layout: ShellLayout,
    titlebar_inset: f32,
    t: &Theme,
    mount_modal: &dyn Fn(El),
) -> El {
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
            .child(render_screen(s, layout, mount_modal))
    } else {
        let mut body_row =
            row().w_full().grow(1.0).min_w(0.0).min_h(0.0).child(
                el().grow(1.0)
                    .h_full()
                    .min_w(0.0)
                    .min_h(0.0)
                    .child(render_screen(s, layout, mount_modal)),
            );

        if layout.allows_inspector()
            && s.inspector_open
            && ((!s.workspace_backed
                && !matches!(
                    s.route,
                    ShellRoute::NewRun | ShellRoute::Workspace
                ))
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
            .child(breadcrumb_bar(s, t))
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
        .child(sidebar(s, size::SIDEBAR, false, titlebar_inset, t))
        .child(content_panel)
}

fn phone_shell(
    s: &RuneShellState,
    layout: ShellLayout,
    titlebar_inset: f32,
    t: &Theme,
    mount_modal: &dyn Fn(El),
) -> El {
    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.bg)
        .child(phone_header(s, titlebar_inset, t))
        .child(
            el().key("phone-content")
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .child(render_screen(s, layout, mount_modal)),
        )
        .child(phone_tab_bar(s, t))
}

fn format_plugin_route_title(plugin: &str, page: &str) -> String {
    let raw = if matches!(page, "" | "index" | "home" | "main") {
        plugin.strip_prefix("heiko-").unwrap_or(plugin)
    } else {
        page
    };
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => {
            let mut out = first.to_uppercase().to_string();
            out.push_str(chars.as_str());
            out.replace(['-', '_'], " ")
        }
        None => plugin.to_owned(),
    }
}

fn active_route_title(s: &RuneShellState) -> String {
    if s.workspace_backed {
        s.with_workspace(|ws| match ws.route() {
            Route::Run(id) => s
                .runs
                .iter()
                .find(|r| r.id == id.0.as_ref())
                .map(|r| r.title.clone())
                .unwrap_or_else(|| id.0.to_string()),
            Route::Issues { .. } => "Issues".to_owned(),
            Route::Issue { issue } => format!("Issues / {issue}"),
            Route::Plan(_) => "Plan".to_owned(),
            Route::PullRequest(_) => "Review & ship".to_owned(),
            Route::Compare { .. } => "Compare forks".to_owned(),
            Route::Plugin { plugin, page, .. } => {
                format_plugin_route_title(plugin, page)
            }
            other => {
                let title = other.title();
                if title.is_empty() {
                    s.route.title().to_owned()
                } else {
                    title.to_owned()
                }
            }
        })
    } else {
        match &s.route {
            ShellRoute::Run(id) => s
                .runs
                .iter()
                .find(|r| &r.id == id)
                .map(|r| r.title.clone())
                .unwrap_or_else(|| id.clone()),
            ShellRoute::Issue(issue) => format!("Issues / {issue}"),
            ShellRoute::Plugin { plugin, page } => {
                format_plugin_route_title(plugin, page)
            }
            other => other.title().to_owned(),
        }
    }
}

fn breadcrumb_bar(s: &RuneShellState, t: &Theme) -> El {
    let project_label = s
        .selected_project
        .as_deref()
        .and_then(|id| s.projects.iter().find(|p| p.id == id))
        .map(|p| p.name.clone())
        .or_else(|| s.selected_project.clone())
        .unwrap_or_else(|| "heiko".to_owned());

    let route_label = active_route_title(s);

    let mut actions: Vec<El> = Vec::new();
    let is_run = if s.workspace_backed {
        s.with_workspace(|ws| matches!(ws.route(), Route::Run(_)))
    } else {
        matches!(s.route, ShellRoute::Run(_))
    };
    let can_show_inspector = (!s.workspace_backed
        && !matches!(s.route, ShellRoute::NewRun | ShellRoute::Workspace))
        || is_run;

    if can_show_inspector {
        let open = s.inspector_visible();
        actions.push(
            top_bar_action(
                "btn-inspector",
                "Details",
                if open { t.text } else { t.text_soft },
                t,
            )
            .expanded(open)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::ToggleInspector);
            }),
        );
    }

    if is_run {
        let fork_status =
            s.active_run().and_then(|run| s.fork_action_status(&run.id));
        let mut fork = top_bar_action(
            "btn-fork",
            fork_status.unwrap_or("Fork"),
            if fork_status.is_some() {
                t.dim
            } else {
                t.text_soft
            },
            t,
        )
        .disabled(fork_status.is_some());
        if fork_status.is_none() {
            fork = fork.on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::ForkActiveRun);
            });
        }
        actions.push(fork);
        if s.can_cancel_active_run() {
            let pending = s.is_cancelling_active_run();
            let mut cancel = top_bar_action(
                "run-stop-btn",
                if pending {
                    "Cancelling…"
                } else {
                    "Cancel the run"
                },
                if pending { t.dim } else { t.text_soft },
                t,
            )
            .disabled(pending);
            if !pending {
                cancel = cancel.on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::StopActiveRun);
                });
            }
            actions.push(cancel);
        }
    }

    let mut bar = pieces::top_bar(t)
        .key("shell-topbar")
        .min_w(0.0)
        .justify_between()
        .window_drag()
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

fn sidebar(
    s: &RuneShellState,
    width: f32,
    in_drawer: bool,
    titlebar_inset: f32,
    t: &Theme,
) -> El {
    let key_prefix = if in_drawer { "drawer-" } else { "" };

    // 1. Brand header: violet `=` mark + `heiko` wordmark (no Ctrl+K pill).
    // When macOS traffic lights sit over the top-left of the sidebar, align the
    // brand on the same 44pt draggable band to their right.
    let has_traffic_lights = !in_drawer && titlebar_inset > 0.0;
    let brand_el = if has_traffic_lights {
        row()
            .w_full()
            .h(size::TOP_BAR)
            .center_y()
            .pl((titlebar_inset - sp(3.0)).max(0.0) + sp(3.0))
            .window_drag()
            .child(
                row()
                    .center_y()
                    .gap(sp(2.25))
                    .child(pieces::brand_mark(t))
                    .child(
                        text("heiko")
                            .font(text_style(Type::BRAND))
                            .color(t.text),
                    ),
            )
    } else {
        pieces::brand(t).window_drag()
    };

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
    // Active work (ADR 0080): every project's open runs. Its count is
    // what needs the person across them, in the action color; with
    // none, how many are open.
    let quick_rows = if s.workspace_backed {
        let (needs_you, open) = s.with_workspace(|ws| {
            let work = ws.active_work();
            (work.needs_you(), work.len())
        });
        let trailing = if needs_you > 0 {
            Some(pieces::badge(needs_you.to_string(), true, t))
        } else {
            (open > 0).then(|| pieces::row_meta(open.to_string(), t))
        };
        quick_rows.child(
            pieces::side_row(
                None,
                "Active work",
                trailing,
                s.route == ShellRoute::Active,
                t,
            )
            .key(format!("{key_prefix}nav-active"))
            .role("button")
            .label("Active work")
            .focusable(true)
            .motion(tok::motion::SNAPPY)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::Navigate(ShellRoute::Active));
            }),
        )
    } else {
        quick_rows
    };

    // 4. `Runs` rail-and-tree section with colored SVG status marks.
    let runs_section = render_runs_tree(s, key_prefix, t);

    // 5. `Project` section with right-aligned dim counts and motivated Workspace mark.
    let repo_count = s.repositories.len();
    let workspace_trailing =
        s.active_workspace_sidebar_indicator().map(|ind| match ind {
            WorkspaceSidebarIndicator::Conflict => pieces::status_dot(t.red, t),
            WorkspaceSidebarIndicator::Dirty => {
                pieces::status_dot(t.accent_text, t)
            }
        });
    let project_section = if s.workspace_backed {
        let mut sec = col().w_full().min_w(0.0);
        if let Some(proj_id) = s.selected_project.clone() {
            let ws_route = s.with_workspace(|ws| ws.route().clone());
            sec = sec
                .child(pieces::side_section("Project", t))
                .child(sidebar_nav_item(
                    format!("{key_prefix}nav-workspace"),
                    "Workspace",
                    workspace_trailing,
                    ws_route == Route::Workspace,
                    ShellRoute::Workspace,
                    t,
                ))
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
                let target_route = link_to_route(s, plugin, link.clone());
                let is_active = ws_route == target_route;
                let label = entry.label.clone();
                let trailing = entry.detail.map(|d| pieces::row_meta(d, t));
                sec = sec.child(
                    pieces::side_row(None, &label, trailing, is_active, t)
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
                format!("{key_prefix}nav-workspace"),
                "Workspace",
                workspace_trailing,
                s.route == ShellRoute::Workspace,
                ShellRoute::Workspace,
                t,
            ))
            .child(sidebar_nav_item(
                format!("{key_prefix}nav-repositories"),
                "Repositories",
                (repo_count > 0)
                    .then(|| pieces::row_meta(repo_count.to_string(), t)),
                s.route == ShellRoute::Repositories,
                ShellRoute::Repositories,
                t,
            ))
            .child(sidebar_nav_item(
                format!("{key_prefix}nav-issues"),
                "Issues",
                Some(pieces::row_meta("3", t)),
                matches!(s.route, ShellRoute::Issues | ShellRoute::Issue(_)),
                ShellRoute::Issues,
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
        let ws_route = s.with_workspace(|ws| ws.route().clone());
        for (idx, (plugin, entry)) in
            contributions_by(s, points::EVERYWHERE, &AtApp)
                .into_iter()
                .enumerate()
        {
            if entry.label.eq_ignore_ascii_case("Phones") {
                continue;
            }
            let link = entry.to.clone();
            let target_route = link_to_route(s, plugin, link.clone());
            let is_active = ws_route == target_route;
            let label = entry.label.clone();
            let trailing = entry.detail.map(|d| pieces::row_meta(d, t));
            bottom_nav = bottom_nav.child(
                pieces::side_row(None, &label, trailing, is_active, t)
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

    let mut panel = pieces::sidebar(t)
        .key(if in_drawer {
            "phone-drawer-panel"
        } else {
            "shell-sidebar"
        })
        .w(width)
        .shrink_by(0.0);
    if has_traffic_lights {
        panel = panel.pt(0.0);
    }
    panel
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

    let present_ids: std::collections::HashSet<&str> =
        s.runs.iter().map(|r| r.id.as_str()).collect();
    let mut children_by_parent: std::collections::HashMap<
        &str,
        Vec<&RunSummary>,
    > = std::collections::HashMap::new();
    let mut roots: Vec<&RunSummary> = Vec::new();
    for run in &s.runs {
        if let Some(pid) = run.parent_id.as_deref()
            && pid != run.id.as_str()
            && present_ids.contains(pid)
        {
            children_by_parent.entry(pid).or_default().push(run);
        } else {
            roots.push(run);
        }
    }

    for root in roots {
        let run_row = run_side_row(root, s, key_prefix, t);
        let Some(children) = children_by_parent.remove(root.id.as_str()) else {
            section = section.child(run_row);
            continue;
        };
        let collapsed = s.collapsed_run_trees.contains(&root.id);
        let verb = if collapsed { "Expand" } else { "Collapse" };
        let glyph = if collapsed { Icon::Chevron } else { Icon::Down };
        let id = root.id.clone();
        let toggle = row()
            .key(format!("{key_prefix}run-tree-toggle-{id}"))
            .role("button")
            .label(format!("{verb} runs under {}", root.title))
            .expanded(!collapsed)
            .focusable(true)
            .center()
            .w(size::SQUARE)
            .h(size::ROW)
            .shrink_by(0.0)
            .radius(radius::SELECTED)
            .cursor(Cursor::Pointer)
            .hover_fill(t.bg)
            .on_press(move |state: &mut RuneShellState| {
                state.apply(ShellAction::ToggleRunTree(id.clone()));
            })
            .child(icon(glyph, IconSize::SMALL, t.dim));
        section = section.child(
            row()
                .w_full()
                .min_w(0.0)
                .child(run_row.w(0.0).grow(1.0))
                .child(toggle),
        );
        if !collapsed {
            let child_rows: Vec<El> = children
                .into_iter()
                .map(|r| run_side_row(r, s, key_prefix, t))
                .collect();
            section = section.child(pieces::side_tree(child_rows, t));
        }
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
    t: &Theme,
) -> El {
    let run_id = run.id.clone();
    let active = s.route == ShellRoute::Run(run.id.clone());
    let st = run_state(run);
    let glyph = pieces::status_icon(st, t);

    pieces::side_row(Some(glyph), &run.title, None, active, t)
        .key(format!("{key_prefix}nav-run-{}", run.id))
        .role("button")
        .label(run.title.clone())
        .focusable(true)
        .motion(tok::motion::SNAPPY)
        .on_press(move |state: &mut RuneShellState| {
            state.apply(ShellAction::Navigate(ShellRoute::Run(run_id.clone())));
        })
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

fn phone_header(s: &RuneShellState, titlebar_inset: f32, t: &Theme) -> El {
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
            .shrink()
            .min_w(0.0)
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
                text(active_route_title(s))
                    .font(text_style(Type::PHONE_BAR))
                    .color(t.bright)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
    } else {
        row()
            .key("phone-drawer-btn")
            .role("button")
            .label("Menu")
            .focusable(true)
            .shrink()
            .min_w(0.0)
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
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
            .child(icon(Icon::Down, IconSize::SMALL, t.dim))
    };

    let mut right = row().center_y().shrink_by(0.0).gap(sp(1.0));
    if s.active_run_id().is_some() {
        let open = s.inspector_visible();
        right = right.child(
            phone_bar_action(
                "btn-inspector",
                "Details",
                if open { t.text } else { t.text_soft },
                t,
            )
            .expanded(open)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::ToggleInspector);
            }),
        );
        if s.can_cancel_active_run() {
            let pending = s.is_cancelling_active_run();
            let mut cancel = phone_bar_action(
                "run-stop-btn",
                if pending { "Cancelling…" } else { "Cancel" },
                if pending { t.dim } else { t.text_soft },
                t,
            )
            .disabled(pending);
            if !pending {
                cancel = cancel.on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::StopActiveRun);
                });
            }
            right = right.child(cancel);
        }
    }
    // What waits for the computer (ADR 0081): opens the outbox.
    let unsent = s.with_workspace(|ws| ws.pairing.unsent.len());
    if s.workspace_backed && unsent > 0 {
        let label = format!("{unsent} unsent");
        right = right.child(
            row()
                .key("phone-unsent")
                .role("button")
                .label(label.clone())
                .focusable(true)
                .center()
                .h(size::TOUCH)
                .px(sp(2.0))
                .shrink_by(0.0)
                .radius(radius::CONTROL)
                .cursor(Cursor::Pointer)
                .hover_fill(t.card)
                .on_press(|state: &mut RuneShellState| {
                    let step = state.with_workspace(|ws| {
                        if ws.pairing.tries > 0 {
                            heiko_ui_state::pairing::PairStep::Unreachable
                        } else {
                            heiko_ui_state::pairing::PairStep::Paired
                        }
                    });
                    state.navigate_workspace(Route::Pair(step));
                })
                .child(
                    text(label)
                        .font(text_style(Type::CONTROL))
                        .color(t.accent_text),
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

    let mut bar = row()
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
        .window_drag();
    if titlebar_inset > 0.0 {
        bar = bar.pl(titlebar_inset + sp(2.0));
    }
    bar.child(left.grow(1.0)).child(right)
}

fn phone_bar_action(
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
        .center()
        .h(size::TOUCH)
        .px(sp(2.0))
        .shrink_by(0.0)
        .radius(radius::CONTROL)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .motion(tok::motion::SNAPPY)
        .child(text(label).font(text_style(Type::CONTROL)).color(ink))
}

fn inspector_drawer_overlay(
    s: &RuneShellState,
    width: f32,
    height: f32,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let drawer_w = if layout.is_phone() {
        (width * 0.88).clamp(260.0, 340.0).min(width)
    } else {
        size::PROPS.min(width)
    };
    let close_h = if layout.is_phone() {
        size::TOUCH
    } else {
        size::BUTTON_SMALL
    };

    let drawer_header = row()
        .w_full()
        .h(if layout.is_phone() {
            size::PHONE_TOP
        } else {
            size::TOP_BAR
        })
        .min_w(0.0)
        .px(sp(4.0))
        .center_y()
        .justify_between()
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .child(
            text("Details")
                .font(text_style(Type::CONTROL))
                .color(t.text),
        )
        .child(
            row()
                .key("inspector-close-btn")
                .role("button")
                .label("Close details")
                .focusable(true)
                .autofocus()
                .center()
                .h(close_h)
                .px(sp(2.0))
                .radius(radius::CONTROL)
                .cursor(Cursor::Pointer)
                .hover_fill(t.card)
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::CloseInspectorDrawer);
                })
                .child(
                    text("Close")
                        .font(text_style(Type::CONTROL))
                        .color(t.text_soft),
                ),
        );

    let dialog = col()
        .key("inspector-drawer-dialog")
        .role("dialog")
        .label("Run details")
        .modal(true, |state: &mut RuneShellState| {
            state.apply(ShellAction::CloseInspectorDrawer);
        })
        .w(drawer_w)
        .h_full()
        .shrink_by(0.0)
        .min_h(0.0)
        .fill(t.bg)
        .border_sides([0.0, 0.0, 0.0, size::LINE], t.border_strong)
        .motion(tok::motion::SNAPPY)
        .transition(
            Transition::offset(drawer_w, 0.0).combined(Transition::opacity()),
        )
        .child(drawer_header)
        .child(inspector_panel(s).w_full().grow(1.0).min_h(0.0));

    row()
        .key("inspector-drawer")
        .absolute(0.0, 0.0)
        .w(width)
        .h(height)
        .raise()
        .fill(t.scrim)
        .transition(Transition::opacity())
        .child(
            el().key("inspector-scrim")
                .grow(1.0)
                .h_full()
                .min_w(0.0)
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::CloseInspectorDrawer);
                }),
        )
        .child(dialog)
}

#[derive(Clone)]
enum PhoneTabTarget {
    Shell(ShellAction),
    ShellTab(ShellRoute),
    WorkspaceTab(heiko_ui_state::route::Tab),
}

impl PhoneTabTarget {
    fn activate(self, state: &mut RuneShellState) {
        match self {
            Self::Shell(action) => state.apply(action),
            Self::ShellTab(route) => {
                state.apply(ShellAction::Navigate(route));
                state.back_stack.clear();
            }
            Self::WorkspaceTab(tab) => state.switch_workspace_tab(tab),
        }
    }
}

fn phone_tab_bar(s: &RuneShellState, t: &Theme) -> El {
    let attention = s.attention_count();
    let drawer = s.overlay.is_phone_drawer();
    let (
        (inbox_active, inbox_target),
        (issues_active, issues_target),
        (runs_active, runs_target),
        (more_active, more_target),
    ) = if s.workspace_backed {
        let active_tab = s.with_workspace(|ws| ws.route().tab());
        (
            (
                !drawer && active_tab == heiko_ui_state::route::Tab::Inbox,
                PhoneTabTarget::WorkspaceTab(heiko_ui_state::route::Tab::Inbox),
            ),
            (
                !drawer && active_tab == heiko_ui_state::route::Tab::Issues,
                PhoneTabTarget::WorkspaceTab(
                    heiko_ui_state::route::Tab::Issues,
                ),
            ),
            (
                !drawer && active_tab == heiko_ui_state::route::Tab::Runs,
                PhoneTabTarget::WorkspaceTab(heiko_ui_state::route::Tab::Runs),
            ),
            (
                drawer || active_tab == heiko_ui_state::route::Tab::More,
                PhoneTabTarget::Shell(ShellAction::TogglePhoneDrawer),
            ),
        )
    } else {
        (
            (
                !drawer && s.route == ShellRoute::Inbox,
                PhoneTabTarget::ShellTab(ShellRoute::Inbox),
            ),
            (
                !drawer
                    && matches!(
                        s.route,
                        ShellRoute::Issues | ShellRoute::Issue(_)
                    ),
                PhoneTabTarget::ShellTab(ShellRoute::Issues),
            ),
            (
                !drawer
                    && matches!(
                        s.route,
                        ShellRoute::Runs
                            | ShellRoute::Run(_)
                            | ShellRoute::NewRun
                            | ShellRoute::Plan(_)
                            | ShellRoute::PullRequest(_)
                            | ShellRoute::Compare { .. }
                    ),
                PhoneTabTarget::ShellTab(ShellRoute::Runs),
            ),
            (
                drawer
                    || matches!(
                        s.route,
                        ShellRoute::More
                            | ShellRoute::History
                            | ShellRoute::Plugins
                            | ShellRoute::Models
                            | ShellRoute::Repositories
                            | ShellRoute::Workspace
                            | ShellRoute::Active
                    ),
                PhoneTabTarget::Shell(ShellAction::TogglePhoneDrawer),
            ),
        )
    };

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
            inbox_active,
            inbox_target,
            t,
        ))
        .child(phone_tab(
            "tab-issues",
            Icon::Runs,
            "Issues",
            None,
            issues_active,
            issues_target,
            t,
        ))
        .child(phone_tab(
            "tab-runs",
            Icon::Goal,
            "Runs",
            None,
            runs_active,
            runs_target,
            t,
        ))
        .child(phone_tab(
            "tab-more",
            Icon::Plus,
            "More",
            None,
            more_active,
            more_target,
            t,
        ))
}

fn phone_tab(
    key: &'static str,
    glyph: Icon,
    label: &'static str,
    badge: Option<String>,
    active: bool,
    target: PhoneTabTarget,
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
            target.clone().activate(state);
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
            sidebar(s, drawer_w, true, 0.0, t)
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

#[derive(Clone)]
enum SearchTarget {
    Shell(ShellRoute),
    Workspace(Route),
    PluginLink(&'static str, heiko_ui_plugin::Link),
    Project(String),
    Repository(heiko_ui_plugin::RepoId),
}

impl SearchTarget {
    fn activate(self, state: &mut RuneShellState, tx: &mut Tx) {
        match self {
            Self::Shell(route) => state.apply(ShellAction::Navigate(route)),
            Self::Workspace(route) => state.navigate_workspace(route),
            Self::PluginLink(plugin, link) => {
                let target = link_to_route(state, plugin, link);
                state.navigate_workspace(target);
            }
            Self::Project(id) => {
                state.apply(ShellAction::SelectProject(id));
                state.apply(ShellAction::CloseSearch);
            }
            Self::Repository(id) => {
                state.apply(ShellAction::Navigate(ShellRoute::Repositories));
                state.repo_row_menu = state
                    .repositories
                    .iter()
                    .any(|repo| repo.id == id)
                    .then(|| id.clone());
                if state.repo_row_menu.is_some() {
                    tx.scroll_into_view_in(
                        "repositories-scroll",
                        format!("repo-card-{}", id.0),
                    );
                }
            }
        }
    }
}

fn desktop_phones_route(s: &RuneShellState, is_phone: bool) -> Option<Route> {
    if is_phone || !s.workspace_backed {
        return None;
    }
    let erased = heiko_ui_state::plugins::registry().get("heiko-phones")?;
    let pages = erased.pages();
    let first_page = pages.first()?;
    Some(Route::Plugin {
        plugin: "heiko-phones".to_owned(),
        page: first_page.name.to_owned(),
        params: Default::default(),
    })
}

fn search_palette_overlay(
    s: &RuneShellState,
    width: f32,
    height: f32,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let raw_query = s.search_input.text.trim();
    let query = raw_query.to_ascii_lowercase();
    let matches = |haystack: &str| {
        query.is_empty() || haystack.to_ascii_lowercase().contains(&query)
    };
    let modal_w = (width - sp(8.0)).clamp(240.0, 520.0).min(width);
    let dialog_max_h = (height - size::DIALOG_TOP - sp(8.0)).max(200.0);
    let results_max_h = (dialog_max_h - 84.0).max(120.0);

    // Each result, in order: key, icon, label, meta and where it goes.
    let mut found: Vec<(String, Option<El>, String, String, SearchTarget)> =
        Vec::new();
    let mut push_result = |key: String,
                           leading: Option<El>,
                           label: String,
                           meta: &str,
                           target: SearchTarget| {
        found.push((key, leading, label, meta.to_owned(), target));
    };

    // 1. Core screens (with desktop Phones routed to the `heiko-phones` plugin).
    let phones_target = desktop_phones_route(s, layout.is_phone())
        .map(SearchTarget::Workspace)
        .unwrap_or(SearchTarget::Shell(ShellRoute::Pairing));
    let mut routes: Vec<(&str, &str, SearchTarget)> = vec![
        ("Inbox", "inbox", SearchTarget::Shell(ShellRoute::Inbox)),
        (
            "New run",
            "new-run",
            SearchTarget::Shell(ShellRoute::NewRun),
        ),
        (
            "History",
            "history",
            SearchTarget::Shell(ShellRoute::History),
        ),
        (
            "Models and accounts",
            "models",
            SearchTarget::Shell(ShellRoute::Models),
        ),
        (
            "Plugins",
            "plugins",
            SearchTarget::Shell(ShellRoute::Plugins),
        ),
        (
            "Workspace",
            "workspace",
            SearchTarget::Shell(ShellRoute::Workspace),
        ),
        (
            "Active work",
            "active",
            SearchTarget::Shell(ShellRoute::Active),
        ),
        (
            "Repositories",
            "repositories",
            SearchTarget::Shell(ShellRoute::Repositories),
        ),
        ("Phones", "pairing", phones_target),
    ];
    if s.workspace_backed && s.selected_project.is_some() {
        routes.insert(
            2,
            (
                "Issues",
                "issues",
                SearchTarget::Workspace(Route::Issues {
                    view: IssuesView::Board,
                    column: None,
                    filters: Default::default(),
                }),
            ),
        );
    }

    for (title, slug, target) in routes {
        if matches(title) {
            push_result(
                format!("search-route-{slug}"),
                None,
                title.to_owned(),
                "screen",
                target,
            );
        }
    }

    // 2. Project plugin pages (Memory, Constitution, Suggestions, MCP servers, etc.).
    if s.workspace_backed
        && let Some(proj_id) = s.selected_project.clone()
    {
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
            if matches(&entry.label) || matches(plugin) {
                push_result(
                    format!("search-page-{plugin}-{idx}"),
                    None,
                    entry.label.clone(),
                    "project",
                    SearchTarget::PluginLink(plugin, entry.to),
                );
            }
        }
    }

    // 3. Runs (match by title or id).
    for run in &s.runs {
        if matches(&run.title) || matches(&run.id) {
            let st: State = run_state(run);
            push_result(
                format!("search-run-{}", run.id),
                Some(pieces::status_icon(st, t)),
                run.title.clone(),
                run.status.label(),
                SearchTarget::Shell(ShellRoute::Run(run.id.clone())),
            );
        }
    }

    // 4. Project issues (match by title or id).
    if s.workspace_backed
        && let Some(proj_id) = s.selected_project.clone()
    {
        let at = AtProject {
            project: proj_id.into(),
        };
        for (_plugin, book) in contributions_by(s, points::ISSUES, &at) {
            for issue in &book.issues {
                if matches(&issue.title) || matches(&issue.id) {
                    push_result(
                        format!("search-issue-{}", issue.id),
                        None,
                        issue.title.clone(),
                        &issue.id,
                        SearchTarget::Workspace(Route::issue(issue.id.clone())),
                    );
                }
            }
        }
    }

    // 5. App-level plugin search contributions.
    if s.workspace_backed {
        for (idx, (plugin, entry)) in
            contributions_by(s, points::SEARCH, &AtApp)
                .into_iter()
                .enumerate()
        {
            if matches(&entry.label) || matches(plugin) {
                push_result(
                    format!("search-plugin-{plugin}-{idx}"),
                    Some(icon(entry.icon, IconSize::BASE, t.muted)),
                    entry.label.clone(),
                    plugin,
                    SearchTarget::PluginLink(plugin, entry.to),
                );
            }
        }
    }

    // 6. Projects & repositories (shown when filtering so default list stays focused).
    if !query.is_empty() {
        for proj in &s.projects {
            if matches(&proj.name) || matches(&proj.id) {
                push_result(
                    format!("search-project-{}", proj.id),
                    None,
                    proj.name.clone(),
                    "project",
                    SearchTarget::Project(proj.id.clone()),
                );
            }
        }
        for repo in &s.repositories {
            if matches(&repo.name) || matches(&repo.branch) {
                push_result(
                    format!("search-repo-{}", repo.name),
                    None,
                    repo.name.clone(),
                    "repo",
                    SearchTarget::Repository(repo.id.clone()),
                );
            }
        }
    }

    // The active result (issue #107): highlighted, selected for
    // assistive technology, and the search field's active descendant.
    let active = s.search_cursor.active(found.len());
    let keys: Vec<String> = found.iter().map(|f| f.0.clone()).collect();
    let targets: Vec<SearchTarget> =
        found.iter().map(|f| f.4.clone()).collect();
    let active_key = active.map(|i| keys[i].clone()).unwrap_or_default();
    let mut result_rows: Vec<El> = Vec::new();
    for (index, (key, leading, label, meta, target)) in
        found.into_iter().enumerate()
    {
        let is_active = active == Some(index);
        result_rows.push(
            pieces::menu_row(
                leading,
                &label,
                Some(pieces::row_meta(meta, t)),
                is_active,
                t,
            )
            .key(key)
            .role("button")
            .label(label)
            .focusable(true)
            .focus_selected(is_active)
            .motion(tok::motion::SNAPPY)
            .on_press_tx(move |state: &mut RuneShellState, tx| {
                target.clone().activate(state, tx);
            }),
        );
    }

    if result_rows.is_empty() {
        result_rows.push(
            el().key("search-empty")
                .w_full()
                .px(sp(2.5))
                .py(sp(3.0))
                .child(
                    text(format!("No matches for \"{raw_query}\""))
                        .font(text_style(Type::BODY))
                        .color(t.dim),
                ),
        );
    }

    let results = col().w_full().min_w(0.0).gap(sp(0.5)).children(result_rows);

    let mut input = text_input(&s.search_input, text_style(Type::BODY))
        .key("search-input")
        .label("Search")
        .single_line()
        .autofocus()
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder("Jump to a screen, run, or issue", t.dim)
        .active_descendant(active_key.clone())
        .on_edit(edit_access(|state: &mut RuneShellState| {
            &mut state.search_input
        }))
        // A new query starts over at its first result.
        .on_input_change(|state: &mut RuneShellState, tx| {
            state.search_cursor.reset();
            tx.scroll_to_instant("search-results", 0.0, 0.0);
        });
    if !targets.is_empty() {
        let targets = targets.clone();
        input = input.on_submit(move |state: &mut RuneShellState, tx| {
            // Enter opens the active result, exactly (issue #107).
            if let Some(index) = state.search_cursor.active(targets.len()) {
                targets[index].clone().activate(state, tx);
            }
        });
    }
    // Up and Down move the active result while the field keeps focus.
    let arrows =
        move |state: &mut RuneShellState, ev: &KeyEvent, tx: &mut Tx| {
            let by = match ev.key {
                Key::Up => -1,
                Key::Down => 1,
                _ => return false,
            };
            if let Some(index) = state.search_cursor.step(keys.len(), by) {
                tx.scroll_into_view_in("search-results", keys[index].clone());
            }
            true
        };

    let modal = col()
        .key("search-palette-dialog")
        .role("dialog")
        .label("Search")
        .modal(true, |state: &mut RuneShellState| {
            state.apply(ShellAction::CloseSearch);
        })
        .on_key_preview(arrows)
        .w(modal_w)
        .max_h(dialog_max_h)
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
                .child(input)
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
                .key("search-results")
                .w_full()
                .min_w(0.0)
                .max_h(results_max_h)
                .on_layout_any(move |_, tx| {
                    if !active_key.is_empty() {
                        tx.scroll_into_view_in(
                            "search-results",
                            active_key.clone(),
                        );
                    }
                })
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
        .fill(t.scrim)
        .transition(Transition::opacity())
        .child(modal)
}

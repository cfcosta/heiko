//! Everything around the screens (ADR 0075): the sidebar, and the
//! phone's bars and its list of runs.
//!
//! The sidebar reads top to bottom: heiko's mark, the switcher of
//! repositories, New run, Search, Inbox, the open repository's runs,
//! what plugins keep for it, the agents, and what is the same everywhere.
//! A run says where it stands with one icon
//! ([`crate::attention::run_state`]), never a word.

use std::collections::{HashMap, HashSet};

use gpui::{
    Anchor,
    AnyElement,
    Context,
    Div,
    IntoElement,
    SharedString,
    Stateful,
    anchored,
    deferred,
    div,
    point,
    prelude::*,
};
use heiko_ui_plugin::{
    KindPlace,
    Link,
    NavEntry,
    ProjectId,
    RepoKind,
    points::{self, AtApp, AtProject},
};

use super::{
    BarsLook,
    ItemLook,
    SquareLook,
    badge,
    bars,
    brand,
    icon,
    item_row,
    item_row_of,
    kbd,
    menu_row,
    menu_rule,
    name_tag,
    phone_back,
    phone_nav,
    phone_nav_item,
    phone_project,
    phone_project_waiting,
    phone_tabs,
    phone_top_bar,
    project_square,
    project_switcher,
    row_meta,
    side_foot,
    side_row,
    side_section,
    side_tree,
    sidebar as side_column,
    status_icon,
    sub_heading,
    switcher_menu,
    tab_with,
    touch_icon_button,
    touch_row,
};
use crate::{
    assets::{Icon, State},
    attention::{self, Attention, Queued, count, rest_state},
    catalog::{CheckoutStatus, Repo},
    repos::{ProjectRows, TreeOf, TreeRow},
    route::{Route, Tab},
    theme::{Design as _, IconSize, Theme, Type, size, sp, weight},
    view::{ChildRun, Origin, RunView},
    workspace::Workspace,
};

/// How many other projects the switcher shows as squares; its menu
/// lists them all.
pub const SQUARES_SHOWN: usize = 3;

/// How many jobs the sidebar's activity lists one by one; more collapse
/// to a count, the first of them shown.
pub const JOBS_SHOWN: usize = 2;

/// A row the person can press: `row` under an id, for the caller's
/// click.
fn pressed(id: impl Into<SharedString>, row: Div) -> Stateful<Div> {
    div().id(id.into()).flex_shrink_0().child(row)
}

/// A pressed row that opens `route`.
fn to(
    row: Stateful<Div>,
    route: Route,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    row.on_click(
        cx.listener(move |ws, _, _, cx| ws.navigate(route.clone(), cx)),
    )
    .into_any_element()
}

/// A line icon before a row's label.
fn glyph(glyph: Icon, t: &Theme) -> AnyElement {
    icon(glyph, IconSize::BASE, t.text_soft).into_any_element()
}

/// The desktop sidebar.
pub fn sidebar(ws: &Workspace, t: &Theme, cx: &mut Context<Workspace>) -> Div {
    let open = ws.open_project();
    let listed = open
        .as_ref()
        .is_some_and(|id| ws.catalog.is_listed_project(id));
    let home = div()
        .id("home")
        .flex_shrink_0()
        .cursor_pointer()
        .child(brand(t))
        .on_click(cx.listener(|ws, _, _, cx| ws.open_inbox(false, cx)));
    let new_run = listed.then(|| {
        pressed(
            "new-run",
            side_row(
                Some(glyph(Icon::Plus, t)),
                "New run",
                Some(kbd("ctrl n", t).into_any_element()),
                ws.route == Route::NewRun,
                t,
            ),
        )
        .on_click(cx.listener(|ws, _, window, cx| ws.start_new_run(window, cx)))
    });
    let search = pressed(
        "search-row",
        side_row(
            Some(glyph(Icon::Search, t)),
            "Search",
            Some(kbd("ctrl k", t).into_any_element()),
            false,
            t,
        ),
    )
    .on_click(cx.listener(|ws, _, window, cx| ws.open_search(window, cx)));
    let mut body: Vec<AnyElement> = Vec::new();
    match &open {
        Some(id) => {
            body.push(side_section("Runs", t).into_any_element());
            body.extend(runs(ws, id, t, cx));
            body.push(side_section("Project", t).into_any_element());
            body.extend(project_rows(ws, id, false, t, cx));
        }
        None => body.push(quiet("No projects yet.", t)),
    }
    side_column(t)
        .h_full()
        .child(home)
        .child(switcher(ws, open.as_ref(), false, t, cx))
        .children(new_run)
        .child(search)
        .child(inbox(ws, t, cx))
        .child(
            div()
                .id("sidebar")
                .flex_1()
                .min_h(size::NONE)
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .children(body),
        )
        .children(activity(ws, t, cx))
        .child(side_foot().flex_shrink_0().children(foot(ws, false, t, cx)))
}

/// Quiet words where a list would be.
fn quiet(text: impl Into<SharedString>, t: &Theme) -> AnyElement {
    div()
        .flex_shrink_0()
        .px(sp(2.))
        .py(sp(1.5))
        .typeset(Type::CAPTION)
        .text_color(t.dim)
        .child(text.into())
        .into_any_element()
}

/// Inbox, with how many things wait on the person in the open
/// project.
fn inbox(ws: &Workspace, t: &Theme, cx: &mut Context<Workspace>) -> AnyElement {
    let waits = ws.inbox_count();
    pressed(
        "inbox",
        side_row(
            None,
            "Inbox",
            (waits > 0).then(|| {
                // The count tells the test probe what it says.
                heiko_ui_kit::probe::attach(
                    badge(waits.to_string(), true, t),
                    "inbox",
                    "inbox-count",
                    waits.to_string(),
                )
                .into_any_element()
            }),
            matches!(ws.route, Route::Inbox { .. }),
            t,
        ),
    )
    .on_click(cx.listener(|ws, _, _, cx| ws.open_inbox(false, cx)))
    .into_any_element()
}

/// The letters on each project's square, by its name: its first
/// letter, and a second one for a name that starts as one before it
/// does, the first of its letters that tells it from the others.
pub fn switcher_letters<'a>(
    names: impl Iterator<Item = &'a str>,
) -> HashMap<String, String> {
    let names: Vec<(&str, Vec<char>)> = names
        .map(|name| {
            let letters = name
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect();
            (name, letters)
        })
        .collect();
    let mut taken: HashSet<String> = HashSet::new();
    let mut shown = HashMap::new();
    for (name, letters) in &names {
        let Some(first) = letters.first() else {
            shown.insert((*name).to_owned(), "?".to_owned());
            continue;
        };
        let capital: String = first.to_uppercase().collect();
        let label = if !taken.contains(&capital) {
            capital
        } else {
            // The first pair no square before it took; with none left,
            // its first two letters.
            letters[1..]
                .iter()
                .map(|second| format!("{capital}{second}"))
                .find(|pair| !taken.contains(pair))
                .or_else(|| {
                    letters.get(1).map(|second| format!("{capital}{second}"))
                })
                .unwrap_or(capital)
        };
        taken.insert(label.clone());
        shown.insert((*name).to_owned(), label);
    }
    shown
}

/// The letters of every listed project, and of `open`, by project id.
fn letters(
    ws: &Workspace,
    open: Option<&ProjectId>,
) -> HashMap<ProjectId, String> {
    let projects: Vec<&crate::catalog::Project> = ws
        .catalog
        .listed_projects()
        .chain(
            open.filter(|id| !ws.catalog.is_listed_project(id))
                .and_then(|id| ws.catalog.project(id)),
        )
        .collect();
    // By name, as two projects may share one: the same letters then.
    let by_name =
        switcher_letters(projects.iter().map(|project| project.name.as_str()));
    projects
        .into_iter()
        .map(|project| {
            let letters = by_name
                .get(&project.name)
                .cloned()
                .unwrap_or_else(|| "?".into());
            (project.id.clone(), letters)
        })
        .collect()
}

/// The switcher: the open project's square and name, the others as
/// squares, and one that starts a new project. Pressing it opens its
/// menu. `phone` is the phone's top bar: the name and a chevron alone.
fn switcher(
    ws: &Workspace,
    open: Option<&ProjectId>,
    phone: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let adds = !ws.draws_remote_views();
    let Some(open) = open else {
        let head = if phone {
            phone_project("+", "New project", t)
        } else {
            project_switcher("+", "New project", Vec::new(), t)
        };
        return div()
            .id("new-project")
            .flex_shrink_0()
            .min_w(size::NONE)
            .cursor_pointer()
            .child(head)
            .when(adds, |head| {
                head.on_click(cx.listener(|ws, _, _, cx| ws.new_project(cx)))
            })
            .into_any_element();
    };
    let letters = letters(ws, Some(open));
    let of =
        |id: &ProjectId| letters.get(id).cloned().unwrap_or_else(|| "?".into());
    let name = ws.catalog.project_name(open).to_owned();
    let others: Vec<_> = ws
        .catalog
        .listed_projects()
        .filter(|project| &project.id != open)
        .map(|project| (project, ws.waiting_count(&project.id)))
        .collect();
    let other_waits: usize = others.iter().map(|(_, waits)| *waits).sum();
    let head = if phone {
        phone_project_waiting(of(open), name, other_waits, t)
    } else {
        let mut rest: Vec<AnyElement> = others
            .iter()
            .take(SQUARES_SHOWN)
            .map(|(project, waits)| {
                let choose = project.id.clone();
                let look = if *waits > 0 {
                    SquareLook::Waiting
                } else {
                    SquareLook::Dim
                };
                let selector = if *waits > 0 {
                    format!("tile-waiting:{}:{waits}", project.name)
                } else {
                    format!("tile:{}", project.name)
                };
                div()
                    .id(SharedString::from(format!("tile-{}", project.name)))
                    .debug_selector(move || selector.clone())
                    .cursor_pointer()
                    .child(project_square(of(&project.id), look, t))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        cx.stop_propagation();
                        ws.choose_project(&choose, cx)
                    }))
                    .into_any_element()
            })
            .collect();
        let overflow_waits: usize = others
            .iter()
            .skip(SQUARES_SHOWN)
            .map(|(_, waits)| *waits)
            .sum();
        if overflow_waits > 0 {
            rest.push(
                badge(overflow_waits.to_string(), true, t)
                    .debug_selector(|| "overflow-projects-waiting".into())
                    .into_any_element(),
            );
        }
        if adds {
            rest.push(
                div()
                    .id("new-project")
                    .cursor_pointer()
                    .child(project_square(
                        icon(Icon::Plus, IconSize::TINY, t.text_soft),
                        SquareLook::Dim,
                        t,
                    ))
                    .on_click(cx.listener(|ws, _, _, cx| {
                        cx.stop_propagation();
                        ws.new_project(cx)
                    }))
                    .into_any_element(),
            );
        }
        project_switcher(of(open), name, rest, t)
    };
    div()
        .id("switcher")
        .flex_shrink_0()
        .min_w(size::NONE)
        .cursor_pointer()
        .child(head)
        .on_click(cx.listener(move |ws, _, _, cx| ws.toggle_switcher(cx)))
        .when(ws.switcher_open, |head| {
            head.child(switcher_popup(ws, open, t, cx))
        })
        .into_any_element()
}

/// The switcher's menu: every project with how many things wait in
/// its inbox, a rule, and New project. What is a project's own (what
/// plugins keep for it, and removing it) is on its Repositories screen
/// ([`project_menu`]).
fn switcher_popup(
    ws: &Workspace,
    open: &ProjectId,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let letters = letters(ws, Some(open));
    let mut rows: Vec<AnyElement> = ws
        .catalog
        .listed_projects()
        .map(|project| {
            let id = project.id.clone();
            let current = &id == open;
            let waits = ws.waiting_count(&id);
            let square = project_square(
                letters.get(&id).cloned().unwrap_or_else(|| "?".into()),
                // In the menu the open one is filled (`.pop .sq.cur`).
                if current {
                    SquareLook::Filled
                } else if waits > 0 {
                    SquareLook::Waiting
                } else {
                    SquareLook::Dim
                },
                t,
            );
            pressed(
                format!("menu-project-{}", project.name),
                menu_row(
                    Some(square.into_any_element()),
                    project.name.clone(),
                    (waits > 0).then(|| {
                        badge(waits.to_string(), true, t).into_any_element()
                    }),
                    current,
                    t,
                ),
            )
            .on_click(cx.listener(move |ws, _, _, cx| {
                cx.stop_propagation();
                ws.choose_project(&id, cx)
            }))
            .into_any_element()
        })
        .collect();
    if !ws.draws_remote_views() {
        rows.push(menu_rule(t).into_any_element());
        rows.push(
            pressed(
                "menu-new-project",
                menu_row(
                    Some(glyph(Icon::Plus, t)),
                    "New project",
                    None,
                    false,
                    t,
                ),
            )
            .debug_selector(|| "menu-new-project".to_owned())
            .on_click(cx.listener(|ws, _, _, cx| {
                cx.stop_propagation();
                ws.new_project(cx)
            }))
            .into_any_element(),
        );
    }
    let menu = div()
        .id("project-menu")
        .child(switcher_menu(rows, t))
        .occlude()
        .on_mouse_down_out(cx.listener(|ws, _, _, cx| {
            ws.switcher_open = false;
            cx.notify();
        }));
    deferred(
        anchored()
            .anchor(Anchor::TopLeft)
            .offset(point(gpui::px(0.), gpui::px(0.)))
            .snap_to_window_with_margin(gpui::px(8.))
            .child(menu),
    )
    .with_priority(1)
}

/// What is the project `about`'s own, as a menu its Repositories screen
/// opens: what plugins keep per project (`points::PROJECT_MENU`), then
/// heiko's own way to stop listing it. Nothing for a project the person
/// does not list.
pub fn project_menu(
    ws: &Workspace,
    about: &ProjectId,
    phone: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<AnyElement> {
    if !ws.catalog.is_listed_project(about) {
        return None;
    }
    let mut rows = ws.drawn(
        points::PROJECT_MENU,
        &AtProject {
            project: about.clone(),
        },
        cx,
    );
    if !phone {
        let remove = about.clone();
        rows.push(
            pressed(
                "menu-remove",
                menu_row(None, "Remove from heiko", None, false, t),
            )
            .debug_selector(|| "menu-remove".to_owned())
            .text_color(t.red)
            .on_click(cx.listener(move |ws, _, _, cx| {
                cx.stop_propagation();
                ws.remove_project(&remove, cx)
            }))
            .into_any_element(),
        );
    }
    if rows.is_empty() {
        return None;
    }
    Some(
        div()
            .id("own-project-menu")
            .child(switcher_menu(rows, t))
            .occlude()
            .on_mouse_down_out(cx.listener(|ws, _, _, cx| {
                ws.close_project_menu(cx);
            }))
            .into_any_element(),
    )
}

/// `rows`, each `depth` levels in, as a tree: the rows under a row sit
/// in a [`side_tree`] after it.
fn nest(
    rows: &mut std::iter::Peekable<std::vec::IntoIter<(usize, AnyElement)>>,
    depth: usize,
    t: &Theme,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    while let Some((level, _)) = rows.peek() {
        if *level < depth {
            break;
        }
        if *level > depth {
            let under = nest(rows, depth + 1, t);
            out.push(side_tree(under, t).into_any_element());
        } else if let Some((_, row)) = rows.next() {
            out.push(row);
        }
    }
    out
}

/// The open project's runs: each root run with its forks and
/// sub-agents under it, then the way to the older ones.
fn runs(
    ws: &Workspace,
    project: &ProjectId,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let Some(chats) = ws.rows_of_project(project) else {
        return vec![quiet("No runs yet.", t)];
    };
    let mut rows = run_rows(ws, &chats, 0, None, t, cx);
    if chats.older > 0 {
        let name = project.clone();
        rows.push(
            pressed(
                format!("older-{}", chats.project.name),
                side_row(None, count(chats.older, "older run"), None, false, t)
                    .typeset(Type::CAPTION)
                    .font_weight(weight::REGULAR)
                    .text_color(t.dim),
            )
            .on_click(
                cx.listener(move |ws, _, _, cx| ws.show_older_runs(&name, cx)),
            )
            .into_any_element(),
        );
    }
    if rows.is_empty() {
        rows.push(quiet("No runs yet.", t));
    }
    rows
}

/// The rows of a project's chats, as a tree. `shift` levels are
/// taken off every row, and `skip` is left out: an agent's rows leave
/// out its conversation, whose row stands above them.
fn run_rows(
    ws: &Workspace,
    chats: &ProjectRows<'_>,
    shift: usize,
    skip: Option<&heiko_agent::tool::RunId>,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let current = ws.shown_run().map(|run| ws.listed_as(run).clone());
    let on_run = matches!(ws.route, Route::Run(_));
    let rows: Vec<(usize, AnyElement)> = ws
        .project_tree(chats)
        .into_iter()
        .filter(|row| {
            !matches!(row, TreeRow::Run { run, .. } if Some(&run.id) == skip)
        })
        .map(|row| match row {
            TreeRow::Run {
                run, depth, folded, ..
            } => {
                let active = on_run && current.as_ref() == Some(&run.id);
                (
                    depth.saturating_sub(shift),
                    run_row(ws, run, active, folded, t, cx),
                )
            }
            TreeRow::Child { child, depth, .. } => (
                depth.saturating_sub(shift),
                child_row(ws, &row, child, t, cx),
            ),
        })
        .collect();
    nest(&mut rows.into_iter().peekable(), 0, t)
}

/// A conversation in the tree: its icon and its title. One with replies
/// not read yet is in bold. Hovering it offers to close it, unless it
/// is its repository's main chat, a sub-agent at work, or ended for
/// good. Choosing the one on screen folds what is under it away, or
/// shows it again.
fn run_row(
    ws: &Workspace,
    run: &RunView,
    active: bool,
    folded: Option<bool>,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let route = Route::Run(run.id.clone());
    let hovered = ws.hovered_run.as_ref() == Some(&run.id);
    let unread = ws.unread(run);
    let ended = ws.has_ended(run);
    // Live sub-agents are stopped from the crew's tray; finished ones
    // close like any other finished chat.
    let sub_agent = matches!(run.origin, Origin::SubAgent { .. });
    let closes = hovered && !ended && !(sub_agent && run.status.is_live());
    let (hover_id, close_id, fold_id) =
        (run.id.clone(), run.id.clone(), run.id.clone());
    let close = closes.then(|| {
        div()
            .id("close-run")
            .flex()
            .items_center()
            .justify_center()
            .size(size::BADGE)
            .child(icon(Icon::Close, IconSize::TINY, t.text_soft))
            .on_click(cx.listener(move |ws, _, _, cx| {
                cx.stop_propagation();
                ws.close_run(&close_id, cx)
            }))
            .into_any_element()
    });
    let row = side_row(
        Some(status_icon(ws.run_state(run), t).into_any_element()),
        run.title.clone(),
        close,
        active,
        t,
    )
    .when(unread > 0 && !active, |row| {
        row.font_weight(weight::STRONG).text_color(t.text)
    })
    .when(ended && !active, |row| row.text_color(t.dim));
    pressed(format!("run-{}", run.id), row)
        .on_hover(cx.listener(move |ws, hovered: &bool, _, cx| {
            ws.hover_run(&hover_id, *hovered, cx)
        }))
        .on_click(cx.listener(move |ws, _, _, cx| {
            if active && folded.is_some() {
                ws.toggle_fold(&fold_id, cx)
            } else {
                ws.navigate(route.clone(), cx)
            }
        }))
        .into_any_element()
}

/// A child the workspace has no conversation for: a fork opens the
/// comparison with its run.
fn child_row(
    ws: &Workspace,
    row_of: &TreeRow<'_>,
    child: &ChildRun,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let route = row_of.route();
    let active = route.as_ref() == Some(&ws.route);
    let row = pressed(
        format!("child-{}", child.id),
        side_row(
            Some(
                status_icon(rest_state(&child.status, None), t)
                    .into_any_element(),
            ),
            child.title.clone(),
            None,
            active,
            t,
        ),
    );
    match route {
        Some(route) => to(row, route, cx),
        None => row.into_any_element(),
    }
}

/// What a plugin's row ends with: a quiet badge for a count (`8 notes`
/// is 8), or its small print. Never a mark that asks for the person:
/// what needs them is in the inbox (ADR 0075).
fn nav_trailing(entry: &NavEntry, t: &Theme) -> Option<AnyElement> {
    let detail = entry.detail.as_ref()?;
    let digits: String =
        detail.chars().take_while(char::is_ascii_digit).collect();
    // None of something is no count at all.
    if digits.chars().all(|digit| digit == '0') && !digits.is_empty() {
        return None;
    }
    Some(if digits.is_empty() {
        row_meta(detail.clone(), t).into_any_element()
    } else {
        // The count tells the test probe what it says.
        heiko_ui_kit::probe::attach(
            badge(digits.clone(), false, t),
            digits.clone(),
            "count",
            digits,
        )
        .into_any_element()
    })
}

/// The row of something a plugin lists.
fn nav_row(
    id: String,
    entry: &NavEntry,
    on: bool,
    touch: bool,
    t: &Theme,
) -> Stateful<Div> {
    pressed(
        id,
        place_row(
            touch,
            None,
            entry.label.clone(),
            nav_trailing(entry, t),
            on,
            t,
        ),
    )
}

/// A sidebar's row, or a phone's More's when `touch`.
fn place_row(
    touch: bool,
    leading: Option<AnyElement>,
    label: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    on: bool,
    t: &Theme,
) -> Div {
    if touch {
        touch_row(leading, label, trailing, on, t)
    } else {
        side_row(leading, label, trailing, on, t)
    }
}

/// The route of a link a plugin lists under `project`: its page, of
/// that project.
fn project_link(
    ws: &Workspace,
    link: &Link,
    project: &ProjectId,
) -> Option<Route> {
    let mut link = link.clone();
    if let Some(value) = link.params.get_mut(crate::route::PROJECT_PARAM)
        && value.is_empty()
    {
        *value = project.0.clone();
    }
    ws.link_route(&link, None)
}

/// The rows of what plugins keep for `project`
/// (`points::SIDEBAR_PROJECT`): issues, memory, the constitution, MCP
/// servers, each with its count.
fn project_pages(
    ws: &Workspace,
    project: &ProjectId,
    touch: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let at = AtProject {
        project: project.clone(),
    };
    let entries = ws.contributions_by(points::SIDEBAR_PROJECT, &at);
    let issues = issues_entry(ws, project, &entries);
    entries
        .iter()
        .enumerate()
        .filter_map(|(n, (_, entry))| {
            // The row of the plugin that keeps the project's issues
            // opens the board, and is lit on it and on an issue with
            // no run; an issue's run is lit among the runs.
            if issues == Some(n) {
                let on = matches!(
                    ws.route,
                    Route::Issues { .. } | Route::Issue { .. }
                );
                return Some(to(
                    nav_row(format!("nav-{n}"), entry, on, touch, t)
                        .debug_selector(|| "nav-issues".to_owned()),
                    Route::board(),
                    cx,
                ));
            }
            let route = project_link(ws, &entry.to, project)?;
            Some(to(
                nav_row(format!("nav-{n}"), entry, ws.route == route, touch, t),
                route,
                cx,
            ))
        })
        .collect()
}

/// Which of `entries`, the rows plugins list under `project`, is the
/// row of its issues: one of the plugin that keeps the project's book
/// ([`points::ISSUES`]), its only row, or the one whose page the book's
/// own views are views of. None with no book.
fn issues_entry(
    ws: &Workspace,
    project: &ProjectId,
    entries: &[(&'static str, NavEntry)],
) -> Option<usize> {
    let (keeper, book) = ws.issue_book_of(project)?;
    let own: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, (plugin, _))| *plugin == keeper)
        .map(|(n, _)| n)
        .collect();
    if let [only] = own[..] {
        return Some(only);
    }
    // A view is the row's page with more said: every parameter of the
    // row's link is the view's too.
    own.into_iter().find(|n| {
        let link = &entries[*n].1.to;
        book.views.iter().any(|view| {
            view.link.page == link.page
                && link.params.iter().all(|(name, value)| {
                    view.link.params.get(name) == Some(value)
                })
        })
    })
}

/// The Project section: Repositories, with how many the project has,
/// then what plugins keep for the project. One of heiko's own
/// repositories has no such screen: its project is that one repository.
fn project_rows(
    ws: &Workspace,
    project: &ProjectId,
    touch: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    if ws.catalog.is_listed_project(project) {
        let open = project.clone();
        let repos = ws.catalog.repos_of(project).len();
        rows.push(
            pressed(
                "repositories-row",
                place_row(
                    touch,
                    None,
                    "Repositories",
                    Some(badge(repos.to_string(), false, t).into_any_element()),
                    ws.route == Route::Repositories,
                    t,
                ),
            )
            .on_click(
                cx.listener(move |ws, _, _, cx| {
                    ws.open_repositories(&open, cx)
                }),
            )
            .into_any_element(),
        );
    }
    rows.extend(project_pages(ws, project, touch, t, cx));
    rows
}

/// The agents (ADR 0037), and any other kind of repository a plugin
/// makes, as the Plugins screen lists them under its plugins: a section
/// for each kind, a row for each of its repositories, and under the
/// open one its sub-agents, what plugins keep for it and its
/// repository. No board has them in the sidebar.
pub fn agents(
    ws: &Workspace,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let of = ws.tree_of();
    let mut rows = Vec::new();
    for (plugin, kind) in ws
        .repo_kinds()
        .into_iter()
        .filter(|(_, kind)| kind.place == KindPlace::Section)
    {
        rows.push(side_section(kind.title.clone(), t).into_any_element());
        let mut none = true;
        for repo in ws.catalog.of_kind(&kind.kind) {
            none = false;
            let open = of == Some(TreeOf::Agent(repo.name.clone()));
            rows.push(agent_row(ws, repo, open, t, cx));
            if open {
                rows.push(
                    side_tree(agent_rows(ws, &repo.name, t, cx), t)
                        .into_any_element(),
                );
            }
        }
        if none {
            rows.push(quiet(kind.empty.clone(), t));
        }
        rows.extend(kind_rows(ws, plugin, &kind, t, cx));
    }
    rows
}

/// A kind's own pages: the one that lists its repositories, and the one
/// that makes one.
fn kind_rows(
    ws: &Workspace,
    plugin: &str,
    kind: &RepoKind,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    if let Some(page) = ws.kind_route(plugin, &kind.page) {
        rows.push(to(
            pressed(
                format!("kind-{}", kind.kind),
                side_row(
                    None,
                    format!("All {}", kind.title.to_lowercase()),
                    None,
                    ws.route == page,
                    t,
                ),
            ),
            page,
            cx,
        ));
    }
    let new = kind.new.as_ref().and_then(|new| ws.kind_route(plugin, new));
    if let Some(new) = new {
        rows.push(to(
            pressed(
                format!("new-{}", kind.kind),
                side_row(
                    Some(glyph(Icon::Plus, t)),
                    format!("New {}", kind.kind),
                    None,
                    ws.route == new,
                    t,
                ),
            ),
            new,
            cx,
        ));
    }
    rows
}

/// How many of an agent's things wait on the person: the items of
/// its own project's inbox, what it left for them
/// (`points::WAITING`) and its chats that need them.
fn agent_needs(ws: &Workspace, name: &str) -> usize {
    ws.catalog
        .project_of_repo(name)
        .map_or(0, |project| ws.waiting_count(&project.id))
}

/// An agent's row: its conversation's icon, its name, and how many of
/// its things wait on the person. It opens its conversation.
fn agent_row(
    ws: &Workspace,
    repo: &Repo,
    open: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let name = repo.name.clone();
    let chat = ws.agent_chat(&name);
    let current = ws.shown_run().map(|run| ws.listed_as(run).clone());
    let active = open
        && matches!(ws.route, Route::Run(_))
        && chat.is_some_and(|chat| current.as_ref() == Some(&chat.id));
    let waits = agent_needs(ws, &name);
    let state = chat.map_or(State::Idle, |chat| ws.run_state(chat));
    pressed(
        format!("agent-{name}"),
        side_row(
            Some(status_icon(state, t).into_any_element()),
            name.clone(),
            (waits > 0)
                .then(|| badge(waits.to_string(), true, t).into_any_element()),
            active,
            t,
        ),
    )
    .on_click(cx.listener(move |ws, _, _, cx| ws.open_agent(&name, cx)))
    .into_any_element()
}

/// Under the open agent: its sub-agents at work, and what plugins keep
/// for it.
fn agent_rows(
    ws: &Workspace,
    name: &str,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let chat = ws.agent_chat(name);
    let mut rows = Vec::new();
    // Its row stands for the chat it talks in: what is under it is its
    // crew.
    if let Some(chats) = ws.rows_named(name) {
        // With no conversation yet, nothing is under it.
        let shift = usize::from(chat.is_some());
        rows.extend(run_rows(
            ws,
            &chats,
            shift,
            chat.map(|chat| &chat.id),
            t,
            cx,
        ));
    }
    if let Some(project) = ws.catalog.project_of_repo(name) {
        rows.extend(project_pages(ws, &project.id, false, t, cx));
    }
    rows
}

/// What is the same under every project: plugins, history, what
/// plugins list everywhere, and models and accounts.
fn foot(
    ws: &Workspace,
    touch: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    // How many of the person's own plugins have something to say: a
    // count, as every row's.
    let waiting = ws.catalog.yours_need_you();
    let yours = ws.yours_route(None);
    let on_plugins =
        ws.route == Route::Plugins || yours.as_ref() == Some(&ws.route);
    let plain = |id: &'static str, label: &'static str, on: bool| {
        pressed(id, place_row(touch, None, label, None, on, t))
    };
    let mut rows = vec![
        to(
            pressed(
                "plugins",
                place_row(
                    touch,
                    None,
                    "Plugins",
                    (waiting > 0).then(|| {
                        badge(waiting.to_string(), false, t).into_any_element()
                    }),
                    on_plugins,
                    t,
                ),
            ),
            Route::Plugins,
            cx,
        ),
        to(
            plain("history", "History", ws.route == Route::History),
            Route::History,
            cx,
        ),
    ];
    // What plugins list there.
    for (n, entry) in ws
        .contributions(points::EVERYWHERE, &AtApp)
        .into_iter()
        .enumerate()
    {
        let Some(route) = ws.link_route(&entry.to, None) else {
            continue;
        };
        rows.push(to(
            nav_row(
                format!("everywhere-{n}"),
                &entry,
                ws.route == route,
                touch,
                t,
            ),
            route,
            cx,
        ));
    }
    // Sign-ins, keys and the models runs use.
    rows.push(to(
        plain("models", "Models and accounts", ws.route == Route::Models),
        Route::Models,
        cx,
    ));
    rows
}

/// What is going on, above the sidebar's foot, only while something
/// is: a repository being imported or failing to, an update, the jobs
/// plugins run, and what plugins add (`points::ACTIVITY`).
pub fn activity(
    ws: &Workspace,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let cloning: Vec<String> = if matches!(ws.route, Route::Setup(_)) {
        Vec::new()
    } else {
        ws.setup
            .clones
            .iter()
            .filter(|clone| {
                matches!(clone.state, crate::setup::CloneState::Cloning { .. })
            })
            .map(|clone| clone.name.clone())
            .collect()
    };
    let busy = !matches!(ws.catalog.checkout, CheckoutStatus::Unknown);
    let added = ws.drawn(points::ACTIVITY, &AtApp, cx);
    let jobs = &ws.catalog.jobs;
    if !busy
        && cloning.is_empty()
        && ws.catalog.update.is_none()
        && jobs.is_empty()
        && added.is_empty()
    {
        return None;
    }
    let line = || div().min_w(size::NONE).truncate();
    let shown = if jobs.len() > JOBS_SHOWN {
        1
    } else {
        jobs.len()
    };
    Some(
        div()
            .debug_selector(|| "activity".to_owned())
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(sp(0.5))
            .px(sp(2.))
            .pt(sp(2.))
            .typeset(Type::CAPTION)
            .text_color(t.dim)
            .children(
                cloning
                    .into_iter()
                    .map(|name| line().child(format!("Cloning {name}…"))),
            )
            .children(match &ws.catalog.checkout {
                CheckoutStatus::Unknown => None,
                CheckoutStatus::Importing(name) => {
                    Some(line().child(format!("Importing {name}…")))
                }
                CheckoutStatus::Updating(name) => {
                    Some(line().child(format!("Updating {name}…")))
                }
                CheckoutStatus::Failed(name) => Some(
                    line()
                        .text_color(t.red)
                        .child(format!("{name} could not be imported")),
                ),
            })
            .children(ws.catalog.update.clone().map(|text| line().child(text)))
            .children(
                (jobs.len() > JOBS_SHOWN)
                    .then(|| line().child(format!("{} jobs", jobs.len()))),
            )
            .children(
                jobs.iter().take(shown).map(|job| job_item(ws, job, t, cx)),
            )
            .children(added),
    )
}

/// A job going on: its plugin, what it does, how far it is as bars, and
/// what it does now. Clicking it opens the page it names, or its
/// plugin's.
fn job_item(
    ws: &Workspace,
    job: &heiko_ui_plugin::JobInfo,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    /// How many bars a job's progress has.
    const BARS: usize = 8;
    let id = format!("status-job-{}-{}", job.plugin, job.name);
    let stopping = format!("{id}-stopping");
    let route = ws.job_route(job);
    let lit = (job.fraction.clamp(0., 1.) * BARS as f32).round() as usize;
    let item = div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id.clone())
        .flex()
        .items_center()
        .gap(sp(2.))
        .min_w(size::NONE)
        .child(div().flex_shrink_0().child(job.plugin.clone()))
        .child(
            div()
                .flex_shrink_0()
                .text_color(t.text_soft)
                .child(job.label.clone()),
        )
        .child(div().w(sp(10.)).flex_shrink_0().child(bars(
            lit,
            BARS,
            BarsLook::Calm,
            &[],
            t,
        )))
        .when(job.stopping, |item| {
            item.child(
                div()
                    .debug_selector(move || stopping.clone())
                    .child("stopping…"),
            )
        })
        .when(!job.stopping && !job.line.is_empty(), |item| {
            item.child(
                div().min_w(size::NONE).truncate().child(job.line.clone()),
            )
        });
    match route {
        Some(route) => item
            .cursor_pointer()
            .hover(|style| style.text_color(t.text))
            .on_click(
                cx.listener(move |ws, _, _, cx| ws.navigate(route.clone(), cx)),
            )
            .into_any_element(),
        None => item.into_any_element(),
    }
}

/// What a run's row says under its name in a phone's list, and whether
/// it is bad news: what it waits for as data (a question, a count of
/// changes, the files in conflict), else what a plugin says of it, else
/// its turn.
pub fn run_line(ws: &Workspace, run: &RunView) -> (String, bool) {
    let note = ws
        .run_rows(run)
        .into_iter()
        .next()
        .and_then(|note| note.phone_line);
    let turn = || format!("Turn {}", run.turn);
    match ws.attention(run) {
        Attention::Asks { question } => (question, false),
        Attention::ReadyToLand { changes } => (count(changes, "change"), false),
        Attention::WouldConflict { files }
        | Attention::ConflictsOnMain { files } => (
            format!("Conflicts in {}", super::queue::short(&files)),
            true,
        ),
        Attention::Queued(Queued {
            needs_confirmation: true,
            ..
        }) => ("Its conflicts changed".to_owned(), true),
        Attention::Queued(Queued { position, .. }) => {
            (format!("Lands {position} in line"), false)
        }
        Attention::Working { .. } => {
            let at = points::AtRun { run: run.info() };
            let doing: Option<String> =
                ws.contributions(points::RUN_DOING, &at).into_iter().next();
            (
                match note.or(doing) {
                    Some(doing) => format!("{} · {doing}", turn()),
                    None => turn(),
                },
                false,
            )
        }
        Attention::Failed => (note.unwrap_or_else(turn), true),
        Attention::Interrupted
        | Attention::Landed
        | Attention::Dropped
        | Attention::Idle => (note.unwrap_or_else(turn), false),
    }
}

/// An icon button of a phone's top bar.
fn touch(id: &'static str, glyph: Icon, t: &Theme) -> Stateful<Div> {
    touch_icon_button(id, glyph, t)
}

/// The way back in a phone's top bar, to the screen before.
fn back(
    ws: &Workspace,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    let _ = ws;
    div()
        .id("phone-back")
        .flex_shrink_0()
        .child(phone_back("Back", t))
        .on_click(cx.listener(|ws, _, _, cx| ws.back(cx)))
}

/// The phone's top bar above a run: back, the run's icon and name, then
/// the ways to its pane, its details and closing it.
pub fn phone_run_bar(
    ws: &Workspace,
    run: &RunView,
    pane: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let id = run.id.clone();
    // A run of an issue a plugin keeps is the issue's open tab: the
    // bar names the issue, and the tab shows the run's state.
    let of_issue = ws.book_of_run(run).is_some();
    let title = div()
        .flex()
        .items_center()
        .min_w(size::NONE)
        .gap(sp(2.))
        .when(!of_issue, |title| {
            title.child(status_icon(ws.run_state(run), t))
        })
        .child(name_tag(super::run_name(run), t).min_w(size::NONE));
    let mut actions: Vec<AnyElement> = Vec::new();
    // What a plugin shows in the run's pane.
    if pane {
        actions.push(
            touch("phone-pane", Icon::Panel, t)
                .on_click(cx.listener(|ws, _, _, cx| ws.toggle_pane(cx)))
                .into_any_element(),
        );
    }
    actions.push(
        touch("phone-details", Icon::Runs, t)
            .on_click(cx.listener(|ws, _, _, cx| ws.toggle_sheet(cx)))
            .into_any_element(),
    );
    // An issue's run closes from its sheet, as the `phone-issue`
    // board's bar has no Close.
    if !of_issue {
        actions.push(
            touch("phone-close", Icon::Close, t)
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.close_run_to_list(&id, cx)
                }))
                .into_any_element(),
        );
    }
    // An issue opened from the inbox goes back to the inbox; any other
    // goes back to the board.
    let back = if ws.came_from_inbox() {
        div()
            .id("phone-back")
            .flex_shrink_0()
            .child(phone_back("Inbox", t))
            .on_click(cx.listener(|ws, _, _, cx| ws.back(cx)))
    } else if of_issue {
        to_board(t, cx)
    } else {
        back(ws, t, cx)
    };
    phone_top_bar(back, Some(title.into_any_element()), actions, t)
}

/// The way back from an issue on a phone: to the board.
fn to_board(t: &Theme, cx: &mut Context<Workspace>) -> Stateful<Div> {
    div()
        .id("phone-back")
        .flex_shrink_0()
        .child(phone_back("Issues", t))
        .on_click(cx.listener(|ws, _, _, cx| ws.open_board(cx)))
}

/// The phone's top bar above an issue with no run: back to the board,
/// and the issue's id in its tag.
pub fn phone_issue_bar(
    ws: &Workspace,
    issue: &str,
    actions: Vec<AnyElement>,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    // One opened from the inbox goes back to it.
    let back = if ws.came_from_inbox() {
        div()
            .id("phone-back")
            .flex_shrink_0()
            .child(phone_back("Inbox", t))
            .on_click(cx.listener(|ws, _, _, cx| ws.back(cx)))
    } else {
        to_board(t, cx)
    };
    phone_top_bar(
        back,
        Some(
            name_tag(issue.to_owned(), t)
                .min_w(size::NONE)
                .into_any_element(),
        ),
        actions,
        t,
    )
}

/// The phone's top bar on every other screen: the open repository on a
/// top-level one, with search and a new run; back and the screen's name
/// on one under another.
pub fn phone_header(
    ws: &Workspace,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    // What the person did here that the computer has not taken: it goes
    // once the phone reaches it.
    let unsent = (ws.pairing.unsent > 0).then(|| {
        div()
            .flex_shrink_0()
            .pr(sp(2.))
            .typeset(Type::CAPTION)
            .text_color(t.dim)
            .child(format!("{} waiting to send", ws.pairing.unsent))
            .into_any_element()
    });
    if !ws.route.is_top_level() {
        let title = div()
            .min_w(size::NONE)
            .truncate()
            .child(ws.route_title())
            .into_any_element();
        // A plugin's page puts its head's actions here: buttons with
        // words, apart from one another and from the phone's edge as
        // the bar's icons are.
        let (_, actions) = ws.plugin_page_side(cx);
        let actions = (!actions.is_empty()).then(|| {
            div()
                .flex()
                .items_center()
                .gap(sp(1.5))
                .pr(sp(2.))
                .children(actions)
                .into_any_element()
        });
        return phone_top_bar(
            back(ws, t, cx),
            Some(title),
            unsent.into_iter().chain(actions).collect(),
            t,
        );
    }
    let open = ws.open_project();
    let listed = open
        .as_ref()
        .is_some_and(|id| ws.catalog.is_listed_project(id));
    let mut actions: Vec<AnyElement> = unsent.into_iter().collect();
    actions.push(
        touch("phone-search", Icon::Search, t)
            .on_click(
                cx.listener(|ws, _, window, cx| ws.open_search(window, cx)),
            )
            .into_any_element(),
    );
    if listed {
        actions.push(
            touch("phone-new-run", Icon::Plus, t)
                .on_click(
                    cx.listener(|ws, _, window, cx| {
                        ws.start_new_run(window, cx)
                    }),
                )
                .into_any_element(),
        );
    }
    phone_top_bar(switcher(ws, open.as_ref(), true, t, cx), None, actions, t)
}

/// The phone's Runs: the open project's runs, one row each, under a
/// way to the project's repositories.
pub fn phone_run_list(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let open = ws.open_project();
    let mut tabs =
        vec![tab_with(None, "Runs", None, true, true, t).into_any_element()];
    let mut rows: Vec<AnyElement> = Vec::new();
    if let Some(name) = &open {
        // A row of tabs has room for two, and a tab never runs off the
        // phone's side.
        let page = name.clone();
        tabs.push(
            div()
                .id("phone-project")
                .flex_shrink_0()
                .child(tab_with(None, "Project", None, false, true, t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.open_repositories(&page, cx)
                }))
                .into_any_element(),
        );
        if let Some(chats) = ws.rows_of_project(name) {
            for row in ws.project_tree(&chats) {
                let look = ItemLook {
                    touch: compact,
                    tall: compact && rows.len().is_multiple_of(2),
                    ..ItemLook::default()
                };
                rows.push(match row {
                    TreeRow::Run { run, .. } => {
                        phone_run_row(ws, run, look, t, cx)
                    }
                    TreeRow::Child { child, .. } => {
                        phone_child_row(row.route(), child, look, t, cx)
                    }
                });
            }
            if chats.older > 0 {
                let name = name.clone();
                rows.push(
                    div()
                        .id(SharedString::from(format!("phone-older-{name}")))
                        .flex()
                        .items_center()
                        .min_h(size::TOUCH)
                        .px(sp(4.))
                        .child(super::more_link(
                            count(chats.older, "older run"),
                            t,
                        ))
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.show_older_runs(&name, cx)
                        }))
                        .into_any_element(),
                );
            }
        }
    }
    let empty = ws.catalog.listed().next().is_none();
    let list = div().flex().flex_col().children(rows).when(empty, |list| {
        list.child(div().px(sp(4.)).child(super::empty(
            "No projects yet. Add one to start runs in it.",
            t,
        )))
    });
    div()
        .flex_1()
        .min_h(size::NONE)
        .flex()
        .flex_col()
        // A desktop's sidebar holds the project: the list alone, in the
        // reading column.
        .when(compact, |page| {
            page.child(phone_tabs("phone-pages", tabs, t))
        })
        .child(
            div()
                .id("phone-runs")
                .flex_1()
                .min_h(size::NONE)
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .map(|scroll| {
                    if compact {
                        scroll.child(list)
                    } else {
                        scroll.pt(sp(5.)).child(super::thread_row(list, false))
                    }
                }),
        )
}

/// More (ADR 0075): the rest of a phone's places, one row each. What
/// the open project keeps (its repositories and what plugins keep for
/// it), then what is the same under every project (Plugins, History,
/// what plugins list everywhere, Models and accounts), then the
/// repositories of each kind plugins make, an agent's.
pub fn more_list(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let mut rows: Vec<AnyElement> = Vec::new();
    if let Some(project) = ws.open_project() {
        rows.push(side_section("Project", t).into_any_element());
        rows.extend(project_rows(ws, &project, compact, t, cx));
    }
    rows.push(side_section("heiko", t).into_any_element());
    rows.extend(foot(ws, compact, t, cx));
    super::screen(
        "more",
        compact,
        div()
            .flex()
            .flex_col()
            // A desktop's rows stay in the reading column, their counts
            // beside their names.
            .when(!compact, |rows| rows.w_full().max_w(size::THREAD).mx_auto())
            .children(rows)
            .children(phone_kinds(ws, t, cx)),
    )
    .into_any_element()
}

/// The phone's repositories of each kind plugins make (`REPO_KIND`),
/// under the runs: an agent's (ADR 0037).
fn phone_kinds(
    ws: &Workspace,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<Div> {
    ws.repo_kinds()
        .into_iter()
        .filter(|(_, kind)| kind.place == KindPlace::Section)
        .filter_map(|(_, kind)| phone_kind(ws, &kind, t, cx))
        .collect()
}

/// A kind's repositories on the phone: one row each, opening its
/// conversation, with how many of its things need the person.
fn phone_kind(
    ws: &Workspace,
    kind: &RepoKind,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let agents: Vec<&Repo> = ws.catalog.of_kind(&kind.kind).collect();
    if agents.is_empty() {
        return None;
    }
    let heading = div()
        .px(sp(4.))
        .pt(sp(5.))
        .pb(sp(2.))
        .border_b_1()
        .border_color(t.border)
        .child(sub_heading(kind.title.clone(), t));
    let rows = agents.into_iter().map(|repo| {
        let name = repo.name.clone();
        let chat = ws.agent_chat(&name);
        // What a plugin says of it, else where its conversation stands.
        let line = ws
            .drawn(
                points::KIND_ROW_LINE,
                &AtProject {
                    project: repo.project.clone(),
                },
                cx,
            )
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                chat.map(|chat| run_line(ws, chat).0)
                    .unwrap_or_default()
                    .into_any_element()
            });
        let waits = agent_needs(ws, &name);
        let state = chat.map_or(State::Idle, |chat| ws.run_state(chat));
        let lead = div()
            .flex()
            .items_center()
            .gap(sp(2.))
            .child(status_icon(state, t))
            .when(waits > 0, |lead| {
                lead.child(badge(waits.to_string(), true, t))
            });
        div()
            .id(SharedString::from(format!("phone-agent-{name}")))
            .child(item_row_of(
                lead,
                name.clone(),
                None,
                line,
                ItemLook {
                    touch: true,
                    ..ItemLook::default()
                },
                t,
            ))
            .on_click(cx.listener(move |ws, _, _, cx| ws.open_agent(&name, cx)))
    });
    Some(div().flex().flex_col().child(heading).children(rows))
}

fn phone_run_row(
    ws: &Workspace,
    run: &RunView,
    look: ItemLook,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let route = Route::Run(run.id.clone());
    let (line, alert) = run_line(ws, run);
    let time = attention::time(&run.started);
    div()
        .id(SharedString::from(format!("phone-run-{}", run.id)))
        .child(item_row(
            status_icon(ws.run_state(run), t),
            run.title.clone(),
            (!time.is_empty()).then(|| time.into()),
            line,
            ItemLook {
                alert,
                answered: ws.has_ended(run),
                ..look
            },
            t,
        ))
        .on_click(
            cx.listener(move |ws, _, _, cx| ws.navigate(route.clone(), cx)),
        )
        .into_any_element()
}

fn phone_child_row(
    route: Option<Route>,
    child: &ChildRun,
    look: ItemLook,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let row = div()
        .id(SharedString::from(format!("phone-child-{}", child.id)))
        .child(item_row(
            status_icon(rest_state(&child.status, None), t),
            child.title.clone(),
            None,
            "Fork",
            look,
            t,
        ));
    match route {
        Some(route) => to(row, route, cx),
        None => row.into_any_element(),
    }
}

/// The icon of one of the phone's places.
fn tab_icon(tab: Tab) -> Icon {
    match tab {
        Tab::Inbox => Icon::Note,
        Tab::Issues => Icon::Runs,
        Tab::Runs => Icon::Goal,
        Tab::More => Icon::Plus,
    }
}

/// The bar at the phone's bottom (ADR 0075): Inbox, with how many
/// things wait on the person in the open project, Issues, Runs and
/// More; the open one lit.
pub fn phone_tab_bar(
    ws: &Workspace,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let current = ws.route.tab();
    let waits = ws.inbox_count();
    // Issues is a place while a plugin keeps the open project's.
    let issues = ws.issue_book().is_some();
    phone_nav(
        Tab::ALL
            .into_iter()
            .filter(|tab| issues || *tab != Tab::Issues)
            .map(|tab| {
                let waits = (tab == Tab::Inbox && waits > 0).then(|| {
                    badge(waits.to_string(), true, t).into_any_element()
                });
                div()
                    .id(tab.label())
                    .flex()
                    .flex_1()
                    .min_w(size::NONE)
                    .child(phone_nav_item(
                        tab_icon(tab),
                        tab.label(),
                        tab == current,
                        waits,
                        t,
                    ))
                    .on_click(
                        cx.listener(move |ws, _, _, cx| ws.switch_tab(tab, cx)),
                    )
                    .into_any_element()
            })
            .collect(),
        t,
    )
}

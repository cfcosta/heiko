//! The run's side panel (`.props`): groups of properties, one under the
//! other.
//!
//! A run of an issue a plugin keeps shows what the `issue` board of ADR
//! 0075 does and no more: the issue, the run's repositories, and "This
//! run" with its turn, model, mode and how full its context is. The
//! rest is the panel's second view, behind the Details row pinned under
//! it: what fills the context, the run's agent and start, its limits,
//! its plan, its forks and sub-agents, what plugins add, its plugins,
//! and the event log.
//!
//! Any other run, as a main chat, shows what the `tool-states` board
//! does: where the run stands, its repositories, its context, its
//! limits, its plan and its forks and sub-agents, over the Details row
//! and the event log's row. What plugins add and its plugins are the
//! second view, behind Details. The phone shows the same in a bottom
//! sheet.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};

use super::{
    BarsLook,
    BtnKind,
    BtnSize,
    bar_count,
    bars,
    bars_lit,
    btn,
    num,
    pill,
    prop_group,
    prop_row,
    repo_row,
    status_icon,
};
use crate::{
    assets::State,
    attention::rest_state,
    route::Route,
    theme::{Design as _, Theme, Type, size, sp, weight},
    view::{ChildKind, Dropped, Item, RunStatus, RunView, tokens},
    workspace::Workspace,
};

/// A state as a property's value says it. Beside a name the icon says
/// it alone; here the word is the value.
pub fn state_word(state: State) -> &'static str {
    match state {
        State::Working => "Working",
        State::Asks => "Asks you",
        State::Failing => "Stopped",
        State::Limit => "At a limit",
        State::Met => "Goal met",
        State::ReadyToLand => "Ready to land",
        State::Idle => "Done",
        State::Cap | State::Held => "Held",
        State::Flagged => "Flagged",
        State::Goal => "Has a goal",
    }
}

/// Every group of the panel, top to bottom.
pub fn groups(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    // A run of an issue a plugin keeps: the issue first, then the
    // run (ADR 0075).
    let book = ws.book_of_run(run);
    let issue = book.as_ref().and_then(|(_, book)| {
        Some((book, book.issue(run.issue.as_deref()?)?))
    });
    match issue {
        // What the board shows of an issue, and no more.
        Some((book, head)) if !ws.panel_details() => {
            let mut groups = vec![group(
                "issue",
                super::screens::issue::standing(ws, book, head, t, cx),
            )];
            if let Some(prs) = super::screens::issue::pull_requests(head, t) {
                groups.push(group("pull-requests", prs));
            }
            if let Some(gh) =
                super::screens::issue::github_issues(ws, book, head, t, cx)
            {
                groups.push(group("github-issues", gh));
            }
            groups.push(group(
                "repositories",
                repositories(ws, run, false, t, cx),
            ));
            groups.push(group("this-run", this_run(ws, run, t)));
            groups
        }
        Some(_) => details(ws, run, t, cx),
        None => {
            // Behind Details, what plugins add; with nothing added, the
            // first view.
            let added = ws
                .panel_details()
                .then(|| added(ws, run, t, cx))
                .filter(|added| !added.is_empty());
            if let Some(added) = added {
                let mut groups = vec![details_back(t, cx)];
                groups.extend(added);
                return groups;
            }
            let mut groups = vec![
                group("standing", standing(ws, run, t)),
                group("repositories", repositories(ws, run, true, t, cx)),
                group("context", context(ws, run, t, cx)),
            ];
            groups.extend(own(ws, run, t, cx));
            groups
        }
    }
}

/// What is pinned under the panel: on an issue's page the row that
/// opens the rest of the run, and in that second view, as for any
/// other run, the event log's row.
pub fn foot(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    if ws.book_of_run(run).is_some() {
        return if ws.panel_details() {
            events(ws, run, t, cx)
        } else {
            details_row(t, cx)
        };
    }
    // Any other run's first view: Details, when plugins add something,
    // over the event log's row. Its second view has the log alone.
    let more = !added(ws, run, t, cx).is_empty();
    if more && ws.panel_details() {
        return events(ws, run, t, cx);
    }
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .when(more, |foot| foot.child(details_row(t, cx)))
        .child(events(ws, run, t, cx))
}

/// A group of the panel, which tests find by `name`.
fn group(name: impl Into<SharedString>, group: AnyElement) -> AnyElement {
    let name = name.into();
    div()
        .debug_selector(move || format!("panel-group:{name}"))
        .child(group)
        .into_any_element()
}

/// The groups every run has after its first ones: its limits, its
/// plan, its forks and sub-agents, what plugins add, and its plugins.
fn rest(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let mut groups = own(ws, run, t, cx);
    groups.extend(added(ws, run, t, cx));
    groups
}

/// The run's own groups after its first ones: its limits, its plan,
/// and its forks and sub-agents.
fn own(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let mut groups = Vec::new();
    groups.extend(limits(run, t).map(|limits| group("limits", limits)));
    groups.extend(plan(ws, run, t, cx).map(|plan| group("plan", plan)));
    groups.extend(forks(ws, run, t, cx).map(|forks| group("forks", forks)));
    groups
}

/// What plugins add to the panel, a group each, then the run's plugins.
fn added(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let mut groups = Vec::new();
    groups.extend(
        ws.drawn(
            heiko_ui_plugin::points::INSPECTOR,
            &heiko_ui_plugin::points::AtRun { run: run.info() },
            cx,
        )
        .into_iter()
        .enumerate()
        .map(|(n, drawn)| {
            group(
                format!("plugin:{n}"),
                prop_group(None, vec![drawn], t).into_any_element(),
            )
        }),
    );
    groups.extend(
        plugins_section(ws, run, t, cx)
            .map(|plugins| group("plugins", plugins)),
    );
    groups
}

/// The second view of an issue's panel: the way back, then what the
/// first view leaves out of the open run.
fn details(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let mut groups = vec![details_back(t, cx)];
    let parts = context_parts(ws, run, t, cx);
    if !parts.is_empty() {
        groups.push(group(
            "context",
            prop_group(Some("Context".into()), parts, t).into_any_element(),
        ));
    }
    let more = more_rows(run, t);
    if !more.is_empty() {
        groups.push(group(
            "run",
            prop_group(Some("Run".into()), more, t).into_any_element(),
        ));
    }
    groups.extend(rest(ws, run, t, cx));
    groups
}

/// The head of the panel's second view: the way back to the first.
fn details_back(t: &Theme, cx: &mut Context<Workspace>) -> AnyElement {
    div()
        .id("panel-back")
        .debug_selector(|| "panel-back".to_owned())
        .flex()
        .items_center()
        .gap(sp(1.5))
        .min_h(size::PROP_ROW)
        .font_weight(weight::EMPHASIS)
        .text_color(t.text)
        .cursor_pointer()
        .child(super::icon(
            crate::assets::Icon::Back,
            crate::theme::IconSize::BASE,
            t.text_soft,
        ))
        .child("Details")
        .on_click(cx.listener(|ws, _, _, cx| ws.toggle_panel_details(cx)))
        .into_any_element()
}

/// The row pinned under the panel that opens its second view.
fn details_row(t: &Theme, cx: &mut Context<Workspace>) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .border_t_1()
        .border_color(t.border)
        .child(
            div()
                .id("panel-details")
                .debug_selector(|| "panel-details".to_owned())
                .flex()
                .items_center()
                .gap(sp(3.))
                .min_h(size::TOP_BAR)
                .px(sp(4.5))
                .cursor_pointer()
                .on_click(
                    cx.listener(|ws, _, _, cx| ws.toggle_panel_details(cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .typeset(Type::LABEL)
                        .text_color(t.dim)
                        .child("Details"),
                )
                .child(super::icon(
                    crate::assets::Icon::Chevron,
                    crate::theme::IconSize::BASE,
                    t.dim,
                )),
        )
}

fn row(
    name: impl Into<SharedString>,
    value: impl IntoElement,
    t: &Theme,
) -> AnyElement {
    prop_row(name, value, t).into_any_element()
}

/// Where the run stands: its status, turn, model, mode, agent and when
/// it started; once it stopped, what it used.
fn standing(ws: &Workspace, run: &RunView, t: &Theme) -> AnyElement {
    let state = ws.run_state(run);
    let mut rows = vec![row(
        "Status",
        div()
            .flex()
            .items_center()
            .gap(sp(1.75))
            .child(status_icon(state, t))
            .child(state_word(state)),
        t,
    )];
    rows.extend(turn_rows(ws, run, t));
    rows.extend(more_rows(run, t));
    prop_group(None, rows, t).into_any_element()
}

/// The run's turn, model and mode: the effort its plan chose, else the
/// one its next message goes with, as the composer says it (`auto`).
fn turn_rows(ws: &Workspace, run: &RunView, t: &Theme) -> Vec<AnyElement> {
    let effort = ws
        .run_plan(run)
        .into_iter()
        .find(|field| field.name == "reasoning")
        .map(|field| field.value.clone())
        .unwrap_or_else(|| {
            ws.choice_for(&crate::workspace::PickerTarget::Run(run.id.clone()))
                .effort
                .label()
                .to_owned()
        });
    let turn = match run.limits.max_turns {
        Some(max) => format!("{} of {max}", run.turn),
        None => run.turn.to_string(),
    };
    let mut rows = vec![
        row("Turn", turn, t),
        row("Model", pill(run.model.clone(), t), t),
    ];
    rows.push(row("Mode", pill(effort, t), t));
    rows
}

/// The run's agent and when it started; once it stopped, what stopped
/// it and what it used.
fn more_rows(run: &RunView, t: &Theme) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    if !run.agent.is_empty() {
        rows.push(row("Agent", run.agent.clone(), t));
    }
    if !run.started.is_empty() {
        rows.push(row("Started", run.started.clone(), t));
    }
    if let RunStatus::Finished(stop) = &run.status {
        if let heiko_agent::event::StopReason::Error(error) = stop {
            rows.push(row(
                "Error",
                div().min_w(size::NONE).truncate().child(error.clone()),
                t,
            ));
        }
        rows.push(row("Tokens", num(tokens(run.usage.tokens), t), t));
    }
    rows
}

/// The open run of an issue ("This run"), as the `issue` board draws
/// it: its turn, model and mode, then how full its context is. Its
/// state is the icon on its tab.
fn this_run(ws: &Workspace, run: &RunView, t: &Theme) -> AnyElement {
    let mut rows = turn_rows(ws, run, t);
    rows.push(context_meter(ws, run, true, t));
    prop_group(Some("This run".into()), rows, t).into_any_element()
}

/// The repositories of the run's project, those it works in first, its
/// home first, each with what the run changed in it once that is known
/// (the boards `issue` and `tool-states`), and opening the project's
/// Repositories screen. With `forge`, a main chat's also says its branch
/// and what the forge lacks; an issue's page leaves those to the
/// Repositories screen, which says both of each repository.
fn repositories(
    ws: &Workspace,
    run: &RunView,
    forge: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    // Each repository the run works in, its home first; a run the host
    // said nothing of shows where it would start. Then the project's
    // others, which it may ask to work in.
    let mut names: Vec<String> = run
        .repos
        .iter()
        .filter_map(|id| ws.catalog.repo_by_id(id))
        .map(|repo| repo.name.clone())
        .collect();
    if names.is_empty() {
        names.push(ws.repo_of(run).to_owned());
    }
    for repo in ws.catalog.repos_of(ws.project_of(run)) {
        if !names.contains(&repo.name) {
            names.push(repo.name.clone());
        }
    }
    let name = names[0].clone();
    // What a run that works in several changed in each; one that works
    // in its home alone, what its calls changed.
    let changed = |name: &str| {
        let id = &ws.catalog.repo(name)?.id;
        if run.landings.is_empty() {
            return (run.repos.first() == Some(id) || *name == names[0])
                .then(|| ws.lines_changed(run))
                .flatten();
        }
        run.landings
            .iter()
            .find(|landing| &landing.repo == id)
            .filter(|landing| landing.added + landing.removed > 0)
            .map(|landing| (landing.added, landing.removed))
    };
    let mut rows: Vec<AnyElement> = names
        .iter()
        .map(|name| {
            let open = name.clone();
            div()
                .id(gpui::SharedString::from(format!("panel-repo-{name}")))
                .child(repo_row(name.clone(), changed(name), t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    let project = ws.catalog.project_of_repo(&open);
                    if let Some(id) = project.map(|project| project.id.clone())
                        && ws.catalog.is_listed_project(&id)
                    {
                        ws.open_repositories(&id, cx)
                    }
                }))
                .into_any_element()
        })
        .collect();
    if forge && ws.is_main(&run.id) {
        let listed = ws.repo_named(&name);
        let branch = listed
            .trunk
            .clone()
            .unwrap_or_else(|| "main".to_owned());
        rows.push(row("Branch", pill(branch, t), t));
        if listed.open_prs > 0 {
            rows.push(row("Open PRs", num(listed.open_prs.to_string(), t), t));
        }
    }
    prop_group(Some("Repositories".into()), rows, t).into_any_element()
}

/// The context window: how full it is, as bars with the mark where a
/// plugin steps in; what fills it; what rewrites dropped; then what
/// plugins add.
fn context(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    prop_group(Some("Context".into()), context_rows(ws, run, t, cx), t)
        .into_any_element()
}

/// The rows of [`context`], under no heading of their own.
fn context_rows(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let mut rows = vec![context_meter(ws, run, false, t)];
    rows.extend(context_parts(ws, run, t, cx));
    rows
}

/// How full the context window is: the count over its bars, with the
/// mark where a plugin steps in. A run whose window is not known says
/// the count alone. The `last` thing of its group has no room under
/// it.
fn context_meter(
    ws: &Workspace,
    run: &RunView,
    last: bool,
    t: &Theme,
) -> AnyElement {
    let context = &run.context;
    let count = |text: String| {
        div().typeset(Type::CONTROL).text_color(t.text).child(text)
    };
    let Some(window) = context.window.filter(|window| *window > 0) else {
        return count(format!("{} tokens", tokens(context.used)))
            .into_any_element();
    };
    let (used, total) = (context.used as usize, window as usize);
    // The bar a plugin steps in at.
    let marks: Vec<usize> = ws
        .context_trigger(run)
        .map(|trigger| {
            let cells = bar_count(total);
            ((trigger.clamp(0., 1.) * cells as f32) as usize)
                .min(cells.saturating_sub(1))
        })
        .into_iter()
        .collect();
    div()
        .debug_selector(|| "panel-context".to_owned())
        .flex()
        .flex_col()
        .gap(sp(2.))
        .mt(sp(2.))
        .when(!last, |meter| meter.mb(sp(2.)))
        .child(count(format!(
            "{} of {} tokens",
            tokens(context.used),
            tokens(window)
        )))
        .child(bars(
            bars_lit(used, total),
            bar_count(total),
            BarsLook::Calm,
            &marks,
            t,
        ))
        .into_any_element()
}

/// What fills the context window, what rewrites dropped, then what
/// plugins add. A run whose window is not known has only the last.
fn context_parts(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let trigger = ws.context_trigger(run);
    let context = &run.context;
    let extras = ws.drawn(
        heiko_ui_plugin::points::CONTEXT,
        &heiko_ui_plugin::points::AtRun { run: run.info() },
        cx,
    );
    let Some(window) = context.window.filter(|window| *window > 0) else {
        return extras;
    };
    let share = context.used as f32 / window as f32;
    let parts = run.context_parts().unwrap_or_default();
    let (mut results, mut calls) = (0, 0);
    for item in &run.items {
        if let Item::Tool(card) = item {
            match card.dropped {
                Some(Dropped::Result) => results += 1,
                Some(Dropped::Call) => calls += 1,
                None => {}
            }
        }
    }
    let mut rows = vec![
        row("Fixed", num(tokens(parts.fixed), t), t),
        row("Chat", num(tokens(parts.conversation), t), t),
        row("Results", num(tokens(parts.results), t), t),
    ];
    if let Some(trigger) = trigger {
        rows.push(row(
            if share >= trigger {
                "Rewrites"
            } else {
                "Rewrites at"
            },
            num(
                if share >= trigger {
                    "after this turn".to_owned()
                } else {
                    format!("{:.0}%", trigger * 100.)
                },
                t,
            ),
            t,
        ));
    }
    if let Some(before) = context.before {
        rows.push(row(
            "Rewritten",
            num(format!("{} to {}", tokens(before), tokens(context.used)), t),
            t,
        ));
    }
    if results + calls > 0 {
        rows.push(row(
            "Dropped",
            num(format!("{results} results, {calls} calls"), t),
            t,
        ));
    }
    rows.extend(extras);
    rows
}

/// The run's own limits: each its value over how much of it is used,
/// as bars.
fn limits(run: &RunView, t: &Theme) -> Option<AnyElement> {
    /// How many bars a limit is drawn with.
    const BARS: usize = 20;
    let meters = run.meters();
    if meters.is_empty() {
        return None;
    }
    let rows = meters
        .into_iter()
        .map(|meter| {
            let lit =
                (meter.share.clamp(0., 1.) * BARS as f32).round() as usize;
            div()
                .flex()
                .flex_col()
                .gap(sp(1.5))
                .mb(sp(2.))
                .child(prop_row(meter.label, num(meter.value, t), t))
                .child(bars(lit, BARS, BarsLook::Calm, &[], t))
                .into_any_element()
        })
        .collect();
    Some(prop_group(Some("Limits".into()), rows, t).into_any_element())
}

/// What each plugin's `start` set for the run, and the way to how.
fn plan(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<AnyElement> {
    let fields = ws.run_plan(run);
    if fields.is_empty() {
        return None;
    }
    let route = Route::Plan(run.id.clone());
    let mut rows: Vec<AnyElement> = fields
        .into_iter()
        .map(|field| {
            row(
                field.name.clone(),
                div()
                    .flex()
                    .items_baseline()
                    .min_w(size::NONE)
                    .gap(sp(2.))
                    .child(
                        div()
                            .min_w(size::NONE)
                            .truncate()
                            .child(field.value.clone()),
                    )
                    .children(field.set_by.clone().map(|plugin| {
                        div()
                            .flex_shrink_0()
                            .typeset(Type::CAPTION)
                            .font_weight(weight::REGULAR)
                            .text_color(t.dim)
                            .child(plugin)
                    })),
                t,
            )
        })
        .collect();
    rows.push(
        div()
            .flex()
            .pt(sp(1.))
            .child(
                div()
                    .id("open-plan")
                    .child(btn(
                        "How it was set",
                        BtnKind::Plain,
                        BtnSize::Small,
                        t,
                    ))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.navigate(route.clone(), cx)
                    })),
            )
            .into_any_element(),
    );
    Some(prop_group(Some("Plan".into()), rows, t).into_any_element())
}

/// The run's forks and sub-agents, each with its icon: a fork opens the
/// comparison, a sub-agent its chat.
fn forks(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<AnyElement> {
    if run.children.is_empty() {
        return None;
    }
    let rows = run
        .children
        .iter()
        .map(|child| {
            let route = match child.kind {
                ChildKind::Fork => Route::Compare {
                    main: run.id.clone(),
                    fork: child.id.clone(),
                },
                ChildKind::SubAgent => Route::Run(child.id.clone()),
            };
            let state = ws.run(&child.id).map_or_else(
                || rest_state(&child.status, None),
                |view| ws.run_state(view),
            );
            div()
                .id(SharedString::from(format!("child-{}", child.id)))
                .flex()
                .items_center()
                .gap(sp(2.))
                .min_h(size::REPO_ROW)
                .font_weight(weight::EMPHASIS)
                .text_color(t.text)
                .cursor_pointer()
                .child(status_icon(state, t))
                .child(
                    div()
                        .flex_1()
                        .min_w(size::NONE)
                        .truncate()
                        .child(child.title.clone()),
                )
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.navigate(route.clone(), cx)
                }))
                .into_any_element()
        })
        .collect();
    let heading = children_heading(&run.children);
    Some(prop_group(Some(heading.into()), rows, t).into_any_element())
}

/// What the group of a run's children is called: by what they are, a
/// sub-agent not being a fork.
pub fn children_heading(children: &[crate::view::ChildRun]) -> &'static str {
    let forks = children
        .iter()
        .filter(|child| child.kind == ChildKind::Fork)
        .count();
    match (forks, children.len() - forks) {
        (_, 0) => "Forks",
        (0, _) => "Sub-agents",
        _ => "Forks and sub-agents",
    }
}

/// Each plugin's state in the run, a row each. A row opens the plugin's
/// settings in place, in the run's repository or everywhere (ADR 0029);
/// a plugin with nothing to set opens its screen, and so does the one
/// that keeps the person's own plugins, each set on its page (ADR
/// 0036).
fn plugins_section(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<AnyElement> {
    let statuses = ws.run_statuses(run);
    if statuses.is_empty() {
        return None;
    }
    let rows = statuses
        .iter()
        .map(|plugin| {
            let settings = ws.catalog.plugins.iter().any(|info| {
                info.name == plugin.name
                    && info.settings
                    && info.group != heiko_ui_plugin::Group::Yours
            });
            let open = settings
                && ws.inspector_plugin.as_deref() == Some(plugin.name.as_str());
            let route = ws.plugin_route_named(&plugin.name, &run.id);
            let name = plugin.name.clone();
            let row = div()
                .id(SharedString::from(format!("status-{}", plugin.name)))
                .when(settings || route.is_some(), |row| row.cursor_pointer())
                .when(settings, |row| {
                    row.on_click(cx.listener(move |ws, _, _, cx| {
                        ws.toggle_inspector_plugin(&name, cx)
                    }))
                })
                .when_some(route.filter(|_| !settings), |row, route| {
                    row.on_click(cx.listener(move |ws, _, _, cx| {
                        ws.navigate(route.clone(), cx)
                    }))
                })
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(sp(2.5))
                .min_h(size::PROP_ROW)
                .child(
                    div()
                        .flex_1()
                        .typeset(Type::TOOL)
                        .text_color(if open { t.text } else { t.text_soft })
                        .child(plugin.name.clone()),
                )
                // A long state wraps under the name, and is cut at the
                // panel's edge.
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .typeset(Type::CAPTION)
                        .text_color(t.tone(plugin.tone))
                        .child(plugin.state.clone()),
                );
            div()
                .flex()
                .flex_col()
                .child(row)
                .when(open, |column| {
                    column.child(plugin_settings(ws, run, &plugin.name, t, cx))
                })
                .into_any_element()
        })
        .collect();
    Some(prop_group(Some("Plugins".into()), rows, t).into_any_element())
}

/// A plugin's settings, opened from its row: in the run's project, or
/// everywhere, with the way to all of the plugin.
fn plugin_settings(
    ws: &Workspace,
    run: &RunView,
    plugin: &str,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    // The scope is the project's id; its tab says the project's name.
    let project = ws
        .catalog
        .project(&run.project)
        .map(|project| (project.id.0.clone(), project.name.clone()));
    let scope = project
        .clone()
        .map(|(id, _)| id)
        .filter(|_| !ws.inspector_everywhere);
    let options = project
        .iter()
        .map(|(id, name)| (Some(id.clone()), name.clone()))
        .chain(std::iter::once((None, "Everywhere".to_owned())));
    // The scope, as tabs: the one in force lit.
    let switch = div().flex().flex_wrap().gap(sp(0.5)).children(options.map(
        |(option, label)| {
            let on = option == scope;
            let everywhere = option.is_none();
            div()
                .id(SharedString::from(format!("inspector-scope-{label}")))
                .child(super::tab(label, on, t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.inspector_everywhere = everywhere;
                    cx.notify();
                }))
        },
    ));
    let all = {
        let plugin = plugin.to_owned();
        div()
            .id("inspector-all-settings")
            .child(btn("All of it", BtnKind::Ghost, BtnSize::Small, t))
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.pick_plugin(&plugin, None, cx);
                ws.navigate(Route::Plugins, cx);
            }))
    };
    div()
        .flex()
        .flex_col()
        .gap(sp(3.))
        .py(sp(3.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(2.))
                .child(switch)
                .child(div().flex_1())
                .child(all),
        )
        .children(ws.plugin_settings_pane(plugin, scope.as_deref(), None, cx))
        .child(
            div()
                .typeset(Type::CAPTION)
                .text_color(t.dim)
                .child("Applies from your next message."),
        )
}

/// The row pinned under the panel that opens the event log, and the
/// log when it is open.
pub fn events(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let open = ws.events_open();
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .border_t_1()
        .border_color(t.border)
        .when(open, |panel| {
            panel.child(
                div()
                    .id("event-log")
                    .max_h(size::REASON)
                    .overflow_y_scroll()
                    .px(sp(4.5))
                    .py(sp(3.))
                    .child(event_log(run, t)),
            )
        })
        .child(
            div()
                .id("toggle-events")
                .debug_selector(|| "panel-events".to_owned())
                .flex()
                .items_center()
                .gap(sp(3.))
                .min_h(size::TOP_BAR)
                .px(sp(4.5))
                .cursor_pointer()
                .on_click(cx.listener(|ws, _, _, cx| ws.toggle_events(cx)))
                .child(
                    div()
                        .flex_1()
                        .typeset(Type::LABEL)
                        .text_color(t.dim)
                        .child("Events"),
                )
                .child(num(run.log.len().to_string(), t))
                .child(super::icon(
                    if open {
                        crate::assets::Icon::Down
                    } else {
                        crate::assets::Icon::Up
                    },
                    crate::theme::IconSize::BASE,
                    t.dim,
                )),
        )
}

fn event_log(run: &RunView, t: &Theme) -> Div {
    let color = |kind: &str| match kind {
        "ToolStart" | "Retry" | "Continued" => t.accent_text,
        "ToolEnd" | "RunStart" => t.green,
        "Usage" | "Rewrite" => t.roles.code,
        "PluginError" => t.red,
        _ => t.text_soft,
    };
    let cell = |text: String, ink| {
        div()
            .typeset(Type::MICRO.mono())
            .text_color(ink)
            .child(text)
    };
    div()
        .flex()
        .flex_col()
        .gap(sp(0.5))
        .when(run.log.is_empty(), |log| {
            log.child(cell("No events yet.".into(), t.dim))
        })
        .children(run.log.iter().rev().take(60).map(|line| {
            div()
                .flex()
                .gap(sp(2.))
                .child(cell(format!("t{}", line.turn), t.dim).w(sp(6.)))
                .child(
                    cell(line.kind.to_string(), color(&line.kind)).w(sp(20.)),
                )
                .child(
                    cell(line.text.to_string(), t.dim)
                        .flex_1()
                        .min_w(size::NONE)
                        .truncate(),
                )
        }))
}

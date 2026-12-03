//! The run's side panel (`.props`): groups of properties, one under the
//! other. From the top: where the run stands, its repositories, how
//! full its context is, its limits, its plan, its forks and sub-agents,
//! what plugins add, and its plugins. The event log opens from a row
//! pinned under it. The phone shows the same groups in a bottom sheet.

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
    let mut groups = match issue {
        Some((book, head)) => vec![
            super::screens::issue::standing(ws, book, head, t, cx),
            repositories(ws, run, t, cx),
            this_run(ws, run, t, cx),
        ],
        None => vec![
            standing(ws, run, t),
            repositories(ws, run, t, cx),
            context(ws, run, t, cx),
        ],
    };
    groups.extend(limits(run, t));
    groups.extend(plan(ws, run, t, cx));
    groups.extend(forks(ws, run, t, cx));
    // What plugins add to the panel, a group each.
    groups.extend(
        ws.drawn(
            heiko_ui_plugin::points::INSPECTOR,
            &heiko_ui_plugin::points::AtRun { run: run.info() },
            cx,
        )
        .into_iter()
        .map(|drawn| prop_group(None, vec![drawn], t).into_any_element()),
    );
    groups.extend(plugins_section(ws, run, t, cx));
    groups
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

/// The run's turn, model and mode.
fn turn_rows(ws: &Workspace, run: &RunView, t: &Theme) -> Vec<AnyElement> {
    let effort = ws
        .run_plan(run)
        .into_iter()
        .find(|field| field.name == "reasoning")
        .map(|field| field.value.clone());
    let turn = match run.limits.max_turns {
        Some(max) => format!("{} of {max}", run.turn),
        None => run.turn.to_string(),
    };
    let mut rows = vec![
        row("Turn", turn, t),
        row("Model", pill(run.model.clone(), t), t),
    ];
    if let Some(effort) = effort {
        rows.push(row("Mode", pill(effort, t), t));
    }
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

/// The open run of an issue ("This run"): its turn, model and mode,
/// how full its context is and what fills it, then the rest of where
/// it stands. Its state is the icon on its tab.
fn this_run(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let mut rows = turn_rows(ws, run, t);
    rows.extend(context_rows(ws, run, t, cx));
    rows.extend(more_rows(run, t));
    prop_group(Some("This run".into()), rows, t).into_any_element()
}

/// The repositories the run works in, its home first, each with what
/// the run changed in it once that is worked out, and opening the
/// project's Repositories screen. A main chat's also says its branch
/// and what the forge lacks.
fn repositories(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    // Each repository the run works in, its home first; a run the host
    // said nothing of shows where it would start.
    let mut names: Vec<String> = run
        .repos
        .iter()
        .filter_map(|id| ws.catalog.repo_by_id(id))
        .map(|repo| repo.name.clone())
        .collect();
    if names.is_empty() {
        names.push(ws.repo_of(run).to_owned());
    }
    let name = names[0].clone();
    // What a run that works in several changed in each.
    let changed = |name: &str| {
        let id = &ws.catalog.repo(name)?.id;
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
    if ws.is_main(&run.id) {
        let branch = ws
            .repo_named(&name)
            .trunk
            .clone()
            .unwrap_or_else(|| "main".to_owned());
        rows.push(row("Branch", pill(branch, t), t));
        if let Some((ahead, _)) = ws.unpushed(&name) {
            rows.push(row("Not pushed", num(ahead.to_string(), t), t));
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
    let trigger = ws.context_trigger(run);
    let context = &run.context;
    let extras = ws.drawn(
        heiko_ui_plugin::points::CONTEXT,
        &heiko_ui_plugin::points::AtRun { run: run.info() },
        cx,
    );
    let count = |text: String| {
        div().typeset(Type::CONTROL).text_color(t.text).child(text)
    };
    let Some(window) = context.window.filter(|window| *window > 0) else {
        let mut rows = vec![
            count(format!("{} tokens", tokens(context.used)))
                .into_any_element(),
        ];
        rows.extend(extras);
        return rows;
    };
    let (used, total) = (context.used as usize, window as usize);
    let share = context.used as f32 / window as f32;
    // The bar a plugin steps in at.
    let marks: Vec<usize> = trigger
        .map(|trigger| {
            let cells = bar_count(total);
            ((trigger.clamp(0., 1.) * cells as f32) as usize)
                .min(cells.saturating_sub(1))
        })
        .into_iter()
        .collect();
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
        div()
            .flex()
            .flex_col()
            .gap(sp(2.))
            .mt(sp(2.))
            .mb(sp(2.))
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
            .into_any_element(),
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
    Some(prop_group(Some("Forks".into()), rows, t).into_any_element())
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

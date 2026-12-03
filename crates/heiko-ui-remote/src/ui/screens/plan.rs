//! What each plugin's `start` decided before a run's session opened
//! (ADR 0075's look): the person's message, then each plugin's start as
//! a row of a feed, its name in the code face, and opening the session
//! last; the plan after start in the properties at the side.

use gpui::{AnyElement, Context, div, prelude::*};
use heiko_agent::tool::RunId;

use crate::{
    theme::{Design as _, Theme, Type, size, sp},
    ui::{self, State},
    view::{Item, PluginNote},
    workspace::Workspace,
};

pub fn render(
    ws: &Workspace,
    run: &RunId,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let Some(run) = ws.run(run) else {
        return ui::empty("That run is not in this workspace.", t)
            .into_any_element();
    };
    let notes: Vec<&PluginNote> = run.start_notes().collect();
    // What plugins with their UI decided in `start`.
    let plugin_steps = ws.drawn(
        heiko_ui_plugin::points::PLAN_STEPS,
        &heiko_ui_plugin::points::AtRun { run: run.info() },
        cx,
    );
    let plan = ws.run_plan(run);
    let effort = plan
        .iter()
        .find(|field| field.name == "reasoning")
        .map_or("its own effort".to_owned(), |field| field.value.clone());
    let prompt = run.items.iter().find_map(|item| match item {
        Item::User(text) => Some(text.clone()),
        _ => None,
    });

    // Each plugin's start is a row; opening the session is the last.
    let mut rows: Vec<AnyElement> = notes
        .iter()
        .map(|note| {
            ui::feed_row_saying(
                ui::status_icon(State::Met, t),
                note.plugin.clone(),
                div().truncate().child(note.text.clone()),
                note.detail.clone().map(|detail| detail.into_any_element()),
                t,
            )
            .into_any_element()
        })
        .collect();
    rows.extend(plugin_steps.into_iter().map(|body| {
        ui::feed_row_of(ui::status_icon(State::Met, t), body, None, t)
            .into_any_element()
    }));
    if rows.is_empty() {
        rows.push(
            ui::feed_row_of(
                ui::status_icon(State::Idle, t),
                div().text_color(t.dim).child("No plugin changed this run's plan."),
                None,
                t,
            )
            .into_any_element(),
        );
    }
    rows.push(
        ui::feed_row_saying(
            ui::status_icon(State::Working, t),
            "session",
            div().child("Opening"),
            Some(
                ui::num(format!("{} · {effort}", run.model), t)
                    .into_any_element(),
            ),
            t,
        )
        .into_any_element(),
    );
    let mut feed: Vec<AnyElement> = Vec::new();
    if let Some(prompt) = prompt {
        feed.push(
            ui::you_message(ws.catalog.person_initial(), prompt, t).into_any_element(),
        );
    }
    feed.push(ui::feed_rows(rows).into_any_element());
    let chat = ui::thread(compact).child(
        ui::thread_column()
            .child(ui::sub_heading("Preparing the run", t))
            .child(ui::feed(feed, t))
            .child(
                div()
                    .typeset(Type::SMALL)
                    .text_color(t.dim)
                    .child(
                        "The effort holds until the run stops. Your next \
                         message is scored again, on whatever model it goes \
                         to.",
                    ),
            ),
    );
    let props = ui::prop_group(
        Some("Plan after start".into()),
        plan.iter()
            .map(|field| {
                ui::prop_row(
                    field.name.clone(),
                    div()
                        .flex()
                        .flex_col()
                        .min_w(size::NONE)
                        .child(ui::num(field.value.clone(), t).truncate())
                        .children(field.set_by.clone().map(|by| {
                            div()
                                .typeset(Type::CAPTION)
                                .text_color(t.dim)
                                .child(format!("set by {by}"))
                        })),
                    t,
                )
                .into_any_element()
            })
            .collect(),
        t,
    );
    let body = if compact {
        div()
            .flex()
            .flex_col()
            .child(chat)
            .child(div().p(sp(4.)).child(props))
    } else {
        div()
            .flex()
            .size_full()
            .child(chat)
            .child(ui::prop_panel(vec![props.into_any_element()], t))
    };
    div()
        .id("plan")
        .flex_1()
        .min_h(size::NONE)
        .overflow_y_scroll()
        .child(body)
        .into_any_element()
}

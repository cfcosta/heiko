//! What waits on a main chat (ADR 0024): the chats queued to land on it
//! once its turn ends, and the conflicts a turn left on its stack. Both
//! are cards at the end of the main chat's transcript; a queued chat's
//! own landing card says where it waits.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};

use crate::{
    attention::count,
    queue::Waiting,
    theme::{Theme, Type, size, sp, weight},
    ui::{self, BtnKind, BtnSize, Hang, badge, btn, end_card, end_card_multi},
    view::RunView,
    workspace::Workspace,
};

/// The cards at the end of `run`'s transcript when it is a main chat
/// with chats waiting, or with conflicts left on it.
pub fn cards(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<Div> {
    let mut cards = Vec::new();
    if !run.landing_queue.is_empty() {
        cards.push(queue_card(ws, run, hang, t, cx));
    }
    if let Some(card) = conflicts_card(ws, run, hang, t, cx) {
        cards.push(card);
    }
    cards
}

/// Files by their names, as a row has room for.
pub(super) fn short(files: &[String]) -> String {
    files
        .iter()
        .map(|file| file.rsplit('/').next().unwrap_or(file))
        .collect::<Vec<_>>()
        .join(", ")
}

fn queue_card(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let queue = &run.landing_queue;
    let title = match queue.len() {
        1 => "1 run waits to land".to_owned(),
        n => format!("{n} runs wait to land"),
    };
    let when = if run.main_conflicts.is_some() {
        "once main is clean"
    } else if run.status.is_live() {
        "after this turn, in order"
    } else if queue[0].needs_confirmation() {
        "the first waits for you"
    } else {
        "in order"
    };
    let rows =
        queue
            .iter()
            .enumerate()
            .map(|(at, waiting)| {
                let id = heiko_agent::tool::RunId(waiting.run.as_str().into());
                let title = ws.run(&id).map_or_else(
                    || waiting.title.clone(),
                    |view| view.title.clone(),
                );
                // What it brings, or what it would conflict in.
                let state = match waiting.conflicts.as_slice() {
                    [] => ui::num(count(waiting.changes, "change"), t),
                    files => ui::text(
                        format!("Conflicts in {}", short(files)),
                        Type::LABEL,
                        t.red,
                    )
                    .flex_shrink_0(),
                };
                let open = id.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(sp(3.))
                    // The first is the next to land.
                    .child(badge((at + 1).to_string(), at == 0, t))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "queued-{}",
                                waiting.run
                            )))
                            .flex_1()
                            .min_w(size::NONE)
                            .truncate()
                            .font_weight(weight::EMPHASIS)
                            .text_color(t.text)
                            .cursor_pointer()
                            .child(title)
                            .on_click(cx.listener(move |ws, _, _, cx| {
                                ws.navigate(
                                    crate::route::Route::Run(open.clone()),
                                    cx,
                                )
                            })),
                    )
                    .child(state)
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "unqueue-{}",
                                waiting.run
                            )))
                            .child(btn(
                                "Unqueue",
                                BtnKind::Ghost,
                                BtnSize::Small,
                                t,
                            ))
                            .on_click(cx.listener(move |ws, _, _, cx| {
                                ws.unqueue(&id, cx)
                            })),
                    )
            })
            .collect();
    end_card_multi(
        title,
        vec![ui::num(when, t).into_any_element()],
        rows,
        hang,
        t,
    )
}

fn conflicts_card(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let conflicts = run.main_conflicts.as_ref().filter(|c| !c.dismissed)?;
    let from = conflicts.from.as_ref().map(|from| {
        let id = heiko_agent::tool::RunId(from.as_str().into());
        ws.run(&id)
            .map_or_else(|| "a run".to_owned(), |view| view.title.clone())
    });
    let line = match conflicts.files.len() {
        1 => "1 file conflicts on main".to_owned(),
        n => format!("{n} files conflict on main"),
    };
    let mut details: Vec<SharedString> =
        conflicts.files.iter().cloned().map(Into::into).collect();
    if let Some(title) = &from {
        details.push(format!("Left by the turn that resolved {title}.").into());
    }
    details.push("Nothing lands or forks until main is clean.".into());
    let (again, dismiss) = (run.id.clone(), run.id.clone());
    // While heiko's turn resolves them there is nothing to press.
    let actions: Vec<AnyElement> =
        if run.status.is_live() {
            Vec::new()
        } else {
            vec![
                div()
                    .id("resolve-again")
                    .child(btn(
                        "Resolve again",
                        BtnKind::Primary,
                        BtnSize::Medium,
                        t,
                    ))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.resolve_again(&again, cx)
                    }))
                    .into_any_element(),
                div()
                    .id("write-to-main")
                    .child(btn(
                        "I'll write to main",
                        BtnKind::Plain,
                        BtnSize::Medium,
                        t,
                    ))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.dismiss_conflicts(&dismiss, cx)
                    }))
                    .into_any_element(),
            ]
        };
    Some(end_card(line, actions, details, true, hang, t))
}

/// A queued chat's own landing card: where it waits, and Unqueue. One
/// whose conflicts changed since the person confirmed says so, and
/// offers to land with them.
pub fn queued(
    run: &RunView,
    at: usize,
    waiting: &Waiting,
    parent: &str,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let (land, unqueue) = (run.id.clone(), run.id.clone());
    let unqueue = div()
        .id(SharedString::from(format!("unqueue-own-{}", run.id)))
        .child(btn("Unqueue", BtnKind::Plain, BtnSize::Medium, t))
        .on_click(cx.listener(move |ws, _, _, cx| ws.unqueue(&unqueue, cx)))
        .into_any_element();
    if waiting.needs_confirmation() {
        let confirm = div()
            .id(SharedString::from(format!("reconfirm-{}", run.id)))
            .child(btn(
                "Land and resolve",
                BtnKind::Primary,
                BtnSize::Medium,
                t,
            ))
            .on_click(cx.listener(move |ws, _, _, cx| ws.land(&land, cx)))
            .into_any_element();
        return end_card(
            format!("Now conflicts in {}", short(&waiting.conflicts)),
            vec![confirm, unqueue],
            vec![
                format!(
                    "Landing starts {parent}'s turn to resolve them. You \
                     did not confirm these."
                )
                .into(),
            ],
            true,
            hang,
            t,
        );
    }
    end_card(
        format!("Lands on {parent} after its turn"),
        vec![unqueue],
        vec![format!("{at} in line").into()],
        false,
        hang,
        t,
    )
}

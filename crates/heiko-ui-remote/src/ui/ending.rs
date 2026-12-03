//! A chat that ended for good, by landing or by being dropped: its
//! screen is read-only. The transcript ends on where its work went, and
//! a card takes the composer's place, with a way to a new run.

use gpui::{Context, Div, div, prelude::*};

use crate::{
    attention::count,
    route::Route,
    theme::Theme,
    ui::{BtnKind, BtnSize, Hang, btn, end_card, end_card_multi},
    view::{Ending, RunView},
    workspace::Workspace,
};

/// The card at the end of a landed chat: where it landed, how many
/// changes, and the way there. `None` for a chat that did not land.
pub fn landed_card(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let Some(Ending::Landed { on, changes }) = &run.ending else {
        return None;
    };
    let target = ws
        .run(on)
        .map_or_else(|| "main".to_owned(), |view| view.title.clone());
    let on = on.clone();
    let open = div()
        .id("open-landed-on")
        .child(btn(
            format!("Open {target}"),
            BtnKind::Plain,
            BtnSize::Medium,
            t,
        ))
        .on_click(cx.listener(move |ws, _, _, cx| {
            ws.navigate(Route::Run(on.clone()), cx)
        }));
    // One that worked in several repositories: a row for each, with
    // what waits to be pushed there.
    if !run.landings.is_empty() {
        let rows = run
            .landings
            .iter()
            .map(|landing| super::landing::landed_row(ws, run, landing, t, cx))
            .collect();
        return Some(end_card_multi(
            format!("Landed on {target}"),
            vec![open.into_any_element()],
            rows,
            hang,
            t,
        ));
    }
    Some(end_card(
        format!("Landed on {target}"),
        vec![open.into_any_element()],
        vec![count(*changes, "change").into()],
        false,
        hang,
        t,
    ))
}

/// What takes the composer's place in a chat that ended: that it takes
/// no more messages, and a new run in its repository.
pub fn note(
    run: &RunView,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let why = match run.ending.as_ref()? {
        Ending::Landed { .. } => "This run landed. It takes no more messages.",
        Ending::Dropped => "This run was dropped. It takes no more messages.",
    };
    let project = run.project.clone();
    let new = div()
        .id("new-chat-from-main")
        .child(btn("New run", BtnKind::Primary, BtnSize::Medium, t))
        .on_click(cx.listener(move |ws, _, window, cx| {
            ws.new_run_in(&project, window, cx)
        }));
    Some(super::thread_row(
        div().w_full().pb(crate::theme::sp(5.)).child(end_card(
            why,
            vec![new.into_any_element()],
            Vec::new(),
            false,
            Hang::Flush,
            t,
        )),
        compact,
    ))
}

//! A chat that ended for good, by landing or by being dropped: its
//! screen is read-only. The transcript ends on where its work went, and
//! a card takes the composer's place, with a way to a new run. A run
//! with a pull request ends on it too.

use gpui::{Context, Div, SharedString, div, prelude::*};

use crate::{
    attention::count,
    pull_request::PrState,
    route::Route,
    theme::Theme,
    ui::{BtnKind, BtnSize, Hang, btn, end_card, end_card_multi},
    view::{Ending, Item, RunView},
    workspace::Workspace,
};

/// The card at the end of a landed chat (the board `tool-states`):
/// where it landed, Push while its repository has changes the forge
/// lacks, Compare, and the changes that landed by their first lines.
/// `None` for a chat that did not land.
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
    let line = format!("Landed on {target}");
    // One that worked in several repositories: a row for each, with
    // what waits to be pushed there.
    if !run.landings.is_empty() {
        let on = on.clone();
        let open = div()
            .id("open-landed-on")
            .child(btn(
                format!("Open {target}"),
                BtnKind::Plain,
                hang.button(),
                t,
            ))
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.navigate(Route::Run(on.clone()), cx)
            }));
        let rows = run
            .landings
            .iter()
            .map(|landing| super::landing::landed_row(ws, run, landing, t, cx))
            .collect();
        return Some(end_card_multi(
            line,
            vec![open.into_any_element()],
            rows,
            hang,
            t,
        ));
    }
    let mut actions = Vec::new();
    let repo = run
        .repos
        .first()
        .and_then(|home| ws.catalog.repo_by_id(home))
        .map(|repo| repo.name.clone());
    if let Some(repo) = repo.filter(|repo| ws.unpushed(repo).is_some()) {
        actions.push(
            div()
                .id("push-landed")
                .child(btn("Push", BtnKind::Primary, hang.button(), t))
                .on_click(
                    cx.listener(move |ws, _, _, cx| ws.push(&repo, false, cx)),
                )
                .into_any_element(),
        );
    }
    if ws.run(on).is_some() {
        let route = Route::Compare {
            main: on.clone(),
            fork: run.id.clone(),
        };
        actions.push(
            div()
                .id("compare-landed")
                .child(btn("Compare", BtnKind::Plain, hang.button(), t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.navigate(route.clone(), cx)
                }))
                .into_any_element(),
        );
    }
    // What landed, as its parent's chat kept it; else how much.
    let landed: Vec<SharedString> = ws
        .run(on)
        .and_then(|parent| {
            parent.items.iter().rev().find_map(|item| match item {
                Item::Landed(card) if card.from == run.id => Some(card),
                _ => None,
            })
        })
        .map(|card| {
            card.changes
                .iter()
                .map(|change| {
                    change
                        .description
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_owned()
                        .into()
                })
                .collect()
        })
        .filter(|landed: &Vec<SharedString>| !landed.is_empty())
        .unwrap_or_else(|| vec![count(*changes, "change").into()]);
    Some(end_card(line, actions, landed, false, hang, t))
}

/// The card of a run with a pull request (the board `tool-states`):
/// its title, the way to it, its branch, and what the run did. Once it
/// is open on the forge, the way goes there.
pub fn pull_request_card(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let pr = ws.pull_request(&run.id)?;
    let id = run.id.clone();
    let url = match &pr.state {
        PrState::Opened { url, .. } => Some(url.clone()),
        _ => None,
    };
    let open = div()
        .id("open-pull-request")
        .child(btn(
            "Open the pull request",
            BtnKind::Primary,
            hang.button(),
            t,
        ))
        .on_click(cx.listener(move |ws, _, _, cx| match &url {
            Some(url) => cx.open_url(url),
            None => ws.open_pull_request(&id, cx),
        }));
    let did = pr.summary.trim().trim_end_matches('.').to_owned();
    let did = [Some(did), pr.tests.clone()]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let details = [pr.head.clone(), did]
        .into_iter()
        .filter(|line| !line.is_empty())
        .map(SharedString::from)
        .collect();
    Some(end_card(
        pr.title.clone(),
        vec![open.into_any_element()],
        details,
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
        Ending::Merged { .. } => {
            "This run's pull requests merged. It takes no more messages."
        }
        Ending::Dropped => "This run was dropped. It takes no more messages.",
    };
    let project = run.project.clone();
    let new = div()
        .id("new-chat-from-main")
        .child(btn(
            "New run",
            BtnKind::Primary,
            if compact { BtnSize::Touch } else { BtnSize::Medium },
            t,
        ))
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

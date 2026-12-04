//! A chat that ended for good, by landing or by being dropped: its
//! screen is read-only. The transcript ends on where its work went, and
//! a card takes the composer's place, with a way to a new run. A run
//! with a pull request ends on it too.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};

use crate::{
    attention::count,
    pull_request::{Checks, PrState, Review},
    route::Route,
    theme::Theme,
    ui::{BtnKind, BtnSize, Hang, btn, end_card, end_card_multi},
    view::{Ending, Item, Origin, RunStatus, RunView},
    workspace::Workspace,
};

/// Whether a finished `Origin::Root` run with no PR yet can offer
/// opening a pull request set from the end of its transcript / Inbox.
pub fn can_offer_pull_request(ws: &Workspace, run: &RunView) -> bool {
    ws.catalog.pull_requests
        && !ws.is_main(&run.id)
        && matches!(run.origin, Origin::Root)
        && run.ending.is_none()
        && run.status
            == RunStatus::Finished(heiko_agent::event::StopReason::Stop)
        && ws.pull_request(&run.id).is_none()
        && (ws.lines_changed(run).is_some()
            || run.landing_forecast().is_some_and(|f| f.changes > 0))
}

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
    let (on, changes) = match &run.ending {
        Some(Ending::Landed { on, changes }) => (on, *changes),
        Some(Ending::Merged { prs }) if ws.pull_request(&run.id).is_none() => {
            let line = match *prs {
                0 => "Shipped local bookmarks".to_owned(),
                1 => "Merged 1 pull request".to_owned(),
                n => format!("Merged {n} pull requests"),
            };
            return Some(end_card(
                line,
                Vec::new(),
                Vec::new(),
                false,
                hang,
                t,
            ));
        }
        _ => return None,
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
        .unwrap_or_else(|| vec![count(changes, "change").into()]);
    Some(end_card(line, actions, landed, false, hang, t))
}

fn pr_standing_line(repo: &str, base: &str, state: &PrState) -> String {
    match state {
        PrState::Opened {
            number,
            checks,
            review,
            mergeable,
            ..
        } => {
            let mut parts = vec![format!("{repo}#{number}")];
            match checks {
                Checks::Passed => parts.push("Checks passing".into()),
                Checks::Failed => parts.push("Checks failing".into()),
                Checks::Running => parts.push("Checks running".into()),
                Checks::None => {}
            }
            match review {
                Review::Approved => parts.push("Approved".into()),
                Review::ChangesRequested => {
                    parts.push("Changes requested".into())
                }
                Review::Pending => parts.push("Review pending".into()),
                Review::None => {}
            }
            if !*mergeable {
                parts.push(format!("Conflicts with {base}"));
            }
            parts.join(" \u{b7} ")
        }
        PrState::Merging { number, .. } => {
            format!("{repo}#{number} \u{b7} Merging\u{2026}")
        }
        PrState::Merged { number, .. } => {
            format!("{repo}#{number} \u{b7} Merged")
        }
        PrState::Closed { number, .. } => {
            format!("{repo}#{number} \u{b7} Closed")
        }
        PrState::Draft | PrState::Creating => format!("{repo} \u{b7} Draft"),
        PrState::Failed(err) => format!("{repo} \u{b7} {err}"),
    }
}

/// The card of a run with a pull request set (ADR 0077): while `In review`
/// (`run.ending.is_none()`), sits above the live composer showing each
/// repository's PR status, Open on GitHub / Pull requests, and Merge when
/// ready. For a finished root run with changes and no PR yet, offers
/// opening a pull request.
pub fn pull_request_card(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let id = run.id.clone();
    let Some(pr) = ws.pull_request(&run.id) else {
        if !can_offer_pull_request(ws, run) {
            return None;
        }
        let open = div()
            .id("open-pull-request")
            .debug_selector({
                let id = id.clone();
                move || format!("open-pr:{id}")
            })
            .child(btn("Open pull request", BtnKind::Primary, hang.button(), t))
            .on_click(
                cx.listener(move |ws, _, _, cx| ws.open_pull_request(&id, cx)),
            );
        return Some(end_card(
            "Ready to open a pull request".to_owned(),
            vec![open.into_any_element()],
            Vec::new(),
            false,
            hang,
            t,
        ));
    };

    let mut actions: Vec<AnyElement> = Vec::new();
    let merging = pr
        .all_states()
        .any(|(_, _, _, _, _, state)| matches!(state, PrState::Merging { .. }));
    if run.ending.is_none() && (pr.ready_to_merge() || merging) {
        let merge_id = id.clone();
        let selector = format!("merge-pr:{id}");
        let label = if merging {
            "Merging\u{2026}".to_owned()
        } else if pr.total_prs() > 1 {
            format!("Merge {} pull requests", pr.total_prs())
        } else {
            "Merge pull request".to_owned()
        };
        actions.push(
            div()
                .id("merge-pull-request")
                .debug_selector(move || selector.clone())
                .when(merging, |el| el.opacity(0.6))
                .child(btn(label, BtnKind::Primary, hang.button(), t))
                .when(!merging, |el| {
                    el.on_click(cx.listener(move |ws, _, _, cx| {
                        ws.merge_pull_request(&merge_id, cx)
                    }))
                })
                .into_any_element(),
        );
    }

    let single_url = (pr.total_prs() == 1)
        .then(|| pr.state.number_and_url().map(|(_, url)| url.to_owned()))
        .flatten();
    let open_kind = if actions.is_empty() {
        BtnKind::Primary
    } else {
        BtnKind::Plain
    };
    let forge = ws.catalog.forge_name();
    let open_label = if single_url.is_some() {
        format!("View on {forge}")
    } else if pr.is_open() && pr.total_prs() > 1 {
        format!("Pull requests ({})", pr.total_prs())
    } else {
        "Open the pull request".to_owned()
    };
    actions.push(
        div()
            .id("open-pull-request")
            .child(btn(open_label, open_kind, hang.button(), t))
            .on_click(cx.listener(move |ws, _, _, cx| match &single_url {
                Some(url) => cx.open_url(url),
                None => ws.open_pull_request(&id, cx),
            }))
            .into_any_element(),
    );

    let mut details: Vec<SharedString> = Vec::new();
    if pr.is_open() {
        for (repo, _, _, base, _, state) in pr.all_states() {
            details.push(pr_standing_line(repo, base, state).into());
        }
        for bm in &pr.local_bookmarks {
            details.push(format!("{} \u{b7} {}", bm.repo, bm.bookmark).into());
        }
    } else {
        let did = pr.summary.trim().trim_end_matches('.').to_owned();
        let did = [Some(did), pr.tests.clone()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        for line in [pr.head.clone(), did] {
            if !line.is_empty() {
                details.push(line.into());
            }
        }
    }
    let bad = run.ending.is_none() && pr.needs_attention().is_some();
    Some(end_card(pr.title.clone(), actions, details, bad, hang, t))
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
            if compact {
                BtnSize::Touch
            } else {
                BtnSize::Medium
            },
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

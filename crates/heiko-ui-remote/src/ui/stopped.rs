//! The card a run that stopped ends on (ADR 0075): what happened, then
//! continue, fork and close. The run's chat and its item in the inbox
//! both end on it.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};
use heiko_agent::event::StopReason;

use super::{BtnKind, BtnSize, Hang, btn, end_card};
use crate::{
    inbox::{Rank, stopped_line},
    theme::{Theme, Tone},
    view::{Item, Origin, RunStatus, RunView},
    workspace::Workspace,
};

/// Whether `run` ends on the card: it stopped short, and nothing else
/// says what to do about it. Cancelled, failed, at a limit, cut off by
/// heiko closing, or at rest with what a plugin says of it gone wrong
/// (a goal not met).
pub fn stopped(ws: &Workspace, run: &RunView) -> bool {
    if run.status.is_live() || run.ending.is_some() {
        return false;
    }
    match &run.status {
        RunStatus::Interrupted
        | RunStatus::Finished(
            StopReason::Cancelled | StopReason::Limit(_) | StopReason::Error(_),
        ) => true,
        RunStatus::Finished(StopReason::Stop) => ws
            .run_rows(run)
            .first()
            .is_some_and(|note| note.tone == Tone::Danger && note.waits.is_some()),
        _ => false,
    }
}

/// The card: what happened; the plugin's own answer, else Continue (or
/// Resume and "Fork from here", for a run the person stopped or heiko's
/// closing cut off); Fork; and "Close run",
/// or "Leave it" for a main chat, which stays open. A sub-agent's has
/// no answers: its call is gone.
pub fn card(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    if !stopped(ws, run) {
        return None;
    }
    let note = ws.run_rows(run).into_iter().next();
    let waits = note.and_then(|note| note.waits);
    let sub_agent = matches!(run.origin, Origin::SubAgent { .. });
    let interrupted = run.status == RunStatus::Interrupted;
    let line = match (&waits, interrupted) {
        (Some(waits), false) if !waits.prompt.is_empty() => {
            waits.prompt.clone()
        }
        (_, true) => format!("heiko closed during turn {}", run.turn),
        _ => stopped_line(&run.status),
    };
    let mut details: Vec<SharedString> = Vec::new();
    if let RunStatus::Finished(StopReason::Error(error)) = &run.status
        && !error.trim().is_empty()
    {
        details.push(error.clone().into());
    }
    if interrupted {
        details.push(
            if sub_agent {
                "Its call ended with heiko, so its changes were dropped."
            } else {
                "Its files are as the last turn left them."
            }
            .into(),
        );
    }
    // What it spent before it stopped short; the person who stopped it
    // knows (the board `tool-states`).
    let spent = run.items.iter().rev().find_map(|item| match item {
        Item::Stop {
            stop, turns, tokens: used, ..
        } if !matches!(stop, StopReason::Stop | StopReason::Cancelled) => {
            Some(format!("{turns} turns, {} tokens", crate::view::tokens(*used)))
        }
        _ => None,
    });
    details.extend(spent.map(SharedString::from));
    let mut actions: Vec<AnyElement> = Vec::new();
    if !sub_agent {
        let id = run.id.clone();
        let answer = waits.as_ref().and_then(|waits| waits.answer.clone());
        // One the person stopped, or heiko's closing cut off, goes on
        // where it stopped: it resumes, and forks from there.
        let resumes = interrupted
            || run.status == RunStatus::Finished(StopReason::Cancelled);
        let (label, plugin) = match (&answer, interrupted) {
            (_, true) => ("Resume".to_owned(), None),
            (Some(answer), false) => (answer.label.clone(), Some(answer)),
            (None, false) if resumes => ("Resume".to_owned(), None),
            (None, false) => ("Continue".to_owned(), None),
        };
        let plugin = plugin.cloned();
        actions.push(
            div()
                .id(if interrupted {
                    "resume-cut-off"
                } else {
                    "continue-run"
                })
                .child(btn(label, BtnKind::Primary, BtnSize::Medium, t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.continue_run(&id, plugin.as_ref(), cx)
                }))
                .into_any_element(),
        );
        if ws.can_fork(run) {
            let id = run.id.clone();
            actions.push(
                div()
                    .id("fork-from-here")
                    .child(btn(
                        if resumes { "Fork from here" } else { "Fork" },
                        BtnKind::Plain,
                        BtnSize::Medium,
                        t,
                    ))
                    .on_click(cx.listener(move |ws, _, window, cx| {
                        let turn = ws
                            .run(&id)
                            .map_or(1, Workspace::last_fork_turn_of)
                            .max(1);
                        ws.fork_from(&id, turn, window, cx)
                    }))
                    .into_any_element(),
            );
        }
        let id = run.id.clone();
        if ws.is_main(&run.id) {
            // A main chat stays open: the person can only say it is
            // fine as it is, while it waits in the inbox.
            let waiting = ws
                .waiting_in(ws.project_of(run))
                .into_iter()
                .find(|item| {
                    item.run == Some((run.id.clone(), Rank::Stopped))
                })
                .map(|item| item.id);
            if let Some(item) = waiting {
                let project = ws.project_of(run).clone();
                actions.push(
                    div()
                        .id("leave-run")
                        .child(btn(
                            "Leave it",
                            BtnKind::Ghost,
                            BtnSize::Medium,
                            t,
                        ))
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.leave_inbox_item(&project, &item, cx)
                        }))
                        .into_any_element(),
                );
            }
        } else {
            actions.push(
                div()
                    .id("close-run")
                    .child(btn("Close run", BtnKind::Ghost, BtnSize::Medium, t))
                    .on_click(
                        cx.listener(move |ws, _, _, cx| ws.close_run(&id, cx)),
                    )
                    .into_any_element(),
            );
        }
    }
    let bad = matches!(
        run.status,
        RunStatus::Finished(StopReason::Error(_) | StopReason::Limit(_))
    );
    Some(end_card(line, actions, details, bad, hang, t))
}

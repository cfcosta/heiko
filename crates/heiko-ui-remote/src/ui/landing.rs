//! Landing a finished run (ADR 0009, 0014): a chat lands on the main
//! chat it forked. One card says where the landing stands and what to
//! do next; the compare screen, the fork's row in its parent's chat and
//! the end of the run's own chat share it.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};

use crate::{
    attention::count,
    route::Route,
    theme::Theme,
    ui::{BtnKind, BtnSize, Hang, btn, end_card},
    view::{Origin, RunView},
    workspace::{LandingState, Workspace},
};

/// Where `run` lands, as its buttons name it: its parent's title for a
/// fork. None for a sub-agent, which lands as it returns, and for a
/// main chat, which commits on trunk.
pub fn target(ws: &Workspace, run: &RunView) -> Option<String> {
    match &run.origin {
        Origin::Fork { from, .. } => Some(ws.run(from).map_or_else(
            || "its parent".to_owned(),
            |view| view.title.clone(),
        )),
        Origin::Root | Origin::SubAgent { .. } => None,
    }
}

/// The landing card at the end of `run`'s own chat.
pub fn card(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    controls(ws, run, hang, t, cx)
}

/// Landing a finished run, as one card: Land and Drop, then the preview
/// (what would land, and what would conflict) with Land or Cancel.
pub fn controls(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let parent = target(ws, run)?;
    if run.status.is_live() {
        return None;
    }
    if let Some((at, waiting)) = ws.queued(&run.id) {
        return Some(super::queue::queued(
            run, at, waiting, &parent, hang, t, cx,
        ));
    }
    // A main chat that is working, or that others wait on, takes this
    // landing after them: Land queues it (ADR 0024).
    let waits = run
        .origin
        .parent()
        .and_then(|parent| ws.run(parent))
        .is_some_and(|parent| {
            parent.status.is_live()
                || !parent.landing_queue.is_empty()
                || parent.main_conflicts.is_some()
        });
    let id = run.id.clone();
    let keyed =
        |key: &str| div().id(SharedString::from(format!("{key}-{}", run.id)));
    let plain = |label: String, key: &str| {
        keyed(key).child(btn(label, BtnKind::Plain, BtnSize::Medium, t))
    };
    let primary = |label: String, key: &str| {
        keyed(key).child(btn(label, BtnKind::Primary, BtnSize::Medium, t))
    };
    let says = |line: String, bad: bool| {
        end_card(line, Vec::new(), Vec::new(), bad, hang, t)
    };
    let body = match ws.landing(&run.id) {
        None => {
            let drop_id = id.clone();
            let actions: Vec<AnyElement> = vec![
                primary(format!("Land on {parent}"), "land")
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.preview_landing(&id, cx)
                    }))
                    .into_any_element(),
                plain("Drop this fork".into(), "drop")
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.ask_drop(&drop_id, cx)
                    }))
                    .into_any_element(),
            ];
            end_card(run.title.clone(), actions, Vec::new(), false, hang, t)
        }
        Some(LandingState::ConfirmDrop) => {
            let (drop_id, cancel_id) = (id.clone(), id.clone());
            let actions: Vec<AnyElement> = vec![
                primary("Drop".into(), "confirm-drop")
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.drop_child(&drop_id, cx)
                    }))
                    .into_any_element(),
                plain("Cancel".into(), "cancel-drop")
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.cancel_landing(&cancel_id, cx)
                    }))
                    .into_any_element(),
            ];
            end_card(
                format!("Drop {}?", run.title),
                actions,
                vec![
                    "Its changes are abandoned and it closes.".into(),
                    "The operation log still has them.".into(),
                ],
                true,
                hang,
                t,
            )
        }
        Some(LandingState::Dropping) => says("Dropping…".into(), false),
        Some(LandingState::Previewing) => {
            says("Checking what would land…".into(), false)
        }
        Some(LandingState::Landing) => {
            says(format!("Landing on {parent}…"), false)
        }
        Some(LandingState::Preview(Err(error))) => end_card(
            error.clone(),
            vec![
                plain("Close".into(), "cancel-land")
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.cancel_landing(&id, cx)
                    }))
                    .into_any_element(),
            ],
            Vec::new(),
            true,
            hang,
            t,
        ),
        Some(LandingState::Preview(Ok(preview))) => {
            let changes = &preview.changes;
            let conflicts = &preview.conflicts;
            let line = if changes.is_empty() {
                format!("Nothing to land: {parent} has all of it")
            } else if conflicts.is_empty() {
                format!(
                    "{} to land on {parent}",
                    count(changes.len(), "change")
                )
            } else {
                format!(
                    "{} with {parent}",
                    match conflicts.len() {
                        1 => "1 file conflicts".to_owned(),
                        n => format!("{n} files conflict"),
                    }
                )
            };
            let mut details: Vec<SharedString> = changes
                .iter()
                .map(|change| {
                    let title =
                        change.description.lines().next().unwrap_or_default();
                    if change.conflict {
                        format!("{title}  (conflict)").into()
                    } else {
                        title.to_owned().into()
                    }
                })
                .collect();
            if waits && !changes.is_empty() {
                details.push(
                    format!("{parent} is busy: this lands after its turn.")
                        .into(),
                );
            }
            if !conflicts.is_empty() {
                details.push(
                    format!(
                        "Landing starts {parent}'s next turn to resolve {}.",
                        conflicts.join(", ")
                    )
                    .into(),
                );
            }
            // The compare screen is where its link would go.
            let compare = run
                .origin
                .parent()
                .filter(|_| !matches!(ws.route, Route::Compare { .. }))
                .map(|main| Route::Compare {
                    main: main.clone(),
                    fork: run.id.clone(),
                });
            let (land_id, cancel_id) = (id.clone(), id.clone());
            let mut actions: Vec<AnyElement> = Vec::new();
            if !changes.is_empty() {
                actions.push(
                    primary(
                        match (waits, conflicts.is_empty()) {
                            (true, _) => "Queue to land".into(),
                            (false, true) => "Land".into(),
                            (false, false) => "Land and resolve".into(),
                        },
                        "confirm-land",
                    )
                    .on_click(
                        cx.listener(move |ws, _, _, cx| ws.land(&land_id, cx)),
                    )
                    .into_any_element(),
                );
            }
            actions.push(
                plain("Cancel".into(), "cancel-land")
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.cancel_landing(&cancel_id, cx)
                    }))
                    .into_any_element(),
            );
            if let Some(route) = compare {
                actions.push(
                    plain("Compare".into(), "compare-land")
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.navigate(route.clone(), cx)
                        }))
                        .into_any_element(),
                );
            }
            end_card(line, actions, details, !conflicts.is_empty(), hang, t)
        }
    };
    Some(body)
}

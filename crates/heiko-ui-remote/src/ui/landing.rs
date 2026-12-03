//! Landing a finished run (ADR 0009, 0014): a chat lands on the main
//! chat it forked. One card says where the landing stands and what to
//! do next; the compare screen, the fork's row in its parent's chat and
//! the end of the run's own chat share it.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};

use heiko_ui_kit::assets::State;

use crate::{
    attention::count,
    route::Route,
    theme::{Design as _, Theme, Type, size},
    ui::{
        BtnKind,
        BtnSize,
        Hang,
        ask_card,
        badge,
        btn,
        btn_with,
        end_card,
        end_card_multi,
        end_repo_row,
        kbd_on,
        status_icon,
    },
    view::{Origin, RepoLanding, RunView},
    workspace::{LandingState, Workspace},
};

/// What a run asks before it works in another repository of its
/// project (ADR 0075): its question, then Allow and the answer that
/// keeps it where it is. `stacked` puts the answers one under the
/// other, as a phone does.
pub fn repository_ask(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    stacked: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let ask = run.repo_ask.as_ref()?;
    let size = if stacked {
        BtnSize::Touch
    } else {
        BtnSize::Medium
    };
    let home = run
        .repos
        .first()
        .and_then(|id| ws.catalog.repo_by_id(id))
        .map(|repo| repo.name.clone());
    let (allow_id, keep_id) = (run.id.clone(), run.id.clone());
    let allow = div()
        .id(SharedString::from(format!("allow-repo-{}", run.id)))
        .child(btn(format!("Allow {}", ask.repo), BtnKind::Primary, size, t))
        .on_click(cx.listener(move |ws, _, _, cx| {
            ws.answer_repository_ask(&allow_id, true, cx)
        }));
    let keep = div()
        .id(SharedString::from(format!("refuse-repo-{}", run.id)))
        .child(btn(
            match home {
                Some(home) => format!("Keep to {home}"),
                None => "Refuse".to_owned(),
            },
            BtnKind::Plain,
            size,
            t,
        ))
        .on_click(cx.listener(move |ws, _, _, cx| {
            ws.answer_repository_ask(&keep_id, false, cx)
        }));
    // Its own words, or the plain question when it gave none.
    let question = if ask.reason.is_empty() {
        format!("Work in {} too?", ask.repo)
    } else {
        ask.reason.clone()
    };
    Some(ask_card(
        question,
        vec![allow.into_any_element(), keep.into_any_element()],
        hang,
        stacked,
        t,
    ))
}

/// What the one action that lands every repository left is called:
/// "Land both" for two.
fn land_all_label(waiting: usize) -> String {
    match waiting {
        2 => "Land both".to_owned(),
        n => format!("Land all {n}"),
    }
}

/// The landing card of a run that works in several repositories (ADR
/// 0075): one action that lands them all, then a row for each, with
/// what the run changed there, where its landing stands, and its own
/// Land. A repository that cannot land leaves the others as they are.
fn several(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let landing_of = |repo: &heiko_ui_plugin::RepoId| {
        run.landings
            .iter()
            .find(|landing| &landing.repo == repo)
            .cloned()
            .unwrap_or_else(|| RepoLanding {
                repo: repo.clone(),
                ..RepoLanding::default()
            })
    };
    let waiting = run
        .repos
        .iter()
        .filter(|repo| landing_of(repo).landed.is_none())
        .count();
    // Trunk's name when every repository calls it the same.
    let mut trunks = run.repos.iter().map(|repo| {
        ws.catalog
            .repo_by_id(repo)
            .and_then(|listed| listed.trunk.clone())
            .unwrap_or_else(|| "main".to_owned())
    });
    let trunk = trunks
        .next()
        .filter(|first| trunks.all(|other| &other == first));
    let line = match trunk {
        Some(trunk) => format!("Ready to land on {trunk}"),
        None => "Ready to land".to_owned(),
    };
    let mut actions: Vec<AnyElement> = Vec::new();
    if waiting > 1 {
        let id = run.id.clone();
        actions.push(
            div()
                .id(SharedString::from(format!("land-all-{}", run.id)))
                .child(btn(
                    land_all_label(waiting),
                    BtnKind::Primary,
                    BtnSize::Medium,
                    t,
                ))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.land_everywhere(&id, cx)
                }))
                .into_any_element(),
        );
    }
    // The compare screen is where its link would go; there the card
    // offers the drop instead.
    let comparing = matches!(ws.route, Route::Compare { .. });
    if let Some(main) = run.origin.parent().filter(|_| !comparing) {
        let route = Route::Compare {
            main: main.clone(),
            fork: run.id.clone(),
        };
        actions.push(
            div()
                .id(SharedString::from(format!("compare-land-{}", run.id)))
                .child(btn("Compare", BtnKind::Plain, BtnSize::Medium, t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.navigate(route.clone(), cx)
                }))
                .into_any_element(),
        );
    }
    if comparing && waiting == run.repos.len() {
        let id = run.id.clone();
        actions.push(
            div()
                .id(SharedString::from(format!("drop-{}", run.id)))
                .child(btn("Drop this fork", BtnKind::Plain, BtnSize::Medium, t))
                .on_click(cx.listener(move |ws, _, _, cx| ws.ask_drop(&id, cx)))
                .into_any_element(),
        );
    }
    let rows = run
        .repos
        .iter()
        .map(|repo| {
            let landing = landing_of(repo);
            let name = ws
                .catalog
                .repo_by_id(repo)
                .map_or_else(|| repo.0.clone(), |listed| listed.name.clone());
            let changed = (landing.added + landing.removed > 0)
                .then_some((landing.added, landing.removed));
            let conflicts = landing
                .forecast
                .as_ref()
                .map(|forecast| forecast.conflicts.clone())
                .unwrap_or_default();
            // Where it stands there: a mark, or its own Land.
            let action: AnyElement = if landing.landed.is_some() {
                status_icon(State::Met, t).into_any_element()
            } else if ws.is_landing_in(&run.id, repo) {
                status_icon(State::Working, t).into_any_element()
            } else if let Some((place, _)) = ws.queued_in(&run.id, repo) {
                badge(place.to_string(), false, t).into_any_element()
            } else {
                let (id, repo) = (run.id.clone(), repo.clone());
                div()
                    .id(SharedString::from(format!(
                        "land-{}-{}",
                        run.id, repo.0
                    )))
                    .child(btn(
                        if conflicts.is_empty() {
                            "Land"
                        } else {
                            "Land and resolve"
                        },
                        BtnKind::Plain,
                        BtnSize::Small,
                        t,
                    ))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.land_in(&id, &repo, cx)
                    }))
                    .into_any_element()
            };
            // What went wrong there, or would: in its own words.
            let note = landing.failed.clone().or_else(|| {
                (landing.landed.is_none() && !conflicts.is_empty()).then(|| {
                    format!(
                        "{}: {}",
                        match conflicts.len() {
                            1 => "1 file conflicts".to_owned(),
                            n => format!("{n} files conflict"),
                        },
                        conflicts.join(", ")
                    )
                })
            });
            let bad = landing.failed.is_some();
            end_repo_row(name, changed, Some(action), t).children(note.map(
                |note| {
                    div()
                        .w_full()
                        .min_w(size::NONE)
                        .typeset(Type::CODE)
                        .text_color(if bad { t.red } else { t.text_soft })
                        .child(note)
                },
            ))
        })
        .collect();
    end_card_multi(line, actions, rows, hang, t)
}

/// One repository's row on the card of a run that landed in several:
/// what it changed there, then Push with the count of changes the
/// forge lacks, or a check once nothing waits.
pub(super) fn landed_row(
    ws: &Workspace,
    run: &RunView,
    landing: &RepoLanding,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let name = ws
        .catalog
        .repo_by_id(&landing.repo)
        .map_or_else(|| landing.repo.0.clone(), |listed| listed.name.clone());
    let changed = (landing.added + landing.removed > 0)
        .then_some((landing.added, landing.removed));
    let pushing = matches!(
        ws.push_state(&name),
        Some(crate::push::PushState::Pushing { .. })
    );
    let action: AnyElement = match ws.unpushed(&name) {
        _ if pushing => status_icon(State::Working, t).into_any_element(),
        Some((ahead, _)) => {
            let repo = name.clone();
            div()
                .id(SharedString::from(format!(
                    "push-{}-{}",
                    run.id, landing.repo.0
                )))
                .child(btn_with(
                    None,
                    "Push",
                    Some(kbd_on(ahead.to_string(), t).into_any_element()),
                    BtnKind::Plain,
                    BtnSize::Small,
                    t,
                ))
                .on_click(
                    cx.listener(move |ws, _, _, cx| ws.push(&repo, false, cx)),
                )
                .into_any_element()
        }
        None => status_icon(State::Met, t).into_any_element(),
    };
    end_repo_row(name, changed, Some(action), t)
}

/// How much of a parent's title a landing's buttons say.
const TARGET_SHOWN: usize = 32;

/// Where `run` lands, as its buttons name it: its parent's title for a
/// fork. None for a sub-agent, which lands as it returns, and for a
/// main chat, which commits on trunk.
pub fn target(ws: &Workspace, run: &RunView) -> Option<String> {
    match &run.origin {
        // A long title is cut: a button never runs past its card.
        Origin::Fork { from, .. } => Some(ws.run(from).map_or_else(
            || "its parent".to_owned(),
            |view| match view.title.char_indices().nth(TARGET_SHOWN) {
                Some((cut, _)) => format!("{}\u{2026}", &view.title[..cut]),
                None => view.title.clone(),
            },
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
    // One that works in several repositories lands in each: its card
    // has a row for each, unless the person is dropping it.
    if run.repos.len() > 1
        && !matches!(
            ws.landing(&run.id),
            Some(LandingState::ConfirmDrop | LandingState::Dropping)
        )
    {
        return Some(several(ws, run, hang, t, cx));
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

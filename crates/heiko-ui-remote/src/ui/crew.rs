//! A main chat's crew tray (ADR 0031): its sub-agents, docked above the
//! composer, one row each, with where it stands and a way into its
//! chat. Those that ended stay, quiet, for the round that spawned them
//! ([`Workspace::crew`]).

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};

use crate::{
    assets::State,
    attention::count,
    crew::{Member, Standing},
    route::Route,
    theme::{Design as _, Theme, Type, size, sp, weight},
    ui::{
        BtnKind,
        BtnSize,
        Hang,
        btn,
        feed_card,
        num,
        state_count,
        status_icon,
        sub_heading,
    },
    view::RunView,
    workspace::{Workspace, WorkspaceEvent},
};

/// The tray under `run`'s transcript, when it is a main chat with a
/// crew this round.
pub fn tray(
    ws: &Workspace,
    run: &RunView,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    if matches!(run.origin, crate::view::Origin::SubAgent { .. }) {
        return None;
    }
    let mut crew = ws.crew(run);
    if crew.is_empty() {
        return None;
    }
    // Those at work first; the round's ended ones after, quiet.
    crew.sort_by_key(|member| !member.standing.is_working());
    let counted = |state: State, is: fn(&Standing) -> bool| {
        let n = crew.iter().filter(|m| is(&m.standing)).count();
        (n > 0).then(|| state_count(state, n, t))
    };
    // How the round stands: an icon and a count for each state.
    let round = [
        counted(State::Working, Standing::is_working),
        counted(State::Met, |s| matches!(s, Standing::Landed { .. })),
        counted(State::Failing, |s| matches!(s, Standing::Failed)),
    ];
    let head = div()
        .flex()
        .items_center()
        .gap(sp(3.))
        .min_h(size::FILE_HEAD)
        .px(sp(3.))
        .child(sub_heading("Crew", t))
        .children(round.into_iter().flatten());
    // A phone has room for those at work; the head counts the rest.
    let lanes: Vec<Div> = crew
        .into_iter()
        .filter(|member| !compact || member.standing.is_working())
        .map(|member| lane(member, compact, t, cx))
        .collect();
    Some(feed_card(false, Hang::Flush, t).child(head).children(lanes))
}

/// One sub-agent's row: the icon of where it stands, its title, what it
/// does now (not on a phone, which has no room for it) or what it
/// brought, and the ways into its chat and to stop it.
fn lane(
    member: Member<'_>,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let run = member.run;
    let ended = !member.standing.is_working();
    let (state, fact): (State, Option<String>) = match &member.standing {
        Standing::Working { turn, .. } => {
            (State::Working, Some(format!("turn {turn}")))
        }
        Standing::WaitingToLand => (State::ReadyToLand, None),
        Standing::Landed { changes } => {
            (State::Met, Some(count(*changes, "change")))
        }
        Standing::Failed | Standing::Stopped => (State::Failing, None),
    };
    // What it does now: its tool's name, in the code face, and the rest
    // of the call's line.
    let doing = match &member.standing {
        Standing::Working {
            doing: Some(doing), ..
        } if !compact => Some(match doing.split_once(' ') {
            Some((tool, rest)) => (tool.to_owned(), rest.to_owned()),
            None => (doing.clone(), String::new()),
        }),
        _ => None,
    };
    let open = run.id.clone();
    let mut actions: Vec<AnyElement> = vec![
        div()
            .id(SharedString::from(format!("crew-open-{}", run.id)))
            .child(btn("Open", BtnKind::Ghost, BtnSize::Small, t))
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.navigate(Route::Run(open.clone()), cx)
            }))
            .into_any_element(),
    ];
    if member.standing.is_working() {
        let stop = run.id.clone();
        actions.push(
            div()
                .id(SharedString::from(format!("crew-stop-{}", run.id)))
                .child(btn("Stop", BtnKind::Plain, BtnSize::Small, t))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(WorkspaceEvent::Cancel { run: stop.clone() })
                }))
                .into_any_element(),
        );
    }
    div()
        .flex()
        .items_center()
        .gap(sp(3.))
        .min_h(size::FILE_HEAD)
        .px(sp(3.))
        .border_t_1()
        .border_color(t.border)
        .child(status_icon(state, t))
        .child(
            div()
                .flex_shrink_1()
                .min_w(size::NONE)
                .max_w(size::END_LINE)
                .truncate()
                .font_weight(weight::EMPHASIS)
                .text_color(if ended { t.text_soft } else { t.text })
                .child(run.title.clone()),
        )
        .child(match doing {
            Some((tool, rest)) => div()
                .flex()
                .items_baseline()
                .flex_1()
                .min_w(size::NONE)
                // Narrow, the tool's name is cut, not drawn over what
                // follows.
                .overflow_hidden()
                .gap(sp(2.25))
                .child(
                    div()
                        .flex_shrink_0()
                        .typeset(Type::TOOL)
                        .text_color(t.roles.code)
                        .child(tool),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(size::NONE)
                        .truncate()
                        .typeset(Type::PATH)
                        .text_color(t.text_soft)
                        .child(rest),
                ),
            None => div().flex_1().min_w(size::NONE),
        })
        .children(fact.map(|fact| num(fact, t)))
        .child(div().flex().flex_shrink_0().gap(sp(1.)).children(actions))
}

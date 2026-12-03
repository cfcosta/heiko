//! Pushing a repository's main chat to the forge (ADR 0023): Push with
//! its count of changes, among the run's actions, and the cards at the
//! end of the main chat for a push that went and one that the forge's
//! moved branch refused. Labels name the forge as the catalog does.

use gpui::{Context, Div, div, prelude::*};

use crate::{
    attention::count,
    push::{PushState, Pushed},
    theme::Theme,
    ui::{BtnKind, BtnSize, Hang, btn, btn_with, end_card, kbd_on},
    view::RunView,
    workspace::Workspace,
};

/// A main chat's Push, carrying how far ahead of the forge trunk is.
/// Nothing when trunk has nothing to push, and for any other chat.
pub fn header(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<gpui::Stateful<Div>> {
    let repo = ws.main_repo(&run.id)?.to_owned();
    let (ahead, _) = ws.unpushed(&repo)?;
    let pushing =
        matches!(ws.push_state(&repo), Some(PushState::Pushing { .. }));
    Some(
        div()
            .id("push")
            .child(btn_with(
                None,
                if pushing { "Pushing…" } else { "Push" },
                (!pushing)
                    .then(|| kbd_on(ahead.to_string(), t).into_any_element()),
                BtnKind::Primary,
                BtnSize::Base,
                t,
            ))
            .when(pushing, |button| button.opacity(0.6))
            .when(!pushing, |button| {
                button.on_click(
                    cx.listener(move |ws, _, _, cx| ws.push(&repo, false, cx)),
                )
            }),
    )
}

/// The card at the end of the main chat for its repository's last push:
/// the changes it took, or that the forge refused it, with Fetch and
/// push.
pub fn card(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let repo = ws.main_repo(&run.id)?.to_owned();
    match ws.push_state(&repo)? {
        PushState::Pushing { .. } => None,
        PushState::Pushed(pushed) => Some(pushed_card(pushed, hang, t)),
        PushState::Moved { branch, ahead } => {
            let forge = ws.catalog.forge_name().to_owned();
            Some(moved_card(&repo, &forge, branch, *ahead, hang, t, cx))
        }
    }
}

fn pushed_card(pushed: &Pushed, hang: Hang, t: &Theme) -> Div {
    let details = pushed
        .changes
        .iter()
        .map(|change| {
            let id = &change.change_id[..change.change_id.len().min(8)];
            format!("{id}  {}", change.title).into()
        })
        .collect();
    end_card(
        format!(
            "Pushed {} to origin/{}",
            count(pushed.changes.len(), "change"),
            pushed.branch
        ),
        Vec::new(),
        details,
        false,
        hang,
        t,
    )
}

fn moved_card(
    repo: &str,
    forge: &str,
    branch: &str,
    ahead: u32,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let repo = repo.to_owned();
    let fetch = div()
        .id("fetch-and-push")
        .child(btn("Fetch and push", BtnKind::Primary, BtnSize::Medium, t))
        .on_click(cx.listener(move |ws, _, _, cx| ws.push(&repo, true, cx)));
    end_card(
        format!("{forge}'s {branch} moved since the last fetch"),
        vec![fetch.into_any_element()],
        vec![
            format!("{} not pushed", count(ahead as usize, "change")).into(),
            "Fetching puts them on top of the new commits.".into(),
        ],
        true,
        hang,
        t,
    )
}

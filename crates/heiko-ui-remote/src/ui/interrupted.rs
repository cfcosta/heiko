//! What heiko closing left: a run it cut off, which waits to be
//! resumed.

use gpui::{Context, Div, div, prelude::*};

use crate::{
    theme::Theme,
    ui::{BtnKind, BtnSize, Hang, btn, end_card},
    view::{Origin, RunStatus, RunView},
    workspace::Workspace,
};

/// The card at the end of a run heiko closing cut off: at which turn,
/// what its files hold, and Resume. A sub-agent's has no Resume: its
/// call is gone.
pub fn card(
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    if run.status != RunStatus::Interrupted {
        return None;
    }
    let resumes = !matches!(run.origin, Origin::SubAgent { .. });
    let id = run.id.clone();
    let what = if resumes {
        "Its files are as the last turn left them."
    } else {
        "Its call ended with heiko, so its changes were dropped."
    };
    let resume = resumes.then(|| {
        div()
            .id("resume-cut-off")
            .child(btn("Resume", BtnKind::Primary, BtnSize::Medium, t))
            .on_click(
                cx.listener(move |ws, _, _, cx| ws.resume_cut_off(&id, cx)),
            )
            .into_any_element()
    });
    Some(end_card(
        format!("heiko closed during turn {}", run.turn),
        resume.into_iter().collect(),
        vec![what.into()],
        false,
        hang,
        t,
    ))
}

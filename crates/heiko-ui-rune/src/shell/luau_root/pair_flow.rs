//! Pairing chrome exposes ordinary navigation and lends the native controls.

use heiko_ui_client::{
    pair_flow::{Action, View},
    route::Route as ClientRoute,
};
use heiko_ui_state::{
    pairing::{PairStep, Progress},
    route::Route,
};
use rune::{El, col};

use super::ContentFrame;
use crate::{RuneShellState, pairing_controls as pairing_screen};

pub(super) const CONTROLS: &str = "native/pairing-controls";

pub(super) fn capture(state: &RuneShellState) -> Option<View> {
    state.with_workspace(|ws| {
        let Route::Pair(step) = ws.route() else {
            return None;
        };
        let ClientRoute::Pair { step: client } = ClientRoute::from(ws.route())
        else {
            unreachable!("pairing route conversion")
        };
        let progress = ws.pairing.progress();
        Some(View {
            step: client,
            revision: state.pair_revision.to_string(),
            has_native_controls: *step != PairStep::Welcome,
            can_back: *step == PairStep::Scan
                || *step == PairStep::Address
                    && !matches!(progress, Progress::Compare { .. }),
            can_cancel: *step == PairStep::Address
                && matches!(
                    progress,
                    Progress::Connecting { .. }
                        | Progress::Compare { .. }
                        | Progress::Pairing { .. }
                ),
        })
    })
}

pub(super) fn apply(state: &mut RuneShellState, action: Action) {
    match action {
        Action::Scan {} => pairing_screen::start_scan(state),
        Action::Address {} => pairing_screen::enter_address(state),
        Action::Back {} => {
            state.navigate_workspace(Route::Pair(PairStep::Welcome))
        }
        Action::Cancel {} => pairing_screen::cancel_pairing(state),
        Action::Done {} => state.navigate_workspace(Route::inbox()),
    }
}

pub(super) fn draw(
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
) -> Option<El> {
    let step = state.with_workspace(|ws| match ws.route() {
        Route::Pair(step) => Some(*step),
        _ => None,
    })?;
    Some(
        col()
            .w_full()
            .h_full()
            .min_h(0.)
            .scroll(Default::default())
            .child(pairing_screen::pairing_body(
                state,
                step,
                frame.layout,
                frame.theme,
                true,
            )),
    )
}

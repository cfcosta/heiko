//! Actions owned by the phone shell while a local root is selected.

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, sp},
};
use heiko_ui_state::{pairing::PairStep, route::Route};
use rune::{El, row};

use super::root::ActiveRoot;
use crate::{RuneShellState, ShellAction};

impl RuneShellState {
    /// Boots the embedded `client/default/src/*.luau` root directly on the
    /// phone.
    pub fn start_embedded_phone_client_root(&mut self) {
        self.window_root = ActiveRoot::Bundled;
        let _ = super::root::activate_modules(
            self,
            super::root::embedded_client_modules(),
        );
    }

    pub fn phone_client_recovery_reason(&self) -> Option<&str> {
        self.packaged_root_recovery_reason.as_deref()
    }

    pub fn phone_client_root_ready(&self) -> bool {
        matches!(self.window_root, ActiveRoot::Installed { .. })
    }
}

pub(super) fn controls(s: &RuneShellState, t: &Theme) -> Option<El> {
    if s.local_repo_folders_available {
        return None;
    }
    let (pairing, unpaired) = s.with_workspace(|ws| {
        (
            matches!(ws.route(), Route::Pair(_)),
            ws.pairing.computer.is_none(),
        )
    });
    let mut controls = row().w_full().gap(sp(2.0)).px(sp(3.0)).py(sp(1.0));
    if pairing {
        controls = controls.child(
            pieces::btn("Leave pairing", BtnKind::Secondary, BtnSize::Touch, t)
                .key("phone-client-back")
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::GoBack)
                }),
        );
    } else if unpaired {
        controls = controls.child(
            pieces::btn("Pair computer", BtnKind::Primary, BtnSize::Touch, t)
                .key("phone-client-pair")
                .on_press(|state: &mut RuneShellState| {
                    state.navigate_workspace(Route::Pair(PairStep::Welcome))
                }),
        );
    } else {
        return None;
    }
    Some(controls)
}

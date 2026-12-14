//! Actions owned by the phone shell while a local root is selected.

use heiko_ui_client::bundle::Verified;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, sp},
};
use heiko_ui_state::{pairing::PairStep, route::Route};
use rune::{El, row};

use super::root::ActiveRoot;
use crate::{RuneShellState, ShellAction};

impl RuneShellState {
    /// Validates the platform-provided opt-in root and keeps native recovery
    /// and pairing available independently of its layout.
    pub fn start_phone_client_root(&mut self, bytes: &[u8], digest: &str) {
        self.phone_client_opt_in = true;
        self.window_root = ActiveRoot::Bundled;
        match Verified::verify(bytes, digest)
            .and_then(|archive| self.install_default_luau_root(&archive))
        {
            Ok(()) => {
                self.packaged_root_recovery = false;
                self.phone_client_recovery_reason = None;
            }
            Err(error) => {
                self.packaged_root_recovery = true;
                self.phone_client_recovery_reason = Some(error);
            }
        }
    }

    pub fn phone_client_recovery_reason(&self) -> Option<&str> {
        self.phone_client_recovery_reason.as_deref()
    }

    pub fn phone_client_root_ready(&self) -> bool {
        self.phone_client_opt_in
            && matches!(self.window_root, ActiveRoot::Installed { .. })
    }

    pub fn take_phone_native_request(&mut self) -> bool {
        std::mem::take(&mut self.phone_native_requested)
    }
}

pub(super) fn controls(s: &RuneShellState, t: &Theme) -> Option<El> {
    if !s.phone_client_opt_in {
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
    }
    if s.phone_client_root_ready() {
        controls = controls.child(
            pieces::btn(
                "Use native interface",
                BtnKind::Secondary,
                BtnSize::Touch,
                t,
            )
            .key("phone-client-recover")
            .on_press(|state: &mut RuneShellState| {
                state.window_root = ActiveRoot::Bundled;
                state.packaged_root_recovery = false;
                state.phone_native_requested = true;
            }),
        );
    } else if !unpaired && !pairing {
        return None;
    }
    Some(controls)
}

//! Toolkit-agnostic side effects emitted by pure shell dispatchers and
//! applied by the active UI renderer (e.g., Rune `Tx`) at the boundary.

use crate::shell::luau_root::ui_state::setup_helpers::FolderRequest;

/// Side effect requested by a toolkit-agnostic shell dispatcher.
#[derive(Clone, Debug, PartialEq)]
pub enum ShellEffect {
    FocusWhenShown {
        key: String,
        select_all: bool,
    },
    ScrollToInstant {
        key: String,
        x: f32,
        y: f32,
    },
    ScrollIntoViewIn {
        container: String,
        target: String,
    },
    OpenRepoFolderDialog {
        title: String,
        request: FolderRequest,
    },
}

/// Applies neutral [`ShellEffect`]s to Rune's [`rune::Tx`] at the renderer boundary.
pub(crate) fn apply_rune_effects(effects: Vec<ShellEffect>, tx: &mut rune::Tx) {
    for effect in effects {
        match effect {
            ShellEffect::FocusWhenShown { key, select_all } => {
                tx.focus_when_shown(key, select_all);
            }
            ShellEffect::ScrollToInstant { key, x, y } => {
                tx.scroll_to_instant(key, x, y);
            }
            ShellEffect::ScrollIntoViewIn { container, target } => {
                tx.scroll_into_view_in(container, target);
            }
            ShellEffect::OpenRepoFolderDialog { title, request } => {
                tx.open_folder(
                    rune::FileDialogOptions {
                        title,
                        ..Default::default()
                    },
                    move |state: &mut crate::RuneShellState, answer, _| {
                        crate::shell::luau_root::ui_state::setup_helpers::resolve_folder(
                            state,
                            &request,
                            answer.map_err(|error| error.to_string()),
                        );
                    },
                );
            }
        }
    }
}

//! Applies toolkit-neutral [`heiko_ui_shell::ShellEffect`]s to Rune's [`rune::Tx`].

pub use heiko_ui_shell::{FolderRequest, ShellEffect};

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

// Native proposed-moves slot for the Issues board.
use heiko_ui_plugin::points::{self, AtProject, ProposedMove};
use heiko_ui_state::route::Route;

use crate::{RuneShellState, plugins::contributions_by};

pub(crate) const MOVES_SLOT: &str = "native/issues-proposed-moves";

#[derive(PartialEq)]
pub(crate) struct IssuesBoard {
    project: String,
    moves: Option<(&'static str, Vec<ProposedMove>)>,
}

impl IssuesBoard {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let project = state.with_workspace(|workspace| {
            let Route::Issues { .. } = workspace.route() else {
                return None;
            };
            Some(
                workspace
                    .active_project_id()
                    .map(|id| id.0)
                    .unwrap_or_default(),
            )
        })?;

        let book_entry = (!project.is_empty()).then(|| {
            let at = AtProject::new(project.clone());
            contributions_by(state, points::ISSUES, &at)
                .into_iter()
                .next()
        })?;

        let moves = book_entry.and_then(|(book_plugin, book)| {
            (!book.moves.is_empty()).then_some((book_plugin, book.moves))
        });

        Some(Self { project, moves })
    }

    pub(crate) fn has_moves(&self) -> bool {
        self.moves.is_some()
    }

    pub(crate) fn draw_moves(
        &self,
        theme: &heiko_ui_kit_rune::theme::Theme,
    ) -> Option<rune::El> {
        let (plugin, moves) = self.moves.as_ref()?;
        Some(crate::issue_controls::proposed_moves_view(
            plugin,
            &self.project,
            moves,
            theme,
        ))
    }
}

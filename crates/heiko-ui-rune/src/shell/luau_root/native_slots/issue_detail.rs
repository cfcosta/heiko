// Native triage and proposed-moves slot for one project issue.
use heiko_ui_plugin::points::{self, AtProject, IssueHead, ProposedMove};
use heiko_ui_state::route::Route;

use crate::{RuneShellState, plugins::contributions_by};

pub(crate) const TRIAGE_SLOT: &str = "native/issue-detail-triage";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) has_triage: bool,
    pub(crate) has_moves: bool,
}

#[derive(PartialEq)]
pub(crate) struct IssueDetail {
    pub(crate) view: View,
    project: String,
    keeper: Option<(&'static str, Option<String>)>,
    found_issue: Option<IssueHead>,
    matching_moves: Vec<(&'static str, ProposedMove)>,
}

impl IssueDetail {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let (issue_id, project) = state.with_workspace(|workspace| {
            let Route::Issue { issue } = workspace.route() else {
                return None;
            };
            Some((
                issue.clone(),
                workspace
                    .active_project_id()
                    .map(|id| id.0)
                    .unwrap_or_default(),
            ))
        })?;

        let mut found_issue: Option<IssueHead> = None;
        let mut matching_moves: Vec<(&'static str, ProposedMove)> = Vec::new();
        let mut keeper: Option<(&'static str, Option<String>)> = None;

        if !project.is_empty() {
            let at = AtProject::new(project.clone());
            for (plugin, book) in contributions_by(state, points::ISSUES, &at) {
                if let Some(issue) = book.issue(&issue_id) {
                    for proposed in &book.moves {
                        if proposed.issue == issue_id {
                            matching_moves.push((plugin, proposed.clone()));
                        }
                    }
                    found_issue = Some(issue.clone());
                    keeper = Some((plugin, book.edit.clone()));
                    break;
                }
            }
        }

        let has_triage =
            found_issue.is_some() && !project.is_empty() && keeper.is_some();
        let has_moves = !matching_moves.is_empty() && !project.is_empty();

        Some(Self {
            view: View {
                has_triage,
                has_moves,
            },
            project,
            keeper,
            found_issue,
            matching_moves,
        })
    }

    pub(crate) fn draw_triage(
        &self,
        theme: &heiko_ui_kit_rune::theme::Theme,
    ) -> Option<rune::El> {
        if self.project.is_empty() {
            return None;
        }
        let mut stack = rune::col()
            .w_full()
            .min_w(0.0)
            .gap(heiko_ui_kit_rune::theme::sp(2.5));
        let mut has_any = false;
        if let (Some((plugin, edit_action)), Some(issue)) =
            (&self.keeper, &self.found_issue)
        {
            stack = stack.child(crate::issue_controls::issue_triage_bar(
                plugin,
                edit_action.as_deref(),
                &self.project,
                issue,
                theme,
            ));
            has_any = true;
        }
        for (plugin, proposed) in &self.matching_moves {
            stack = stack.child(crate::issue_controls::proposed_moves_view(
                plugin,
                &self.project,
                std::slice::from_ref(proposed),
                theme,
            ));
            has_any = true;
        }
        has_any.then_some(stack)
    }
}

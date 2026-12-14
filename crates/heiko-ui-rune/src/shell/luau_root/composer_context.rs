//! Host state projection and action validation for the composer issue picker
//! and contributed composer bands.

use heiko_ui_client::{
    composer::Mode,
    composer_context::{
        Action,
        Answer,
        Binding,
        Hint,
        IssueOption,
        MountSlot,
        View,
    },
};
use heiko_ui_plugin::points::{self, AtProject, AtRun};
use heiko_ui_state::{route::Route, view::RunView};

use super::{
    canonical_digest as digest,
    display_capped as display,
    scoped_plugin,
};
use crate::{
    RuneShellState,
    ShellAction,
    machines::ComposerPopover,
    plugins::contributions_by,
};

pub(crate) const BAND_SLOT_PREFIX: &str = "plugin/composer-band/";
pub(crate) const REPLACEMENT_SLOT: &str = "plugin/composer-replacement";
pub(crate) const FETCH_PREFIX: &str = "heiko-composer-context/";

const MAX_ISSUES_PER_BOOK: usize = 16;

#[derive(Clone, PartialEq)]
pub(crate) struct ComposerContext {
    pub(crate) view: View,
    mode: Mode,
    scope: scoped_plugin::Scope,
    hint_prompt: Option<String>,
}

impl ComposerContext {
    /// Captures the current project-scoped issues/hint (for `NewRun`) or
    /// run-scoped bands/replacement/answer (for `Run` and `Preview`).
    pub(crate) fn capture(state: &RuneShellState, mode: Mode) -> Self {
        let (route, project, picked_issue, target_run) =
            state.with_workspace(|workspace| {
                let route = workspace.route().clone();
                let project = workspace.active_project_id();
                let picked = workspace.new_run_issue().map(str::to_owned);
                let run = resolve_target_run(workspace, mode);
                (route, project, picked, run)
            });
        let project_name = project.as_ref().map(|id| id.0.clone());
        let scope = scoped_plugin::Scope::new(
            state,
            route.clone(),
            project_name.as_deref(),
        );

        let show_issue_picker = mode == Mode::NewRun;
        let issue_picker_open = show_issue_picker
            && state.composer_popover.is(ComposerPopover::Issue);
        let selected_issue_label = if show_issue_picker {
            picked_issue
                .clone()
                .unwrap_or_else(|| "no issue".to_owned())
        } else {
            "no issue".to_owned()
        };

        let mut issues = Vec::new();
        let mut hint = None;
        let mut hint_prompt = None;
        if show_issue_picker && let Some(project_id) = project.clone() {
            let at_project = AtProject {
                project: project_id,
            };
            for (_, book) in
                contributions_by(state, points::ISSUES, &at_project)
            {
                for issue in book.issues.iter().take(MAX_ISSUES_PER_BOOK) {
                    let active =
                        picked_issue.as_deref() == Some(issue.id.as_str());
                    issues.push(IssueOption {
                        id: issue.id.clone(),
                        title: display(&issue.title, 156),
                        active,
                    });
                }
            }
            if let Some((_, contributed)) =
                contributions_by(state, points::COMPOSER_HINT, &at_project)
                    .into_iter()
                    .next()
            {
                let has_prompt = !contributed.prompt.trim().is_empty();
                if has_prompt {
                    hint_prompt = Some(contributed.prompt);
                }
                hint = Some(Hint {
                    placeholder: display(&contributed.placeholder, 156),
                    has_prompt,
                });
            }
        }

        let mut bands = Vec::new();
        let mut replacement = None;
        let mut answer = None;
        let mut answer_args = None;

        if !show_issue_picker && let Some(run) = target_run.as_ref() {
            let at_run = AtRun { run: run.info() };
            for (index, (owner, _)) in
                contributions_by(state, points::COMPOSER_BAND, &at_run)
                    .into_iter()
                    .enumerate()
            {
                let mount = format!("{BAND_SLOT_PREFIX}{index}/{owner}");
                bands.push(MountSlot {
                    mount,
                    owner: owner.to_owned(),
                });
            }
            if run.ending.is_none() {
                if let Some((first_owner, _)) =
                    contributions_by(state, points::COMPOSER, &at_run).first()
                {
                    replacement = Some(MountSlot {
                        mount: REPLACEMENT_SLOT.to_owned(),
                        owner: (*first_owner).to_owned(),
                    });
                }
                if let Some((owner, contributed)) =
                    contributions_by(state, points::COMPOSER_ANSWER, &at_run)
                        .into_iter()
                        .next()
                {
                    answer = Some(Answer {
                        placeholder: display(&contributed.placeholder, 156),
                        owner: owner.to_owned(),
                        action: contributed.action,
                    });
                    answer_args = Some(contributed.args);
                }
            }
        }

        let target_run_id = target_run.as_ref().map(|run| run.id.clone());
        let revision = digest((
            mode,
            format!("{route:?}"),
            &project_name,
            target_run_id.as_ref().map(|id| id.0.as_ref()),
            &picked_issue,
            show_issue_picker,
            issue_picker_open,
            &issues,
            &bands,
            &replacement,
            &hint,
            &answer,
            answer_args.as_ref(),
        ));

        Self {
            view: View {
                revision,
                project: project_name,
                show_issue_picker,
                issue_picker_open,
                selected_issue_label,
                issues,
                bands,
                replacement,
                hint,
                answer,
            },
            mode,
            scope,
            hint_prompt,
        }
    }

    /// Returns `true` when `binding` is valid for this captured snapshot.
    pub(crate) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    /// Validates `binding` against live host state and applies it only if the
    /// exact revision, scope, and target remain current.
    pub(crate) fn apply(
        self,
        state: &mut RuneShellState,
        binding: &Binding,
    ) -> bool {
        if !self.scope.active(state) {
            return false;
        }
        let live = Self::capture(state, self.mode);
        if live.view.revision != self.view.revision || !live.admits(binding) {
            return false;
        }
        match &binding.action {
            Action::ToggleIssuePicker {} => {
                state.apply(ShellAction::ToggleComposerPopover(
                    ComposerPopover::Issue,
                ));
                true
            }
            Action::SelectIssue { id } => {
                state.apply(ShellAction::SelectIssue(id.clone()));
                true
            }
            Action::ApplyHint {} => {
                let Some(prompt) = live.hint_prompt else {
                    return false;
                };
                if !state.composer_text().trim().is_empty() {
                    return false;
                }
                state.set_composer_text(prompt);
                true
            }
        }
    }
}

fn resolve_target_run(
    workspace: &heiko_ui_state::workspace::headless::HeadlessWorkspace,
    mode: Mode,
) -> Option<RunView> {
    match mode {
        Mode::NewRun => None,
        Mode::Run => {
            let Route::Run(run_id) = workspace.route() else {
                return None;
            };
            workspace
                .synced
                .runs
                .iter()
                .find(|run| {
                    &run.id == run_id && workspace.run_in_active_project(run)
                })
                .cloned()
        }
        Mode::Preview => {
            let target = workspace.composer_target_run()?;
            workspace
                .synced
                .runs
                .iter()
                .find(|run| {
                    run.id == target
                        && run.ending.is_none()
                        && workspace.run_in_active_project(run)
                })
                .cloned()
        }
    }
}

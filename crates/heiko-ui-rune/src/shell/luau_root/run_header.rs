//! Narrow selected-run header, review eligibility, and alert bindings.

use heiko_agent::tool::RunId;
use heiko_ui_client::run_header::{
    Action,
    Alert,
    Binding,
    Chrome,
    ForkFailure,
    ReviewOffer,
};
use heiko_ui_kit_rune::theme::{size, sp};
use heiko_ui_plugin::points::{self, AtRun};
use heiko_ui_state::{
    client_workspace::SelectedRun,
    route::Route,
    ship::{offers_review, review_ship},
    view::Origin,
    workspace::headless::HeadlessWorkspace,
};

use super::canonical_digest as digest;
use crate::state::{RuneShellState, ShellLayout};

const MAX_TITLE_BYTES: usize = 8192;
pub(super) const BANNERS_SLOT: &str = "native/run-banners";

#[derive(PartialEq)]
pub(super) struct RunHeader {
    pub(super) chrome: Chrome,
    run_id: Option<RunId>,
}

impl RunHeader {
    /// Reads only narrow header fields, review eligibility, and run-scoped
    /// alerts from the borrowed selected run without cloning or touching the
    /// transcript.
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        selected: &SelectedRun<'_>,
    ) -> Option<Self> {
        let Route::Run(route_id) = workspace.route() else {
            return None;
        };
        let project = workspace.active_project_id();
        let project_id = project.as_ref().map(|id| id.as_str());
        let Some(run) = selected
            .run()
            .filter(|run| run.title.len() <= MAX_TITLE_BYTES)
        else {
            return Some(Self {
                chrome: Chrome {
                    revision: digest((
                        "unavailable",
                        route_id.0.as_ref(),
                        project_id,
                    )),
                    available: false,
                    project: String::new(),
                    branch: String::new(),
                    title: String::new(),
                    can_cancel: false,
                    cancelling: false,
                    fork_origin: None,
                    review: None,
                    alert: None,
                    fork_failure: None,
                },
                run_id: None,
            });
        };
        let project_label = (!run.project.0.is_empty())
            .then_some(run.project.0.as_ref())
            .or(project_id)
            .map(|id| {
                workspace
                    .synced
                    .catalog
                    .projects
                    .iter()
                    .find(|entry| entry.id.0.as_str() == id)
                    .map(|entry| entry.name.clone())
                    .or_else(|| {
                        state
                            .projects
                            .iter()
                            .find(|entry| entry.id == id)
                            .map(|entry| entry.name.clone())
                    })
                    .unwrap_or_else(|| id.to_owned())
            })
            .unwrap_or_default();
        let branch = state
            .runs
            .iter()
            .find(|entry| entry.id == run.id.0.as_ref())
            .map(|entry| entry.branch.clone())
            .unwrap_or_else(|| "main".to_owned());
        let title = run.title.clone();
        let can_cancel = run.status.is_live();
        let cancelling =
            can_cancel && state.cancelling_runs.contains(run.id.0.as_ref());
        let fork_origin = match &run.origin {
            Origin::Fork { turn, .. } => Some(*turn),
            Origin::Root | Origin::SubAgent { .. } => None,
        };
        let pr = workspace.synced.pull_requests.get(&run.id);
        let review = offers_review(run, pr).then(|| {
            let ship = review_ship(Some(run), pr, workspace.ship.get(&run.id));
            let unpushed = pr
                .map(|pr| {
                    if !pr.is_open() {
                        pr.commits.len()
                            + pr.siblings
                                .iter()
                                .map(|sib| sib.commits.len())
                                .sum::<usize>()
                    } else {
                        ship.behind.len()
                    }
                })
                .unwrap_or(0)
                .try_into()
                .unwrap_or(u32::MAX);
            ReviewOffer {
                stage: ship.stage.label().to_owned(),
                unpushed,
            }
        });
        let alert = state
            .run_alert
            .as_ref()
            .filter(|alert| *run.id.0 == *alert.run)
            .map(|alert| Alert {
                title: alert.title.clone(),
                message: alert.message.clone(),
            });
        let fork_failure =
            state.forks.get(run.id.0.as_ref()).and_then(|intent| {
                let error = intent.error.as_deref()?;
                Some(ForkFailure {
                    error: error.to_owned(),
                    prompt: intent.prompt.clone(),
                    can_edit: !intent.prompt.is_empty()
                        || !intent.images.is_empty(),
                })
            });
        let revision = digest((
            project_id,
            &project_label,
            run.id.0.as_ref(),
            &branch,
            &title,
            can_cancel,
            cancelling,
            fork_origin,
            &review,
            &alert,
            &fork_failure,
        ));
        Some(Self {
            chrome: Chrome {
                revision,
                available: true,
                project: project_label,
                branch,
                title,
                can_cancel,
                cancelling,
                fork_origin,
                review,
                alert,
                fork_failure,
            },
            run_id: Some(run.id.clone()),
        })
    }

    pub(super) fn has_run(&self) -> bool {
        self.run_id.is_some()
    }

    pub(super) fn draw_banners(
        &self,
        state: &RuneShellState,
        layout: ShellLayout,
    ) -> Option<rune::El> {
        let Some(run_id) = self.run_id.as_ref() else {
            return Some(rune::el().key("run-plugin-banners-empty"));
        };
        let Some(run) = state.with_workspace(|ws| {
            ws.synced.runs.iter().find(|r| &r.id == run_id).cloned()
        }) else {
            return Some(rune::el().key("run-plugin-banners-empty"));
        };
        let at_run = AtRun { run: run.info() };
        let banner_w = if layout.is_phone() {
            (state.screen_width() - sp(8.0)).max(240.0)
        } else {
            (state.screen_width() - size::SIDEBAR - sp(12.0))
                .clamp(320.0, size::THREAD)
        };
        let banner_els = crate::plugins::drawn_point(
            state,
            points::RUN_BANNER,
            &at_run,
            banner_w,
        );
        if banner_els.is_empty() {
            return Some(rune::el().key("run-plugin-banners-empty"));
        }
        Some(
            rune::col()
                .key("run-plugin-banners")
                .w_full()
                .min_w(0.0)
                .gap(sp(2.0))
                .children(banner_els),
        )
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.run_id.is_some() && self.chrome.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        let Some(run_id) = self.run_id else {
            return;
        };
        match &binding.action {
            Action::OpenReview {} => {
                state.navigate_workspace(Route::PullRequest(run_id));
            }
            Action::Fork {} => {
                state.apply(crate::ShellAction::ForkActiveRun);
            }
            Action::Cancel {} => {
                state.stop_run(&run_id);
            }
            Action::DismissAlert {} => {
                state.dismiss_run_alert();
            }
            Action::RetryFork {} => {
                state.retry_fork(run_id.0.as_ref());
            }
            Action::EditFork {} => {
                state.edit_fork(run_id.0.as_ref());
            }
            Action::DismissFork {} => {
                state.dismiss_fork(run_id.0.as_ref());
            }
        }
    }
}

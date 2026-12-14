//! Bounded host projection and strict authorization for Review & ship Merge (#359).

use heiko_agent::tool::RunId;
use heiko_ui_client::review_merge::{
    Action,
    Binding,
    MAX_REPOS,
    MergeState,
    RepoRevision,
    View,
};
use heiko_ui_state::{
    pull_request::PullRequest,
    route::Route,
    ship::{ShipIntent, Stage},
    workspace::headless::HeadlessWorkspace,
};

use super::{
    canonical_digest as digest,
    review_status::{collect_pr_repos, format_ship_error, head_revision_for},
};
use crate::state::RuneShellState;

#[derive(PartialEq)]
pub(super) struct ReviewMerge {
    pub(super) run_id: RunId,
    pub(super) view: View,
}

impl ReviewMerge {
    pub(super) fn capture(workspace: &HeadlessWorkspace) -> Option<Self> {
        let Route::PullRequest(run_id) = workspace.route() else {
            return None;
        };
        let run_id = run_id.clone();
        let run = workspace.synced.runs.iter().find(|r| r.id == run_id);
        let pr = workspace.synced.pull_requests.get(&run_id);
        let ship = workspace.review_ship(&run_id);

        let mut revisions: Vec<RepoRevision> = pr
            .map(|p| {
                collect_pr_repos(p, MAX_REPOS)
                    .into_iter()
                    .map(|entry| RepoRevision {
                        repo: entry.repo.to_owned(),
                        head_revision: head_revision_for(
                            run, entry.repo, entry.name,
                        ),
                        pr_revision: entry.revisions.revision.clone(),
                        pushed_revision: entry.revisions.pushed.clone(),
                        checks_on: entry.revisions.checks_on.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        revisions.sort();
        let all_validated = !revisions.is_empty()
            && revisions.iter().all(RepoRevision::is_validated_current);
        let host_allows_merge = ship.stage == Stage::Ready
            && ship.actions.contains(&ShipIntent::Merge)
            && all_validated;
        let pr_open = pr.is_some_and(PullRequest::is_open);
        let run_error = format_ship_error(ship.error.as_deref());

        let (state, can_merge, can_retry, label, error, outcome) =
            if ship.stage == Stage::Merged {
                let count = revisions.len().max(1);
                let text = if count > 1 {
                    format!("Merged {count} pull requests")
                } else {
                    "Merged pull request".to_owned()
                };
                (
                    MergeState::Merged,
                    false,
                    false,
                    "Merged".to_owned(),
                    None,
                    Some(text),
                )
            } else if ship.stage == Stage::Merging {
                (
                    MergeState::Merging,
                    false,
                    false,
                    "Merging...".to_owned(),
                    None,
                    None,
                )
            } else if pr_open && run_error.is_some() {
                if host_allows_merge {
                    (
                        MergeState::Failed,
                        true,
                        true,
                        "Retry merge".to_owned(),
                        run_error,
                        None,
                    )
                } else {
                    (
                        MergeState::Failed,
                        false,
                        false,
                        "Merge".to_owned(),
                        run_error,
                        None,
                    )
                }
            } else if host_allows_merge {
                (
                    MergeState::Ready,
                    true,
                    false,
                    "Merge".to_owned(),
                    None,
                    None,
                )
            } else {
                (
                    MergeState::Unavailable,
                    false,
                    false,
                    "Merge".to_owned(),
                    None,
                    None,
                )
            };

        let revision = digest((
            run_id.0.as_ref(),
            state,
            can_merge,
            can_retry,
            &label,
            &revisions,
            &error,
            &outcome,
        ));

        let view = View {
            run: run_id.0.to_string(),
            revision,
            state,
            can_merge,
            can_retry,
            label,
            revisions,
            error,
            outcome,
        };

        Some(Self { run_id, view })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = state.with_workspace(Self::capture) else {
            return;
        };
        if live.run_id != self.run_id || !live.admits(binding) {
            return;
        }
        match &binding.action {
            Action::Merge { .. } => {
                let run_id = live.run_id;
                state.update_workspace(|ws| {
                    ((), ws.ship(&run_id, ShipIntent::Merge))
                });
            }
        }
    }
}

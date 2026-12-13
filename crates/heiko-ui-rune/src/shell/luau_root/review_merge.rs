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
    pull_request::{PullRequest, Revisions},
    route::Route,
    ship::{ShipIntent, Stage},
    view::RunView,
    workspace::headless::HeadlessWorkspace,
};

use super::{canonical_digest as digest, display_capped as display};
use crate::state::RuneShellState;

#[derive(PartialEq)]
pub(super) struct ReviewMerge {
    pub(super) run_id: RunId,
    pub(super) view: View,
}

fn repo_revision(
    repo: &str,
    repo_name: &str,
    revisions: &Revisions,
    run: Option<&RunView>,
) -> RepoRevision {
    let name = if repo_name.is_empty() {
        repo
    } else {
        repo_name
    };
    let head_revision = run
        .and_then(|r| r.heads.get(name).or_else(|| r.heads.get(repo)).cloned());
    RepoRevision {
        repo: repo.to_owned(),
        head_revision,
        pr_revision: revisions.revision.clone(),
        pushed_revision: revisions.pushed.clone(),
        checks_on: revisions.checks_on.clone(),
    }
}

fn collect_revisions(
    pr: &PullRequest,
    run: Option<&RunView>,
) -> Vec<RepoRevision> {
    let mut entries = Vec::new();
    if !pr.repo.is_empty() {
        entries.push(repo_revision(
            &pr.repo,
            &pr.repo_name,
            &pr.revisions,
            run,
        ));
    }
    for sib in &pr.siblings {
        if entries.len() >= MAX_REPOS {
            break;
        }
        entries.push(repo_revision(
            &sib.repo,
            &sib.repo_name,
            &sib.revisions,
            run,
        ));
    }
    entries.sort();
    entries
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

        let revisions =
            pr.map(|p| collect_revisions(p, run)).unwrap_or_default();
        let all_validated = !revisions.is_empty()
            && revisions.iter().all(RepoRevision::is_validated_current);
        let host_allows_merge = ship.stage == Stage::Ready
            && ship.actions.contains(&ShipIntent::Merge)
            && all_validated;
        let pr_open = pr.is_some_and(PullRequest::is_open);
        let run_error = ship
            .error
            .as_deref()
            .filter(|e| !e.is_empty())
            .map(|e| display(e, 320));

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

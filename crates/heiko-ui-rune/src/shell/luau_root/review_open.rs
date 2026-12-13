//! Bounded host projection and strict authorization for Review & ship Open
//! pull request (#358).

use heiko_agent::tool::RunId;
use heiko_ui_client::review_open::{
    Action,
    Binding,
    MAX_REPOS,
    OpenState,
    RepoSnapshot,
    View,
};
use heiko_ui_state::{
    pull_request::{PrState, PullRequest, Revisions},
    route::Route,
    ship::{ShipIntent, Stage},
    view::RunView,
    workspace::headless::HeadlessWorkspace,
};

use super::{canonical_digest as digest, display_capped as display};
use crate::state::RuneShellState;

#[derive(PartialEq)]
pub(super) struct ReviewOpen {
    pub(super) run_id: RunId,
    pub(super) view: View,
}

fn repo_snapshot(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
    repo: &str,
    repo_name: &str,
    base: &str,
    drafted_title: &str,
    drafted_body: &str,
    revisions: &Revisions,
    run: Option<&RunView>,
) -> (RepoSnapshot, bool) {
    let name = if repo_name.is_empty() {
        repo
    } else {
        repo_name
    };
    let head_revision = run
        .and_then(|r| r.heads.get(name).or_else(|| r.heads.get(repo)).cloned());
    let head_matches_draft =
        match (head_revision.as_deref(), revisions.revision.as_deref()) {
            (Some(head), Some(draft_rev)) => {
                !head.is_empty() && !draft_rev.is_empty() && head == draft_rev
            }
            _ => false,
        };
    let (title, body) = workspace
        .pull_request_text(run_id, repo)
        .unwrap_or_else(|| (drafted_title.to_owned(), drafted_body.to_owned()));
    let snapshot = RepoSnapshot {
        repo: repo.to_owned(),
        head_revision,
        base: base.to_owned(),
        title,
        body,
    };
    let current = head_matches_draft && snapshot.is_openable();
    (snapshot, current)
}

fn collect_repos(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
    pr: &PullRequest,
    run: Option<&RunView>,
) -> (Vec<RepoSnapshot>, bool) {
    let mut entries = Vec::new();
    let mut all_current = pr.total_prs() <= MAX_REPOS;
    if !pr.repo.is_empty() {
        let (snap, current) = repo_snapshot(
            workspace,
            run_id,
            &pr.repo,
            &pr.repo_name,
            &pr.base,
            &pr.title,
            &pr.body,
            &pr.revisions,
            run,
        );
        all_current &= current;
        entries.push(snap);
    }
    for sib in &pr.siblings {
        if entries.len() >= MAX_REPOS {
            all_current = false;
            break;
        }
        let (snap, current) = repo_snapshot(
            workspace,
            run_id,
            &sib.repo,
            &sib.repo_name,
            &sib.base,
            &sib.title,
            &sib.body,
            &sib.revisions,
            run,
        );
        all_current &= current;
        entries.push(snap);
    }
    entries.sort();
    let ready = !entries.is_empty() && all_current;
    (entries, ready)
}

impl ReviewOpen {
    pub(super) fn capture(workspace: &HeadlessWorkspace) -> Option<Self> {
        let Route::PullRequest(run_id) = workspace.route() else {
            return None;
        };
        let run_id = run_id.clone();
        let run = workspace.synced.runs.iter().find(|r| r.id == run_id);
        let pr = workspace.synced.pull_requests.get(&run_id);
        let ship = workspace.review_ship(&run_id);

        let (repos, all_current) = pr
            .map(|p| collect_repos(workspace, &run_id, p, run))
            .unwrap_or_else(|| (Vec::new(), false));

        let pr_open = pr.is_some_and(PullRequest::is_open);
        let host_allows_open = ship.stage == Stage::Draft
            && ship.actions.contains(&ShipIntent::Open)
            && ship.behind.is_empty()
            && all_current;

        let run_error = ship
            .error
            .as_deref()
            .filter(|e| !e.is_empty())
            .map(|e| display(e, 320))
            .or_else(|| match pr.map(|p| &p.state) {
                Some(PrState::Failed(msg)) if !msg.is_empty() => {
                    Some(display(msg, 320))
                }
                _ => None,
            });

        let (state, can_open, can_retry, label, error, outcome) = if matches!(
            ship.stage,
            Stage::Merging | Stage::Merged | Stage::Closed
        ) {
            (
                OpenState::Unavailable,
                false,
                false,
                "Open pull request".to_owned(),
                None,
                None,
            )
        } else if pr_open {
            let count = repos.len().max(1);
            let text = if count > 1 {
                format!("Opened {count} pull requests")
            } else {
                "Opened pull request".to_owned()
            };
            (
                OpenState::Opened,
                false,
                false,
                "Opened".to_owned(),
                None,
                Some(text),
            )
        } else if ship.stage == Stage::Opening {
            (
                OpenState::Opening,
                false,
                false,
                "Opening...".to_owned(),
                None,
                None,
            )
        } else if pr.is_some() && run_error.is_some() {
            if host_allows_open {
                (
                    OpenState::Failed,
                    true,
                    true,
                    "Retry open".to_owned(),
                    run_error,
                    None,
                )
            } else {
                (
                    OpenState::Failed,
                    false,
                    false,
                    "Open pull request".to_owned(),
                    run_error,
                    None,
                )
            }
        } else if host_allows_open {
            (
                OpenState::Ready,
                true,
                false,
                "Open pull request".to_owned(),
                None,
                None,
            )
        } else {
            (
                OpenState::Unavailable,
                false,
                false,
                "Open pull request".to_owned(),
                None,
                None,
            )
        };

        let proposal_version = digest((
            run_id.0.as_ref(),
            pr.map(|p| (p.draft, p.keep_pushing)),
            &repos,
        ));
        let revision = digest((
            run_id.0.as_ref(),
            &proposal_version,
            state,
            can_open,
            can_retry,
            &label,
            &repos,
            &error,
            &outcome,
        ));

        let view = View {
            run: run_id.0.to_string(),
            revision,
            proposal_version,
            state,
            can_open,
            can_retry,
            label,
            repos,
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
            Action::Open { .. } => {
                let run_id = live.run_id;
                state.update_workspace(|ws| {
                    ((), ws.ship(&run_id, ShipIntent::Open))
                });
            }
        }
    }
}

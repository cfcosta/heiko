//! Direct dispatch handlers for Review & ship and Compare forks.

use heiko_agent::tool::RunId;
use heiko_ui_state::{
    route::Route,
    ship::{Pending, ShipIntent, Stage},
    workspace::WorkspaceEvent,
};
use rune::Tx;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    shell::luau_root::ui_state::review::{
        MAX_REPOS,
        collect_pr_repos,
        evaluate_review_merge,
        evaluate_review_open,
        is_safe_external_url,
    },
    state::{DesktopAction, RuneShellState},
};

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ReviewDispatchEvent {
    ReviewSelectRepo {
        repo: String,
        #[serde(default)]
        revision: Option<String>,
    },
    ReviewOpenLink {
        repo: String,
    },
    ReviewBackToRun,
    ReviewDraftWrite {
        run: String,
    },
    ReviewOpen {
        run: String,
        proposal_version: String,
    },
    ReviewMerge {
        run: String,
        revisions_digest: String,
    },
    CompareKeepMain {
        main_id: String,
        fork_id: String,
    },
    CompareKeepFork {
        main_id: String,
        fork_id: String,
    },
    CompareRequestDropFork {
        main_id: String,
        fork_id: String,
    },
    CompareConfirmDropFork {
        main_id: String,
        fork_id: String,
    },
    CompareCancelDrop,
    CompareBack,
}

fn live_pair_valid(
    state: &RuneShellState,
    expected_main: &RunId,
    expected_fork: &RunId,
) -> bool {
    if expected_main == expected_fork
        || expected_main.0.is_empty()
        || expected_fork.0.is_empty()
    {
        return false;
    }
    state.with_workspace(|ws| {
        let Route::Compare { main, fork } = ws.route() else {
            return false;
        };
        if main != expected_main || fork != expected_fork {
            return false;
        }
        let is_active = |id: &RunId| {
            ws.synced
                .runs
                .iter()
                .any(|r| &r.id == id && r.ending.is_none())
        };
        is_active(expected_main) && is_active(expected_fork)
    })
}

/// Applies a Review & ship or Compare forks direct dispatch payload.
///
/// Returns `true` when `value` matched a review/compare event kind (whether or
/// not live validation admitted the mutation).
pub(super) fn try_apply(
    state: &mut RuneShellState,
    _tx: Option<&mut Tx>,
    value: &Value,
) -> bool {
    let Ok(event) =
        serde_json::from_value::<ReviewDispatchEvent>(value.clone())
    else {
        return false;
    };

    match event {
        ReviewDispatchEvent::ReviewSelectRepo { repo, revision } => {
            let valid_run = state.with_workspace(|ws| {
                let Route::PullRequest(run_id) = ws.route() else {
                    return None;
                };
                let pr = ws.synced.pull_requests.get(run_id)?;
                let matched =
                    collect_pr_repos(pr, MAX_REPOS).into_iter().any(|entry| {
                        entry.repo == repo
                            && entry.revisions.revision == revision
                    });
                matched.then(|| run_id.clone())
            });
            if let Some(run_id) = valid_run {
                state.review_selected_repo = Some((run_id, repo));
            }
        }
        ReviewDispatchEvent::ReviewOpenLink { repo } => {
            let safe_url = state.with_workspace(|ws| {
                let Route::PullRequest(run_id) = ws.route() else {
                    return None;
                };
                let pr = ws.synced.pull_requests.get(run_id)?;
                collect_pr_repos(pr, MAX_REPOS)
                    .into_iter()
                    .find_map(|entry| {
                        if entry.repo != repo {
                            return None;
                        }
                        entry.state.number_and_url().and_then(|(_, url)| {
                            is_safe_external_url(url).then(|| url.to_owned())
                        })
                    })
            });
            if let Some(url) = safe_url {
                state.push_desktop_action(DesktopAction::OpenUrl(url));
            }
        }
        ReviewDispatchEvent::ReviewBackToRun => {
            let run_id = state.with_workspace(|ws| match ws.route() {
                Route::PullRequest(run_id) => Some(run_id.clone()),
                _ => None,
            });
            if let Some(run_id) = run_id {
                state.navigate_workspace(Route::Run(run_id));
            }
        }
        ReviewDispatchEvent::ReviewDraftWrite { run } => {
            let admitted_run = state.with_workspace(|ws| {
                let Route::PullRequest(run_id) = ws.route() else {
                    return None;
                };
                if run_id.0.as_ref() != run {
                    return None;
                }
                let ship = ws.review_ship(run_id);
                let pending_write = matches!(
                    ws.ship.get(run_id).and_then(|flow| flow.pending),
                    Some(Pending::Writing)
                );
                let can_write = ship.actions.contains(&ShipIntent::Write)
                    && ship.stage != Stage::Writing
                    && !pending_write;
                can_write.then(|| run_id.clone())
            });
            if let Some(run_id) = admitted_run {
                state.update_workspace(|ws| {
                    ((), ws.ship(&run_id, ShipIntent::Write))
                });
            }
        }
        ReviewDispatchEvent::ReviewOpen {
            run,
            proposal_version,
        } => {
            let admitted_run = state.with_workspace(|ws| {
                let Route::PullRequest(run_id) = ws.route() else {
                    return None;
                };
                if run_id.0.as_ref() != run {
                    return None;
                }
                let (_, host_allows_open, live_proposal_version) =
                    evaluate_review_open(ws, run_id);
                (host_allows_open && live_proposal_version == proposal_version)
                    .then(|| run_id.clone())
            });
            if let Some(run_id) = admitted_run {
                state.update_workspace(|ws| {
                    ((), ws.ship(&run_id, ShipIntent::Open))
                });
            }
        }
        ReviewDispatchEvent::ReviewMerge {
            run,
            revisions_digest,
        } => {
            let admitted_run = state.with_workspace(|ws| {
                let Route::PullRequest(run_id) = ws.route() else {
                    return None;
                };
                if run_id.0.as_ref() != run {
                    return None;
                }
                let (_, host_allows_merge, live_revisions_digest) =
                    evaluate_review_merge(ws, run_id);
                (host_allows_merge && live_revisions_digest == revisions_digest)
                    .then(|| run_id.clone())
            });
            if let Some(run_id) = admitted_run {
                state.update_workspace(|ws| {
                    ((), ws.ship(&run_id, ShipIntent::Merge))
                });
            }
        }
        ReviewDispatchEvent::CompareKeepMain { main_id, fork_id } => {
            let main_id = RunId(main_id.into());
            let fork_id = RunId(fork_id.into());
            state.compare_drop_confirm = None;
            if live_pair_valid(state, &main_id, &fork_id) {
                state
                    .pending_workspace_events
                    .push(WorkspaceEvent::KeepBranch { run: main_id });
            }
        }
        ReviewDispatchEvent::CompareKeepFork { main_id, fork_id } => {
            let main_id = RunId(main_id.into());
            let fork_id = RunId(fork_id.into());
            state.compare_drop_confirm = None;
            if live_pair_valid(state, &main_id, &fork_id) {
                state
                    .pending_workspace_events
                    .push(WorkspaceEvent::KeepBranch { run: fork_id });
            }
        }
        ReviewDispatchEvent::CompareRequestDropFork { main_id, fork_id } => {
            let main_id = RunId(main_id.into());
            let fork_id = RunId(fork_id.into());
            if live_pair_valid(state, &main_id, &fork_id) {
                state.compare_drop_confirm = Some((main_id, fork_id));
            }
        }
        ReviewDispatchEvent::CompareConfirmDropFork { main_id, fork_id } => {
            let main_id = RunId(main_id.into());
            let fork_id = RunId(fork_id.into());
            let matched = state.compare_drop_confirm.as_ref()
                == Some(&(main_id.clone(), fork_id.clone()));
            state.compare_drop_confirm = None;
            if matched && live_pair_valid(state, &main_id, &fork_id) {
                state
                    .pending_workspace_events
                    .push(WorkspaceEvent::DropChild { run: fork_id });
            }
        }
        ReviewDispatchEvent::CompareCancelDrop => {
            state.compare_drop_confirm = None;
        }
        ReviewDispatchEvent::CompareBack => {
            state.compare_drop_confirm = None;
            if state.with_workspace(|ws| ws.can_go_back()) {
                state.update_workspace(|ws| ((), ws.go_back()));
            }
        }
    }

    true
}

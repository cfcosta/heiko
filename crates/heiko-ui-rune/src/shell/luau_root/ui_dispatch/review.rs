//! Direct dispatch handlers for Review & ship.

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::ReviewCommand as ReviewDispatchEvent;
use heiko_ui_state::{
    pull_request::{PrState, PullRequest},
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};

use crate::{
    shell::luau_root::ui_state::review::{
        can_write_review,
        evaluate_review_merge,
        evaluate_review_open,
        is_safe_external_url,
        pull_request_text,
    },
    state::{DesktopAction, RuneShellState, ShipPending},
};

fn find_pr_repo_state<'a>(
    pr: &'a PullRequest,
    repo: &str,
) -> Option<&'a PrState> {
    if !pr.repo.is_empty() && pr.repo == repo {
        return Some(&pr.state);
    }
    pr.siblings
        .iter()
        .find(|s| s.repo == repo)
        .map(|s| &s.state)
}

fn pr_route_run_matching<'a>(
    ws: &'a HeadlessWorkspace,
    expected_run: &str,
) -> Option<&'a RunId> {
    match ws.route() {
        Route::PullRequest(run_id) if run_id.0.as_ref() == expected_run => {
            Some(run_id)
        }
        _ => None,
    }
}

fn begin_ship(
    state: &mut RuneShellState,
    run_id: RunId,
    pending: ShipPending,
    clear_edits: bool,
    event: WorkspaceEvent,
) {
    let flow = state.ship_requests.entry(run_id).or_default();
    flow.pending = Some(pending);
    flow.error = None;
    if clear_edits {
        flow.edits.clear();
    }
    state.pending_workspace_events.push(event);
}

/// Applies a Review & ship command.
pub(super) fn apply(state: &mut RuneShellState, event: ReviewDispatchEvent) {
    match event {
        ReviewDispatchEvent::ReviewSelectRepo { repo } => {
            let run_id = state.with_workspace(|ws| {
                let Route::PullRequest(run_id) = ws.route() else {
                    return None;
                };
                let pr = ws.synced.pull_requests.get(run_id)?;
                find_pr_repo_state(pr, &repo).map(|_| run_id.clone())
            });
            if let Some(run_id) = run_id {
                state.review_selected_repo = Some((run_id, repo));
            }
        }
        ReviewDispatchEvent::ReviewOpenLink { repo } => {
            let safe_url = state.with_workspace(|ws| {
                let Route::PullRequest(run_id) = ws.route() else {
                    return None;
                };
                let pr = ws.synced.pull_requests.get(run_id)?;
                let (_, url) =
                    find_pr_repo_state(pr, &repo)?.number_and_url()?;
                is_safe_external_url(url).then(|| url.to_owned())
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
                let run_id = pr_route_run_matching(ws, &run)?;
                can_write_review(ws, run_id, state.ship_requests.get(run_id))
                    .then(|| run_id.clone())
            });
            if let Some(run_id) = admitted_run {
                begin_ship(
                    state,
                    run_id.clone(),
                    ShipPending::Writing,
                    true,
                    WorkspaceEvent::PreparePullRequest { run: run_id },
                );
            }
        }
        ReviewDispatchEvent::ReviewOpen {
            run,
            proposal_version,
        } => {
            let admitted = state.with_workspace(|ws| {
                let run_id = pr_route_run_matching(ws, &run)?;
                let (_, host_allows_open, live_proposal_version) =
                    evaluate_review_open(ws, &state.ship_requests, run_id);
                if !host_allows_open
                    || live_proposal_version != proposal_version
                {
                    return None;
                }
                let pr = ws.synced.pull_requests.get(run_id)?;
                let (title, body) = pull_request_text(
                    ws,
                    &state.ship_requests,
                    run_id,
                    &pr.repo,
                )
                .unwrap_or_default();
                let sibling_edits = state
                    .ship_requests
                    .get(run_id)
                    .map_or_else(Vec::new, |flow| {
                        flow.edits
                            .iter()
                            .filter(|e| e.repo != pr.repo)
                            .cloned()
                            .collect()
                    });
                Some((
                    run_id.clone(),
                    WorkspaceEvent::CreatePullRequest {
                        run: run_id.clone(),
                        title,
                        body,
                        draft: pr.draft,
                        keep_pushing: pr.keep_pushing,
                        reviewers: Vec::new(),
                        sibling_edits,
                    },
                ))
            });
            if let Some((run_id, event)) = admitted {
                begin_ship(state, run_id, ShipPending::Opening, false, event);
            }
        }
        ReviewDispatchEvent::ReviewMerge {
            run,
            revisions_digest,
        } => {
            let admitted_run = state.with_workspace(|ws| {
                let run_id = pr_route_run_matching(ws, &run)?;
                let (_, host_allows_merge, live_revisions_digest) =
                    evaluate_review_merge(
                        ws,
                        state.ship_requests.get(run_id),
                        run_id,
                    );
                (host_allows_merge && live_revisions_digest == revisions_digest)
                    .then(|| run_id.clone())
            });
            if let Some(run_id) = admitted_run {
                begin_ship(
                    state,
                    run_id.clone(),
                    ShipPending::Merging,
                    false,
                    WorkspaceEvent::MergePullRequest { run: run_id },
                );
            }
        }
    }
}

//! Run, transcript and inspector commands.

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::RunCommand as RunAction;
use heiko_ui_data::markdown;
use heiko_ui_state::{launch::LaunchState, route::Route, view::Item};

use super::super::ui_state::run::{
    DETAILS_SECTION,
    TRANSCRIPT_LIST_KEY,
    is_permitted_url,
};
use crate::{
    DesktopAction,
    RuneShellState,
    ShellAction,
    effect::ShellEffect,
    state::SteeringDelivery,
};

#[derive(Copy, Clone)]
enum LaunchOp {
    Retry,
    Edit,
    Dismiss,
}

/// Applies a Run/Transcript/Inspector command against live `RuneShellState`.
pub(super) fn apply(
    state: &mut RuneShellState,
    effects: &mut Vec<ShellEffect>,
    action: RunAction,
) {
    match action {
        RunAction::NewRunRetryLaunch { request } => {
            apply_new_run_launch(state, &request, LaunchOp::Retry);
        }
        RunAction::NewRunEditLaunch { request } => {
            apply_new_run_launch(state, &request, LaunchOp::Edit);
        }
        RunAction::NewRunDismissLaunch { request } => {
            apply_new_run_launch(state, &request, LaunchOp::Dismiss);
        }
        RunAction::NewRunOpenRecentRun { run } => {
            if !run.is_empty() {
                state.apply(ShellAction::Navigate(Route::run_id(run)));
            }
        }

        RunAction::RunHeaderOpenReview => {
            let review_run = state.with_workspace(|ws| {
                let Route::Run(_) = ws.route() else {
                    return None;
                };
                let run = ws.selected_client_run().run()?;
                let pr = ws.synced.pull_requests.get(&run.id);
                crate::shell::luau_root::ui_state::review::offers_review(
                    run, pr,
                )
                .then(|| run.id.clone())
            });
            if let Some(run_id) = review_run {
                state.navigate_workspace(Route::PullRequest(run_id));
            }
        }
        RunAction::RunHeaderCancel => {
            let live_run = state.with_workspace(|ws| {
                let Route::Run(_) = ws.route() else {
                    return None;
                };
                let run = ws.selected_client_run().run()?;
                run.status.is_live().then(|| run.id.clone())
            });
            if let Some(run_id) = live_run
                && !state.cancelling_runs.contains(run_id.0.as_ref())
            {
                state.stop_run(&run_id);
            }
        }
        RunAction::RunHeaderDismissAlert => {
            if let Some(run_id) = active_run_id(state)
                && state
                    .run_alert
                    .as_ref()
                    .is_some_and(|alert| *run_id.0 == *alert.run)
            {
                state.dismiss_run_alert();
            }
        }

        RunAction::RunSteerCancelRun { run } => {
            if let Some(run_id) = active_run_id(state)
                && run_id.0.as_ref() == run.as_str()
                && state.remote_connection() != Some(false)
                && state.can_cancel_active_run()
                && !state.is_cancelling_active_run()
            {
                state.stop_run(&run_id);
            }
        }
        RunAction::RunSteerRecover { run, steer_id } => {
            apply_steer_recovery(state, &run, steer_id, true);
        }
        RunAction::RunSteerDismiss { run, steer_id } => {
            apply_steer_recovery(state, &run, steer_id, false);
        }
        RunAction::RunSteerStartNewRun => {
            state.navigate_workspace(Route::NewRun);
        }

        RunAction::TranscriptSelect { item } => {
            if !item.starts_with("pending:")
                && let Some(run_id) = active_run_id(state)
            {
                state.transcript_selected = Some((run_id, item));
            }
        }
        RunAction::TranscriptJumpToLatest => {
            let count = state.with_workspace(|ws| {
                let Route::Run(_) = ws.route() else {
                    return None;
                };
                ws.selected_client_run().run().map(|run| run.items.len())
            });
            if let Some(count) = count {
                state.transcript_follow_tail = true;
                state.transcript_jump_to_latest = true;
                effects.push(ShellEffect::ScrollToInstant {
                    key: format!("client-list-{TRANSCRIPT_LIST_KEY}"),
                    x: 0.0,
                    y: count as f32 * 56.0,
                });
            }
        }
        RunAction::TranscriptOpenLink { url } => apply_open_link(state, &url),
        RunAction::TranscriptToggleTool { call_id } => {
            if let Some(run_id) = active_run_id(state) {
                state.toggle_card(run_id.0.as_ref(), &call_id);
            }
        }

        RunAction::InspectorToggle => {
            if active_run_id(state).is_some() {
                state.apply(ShellAction::ToggleInspector);
            }
        }
        RunAction::InspectorSelect { section } => {
            if let Some(run_id) = active_run_id(state) {
                state.inspector_selected =
                    (section != DETAILS_SECTION).then_some((run_id, section));
            }
        }
        RunAction::InspectorToggleEvents => {
            if active_run_id(state).is_some() {
                state.apply(ShellAction::ToggleInspectorEvents);
            }
        }
    }
}

fn active_run_id(state: &RuneShellState) -> Option<RunId> {
    state.with_workspace(|ws| {
        let Route::Run(_) = ws.route() else {
            return None;
        };
        ws.selected_client_run().run().map(|run| run.id.clone())
    })
}

fn apply_new_run_launch(
    state: &mut RuneShellState,
    request: &str,
    op: LaunchOp,
) {
    let eligible = state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::NewRun) {
            return false;
        }
        let Some(project) = ws.active_project_id() else {
            return false;
        };
        ws.launches.get(request).is_some_and(|launch| {
            launch.ask.project == project
                && (!matches!(op, LaunchOp::Edit)
                    || matches!(launch.state, LaunchState::Failed(_)))
        })
    });
    if !eligible {
        return;
    }
    match op {
        LaunchOp::Retry => {
            let req = request.to_owned();
            state.update_workspace(|ws| ((), ws.retry_launch(&req)));
        }
        LaunchOp::Edit => state.edit_launch(request),
        LaunchOp::Dismiss => {
            let req = request.to_owned();
            state.update_workspace(|ws| {
                ws.dismiss_launch(&req);
                ((), Vec::new())
            });
        }
    }
}

fn apply_steer_recovery(
    state: &mut RuneShellState,
    run: &str,
    steer_id: u64,
    recover: bool,
) {
    let Some(active) = active_run_id(state) else {
        return;
    };
    if active.0.as_ref() != run {
        return;
    }
    let recoverable = state.pending_steers_for(run).iter().any(|entry| {
        entry.id == steer_id
            && matches!(
                entry.delivery,
                SteeringDelivery::Cancelled | SteeringDelivery::Failed
            )
    });
    if !recoverable {
        return;
    }
    if recover {
        state.recover_pending_steer(run, steer_id);
    } else {
        state.dismiss_pending_steer(run, steer_id);
    }
}

fn apply_open_link(state: &mut RuneShellState, url: &str) {
    if !is_permitted_url(url) {
        return;
    }
    let trimmed = url.trim();
    let has_link = state.with_workspace(|ws| {
        let Route::Run(_) = ws.route() else {
            return false;
        };
        let Some(run) = ws.selected_client_run().run() else {
            return false;
        };
        run.items.iter().any(|item| {
            let body = match item {
                Item::Text(b) | Item::Heiko(b) => b.as_str(),
                Item::Plugin(note) => note.text.as_str(),
                _ => return false,
            };
            super::super::ui_state::run::transcript::blocks_contain_url(
                &markdown::blocks(body),
                trimmed,
            )
        })
    });
    if has_link {
        state.push_desktop_action(DesktopAction::OpenUrl(trimmed.to_owned()));
    }
}

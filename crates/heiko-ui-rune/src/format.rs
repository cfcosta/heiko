//! Shared formatting and status helpers for Luau shell slices.

use std::time::Duration;

use heiko_agent::event::{LimitKind, StopReason};
use heiko_ui_kit_rune::{
    assets::State,
    theme::{size, sp},
};
use heiko_ui_state::{
    attention::Attention,
    view::{RunStatus as ViewRunStatus, RunView},
    workspace::headless::{HeadlessWorkspace, run_attention},
};

use crate::state::{RunStatus, RuneShellState, ShellLayout};

/// Formats token counts compactly (e.g., `184k`, `1M`) with no dollar amounts.
pub(crate) fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        let whole = tokens / 1_000_000;
        let rem = (tokens % 1_000_000) / 100_000;
        if rem == 0 {
            format!("{whole}M")
        } else {
            format!("{whole}.{rem}M")
        }
    } else if tokens >= 1_000 {
        format!("{}k", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

/// Projects a [`ViewRunStatus`] and [`Attention`] into a shell [`RunStatus`].
pub(crate) fn project_run_status(
    status: &ViewRunStatus,
    attention: &Attention,
) -> RunStatus {
    if matches!(
        attention,
        Attention::Asks { .. }
            | Attention::WouldConflict { .. }
            | Attention::ReadyToLand { .. }
            | Attention::ConflictsOnMain { .. }
            | Attention::Queued(_)
    ) {
        return RunStatus::Waiting;
    }
    match status {
        ViewRunStatus::Planning | ViewRunStatus::Running => RunStatus::Running,
        ViewRunStatus::Interrupted => RunStatus::Stopped,
        ViewRunStatus::Finished(StopReason::Stop) => RunStatus::Done,
        ViewRunStatus::Finished(StopReason::Error(_)) => RunStatus::Failed,
        ViewRunStatus::Finished(
            StopReason::Cancelled | StopReason::Limit(_),
        ) => RunStatus::Stopped,
    }
}

/// Human-readable summary of a run's attention state for Inbox rows.
pub(crate) fn attention_summary(
    attention: &Attention,
    unread: usize,
) -> String {
    match attention {
        Attention::Asks { question } => question.clone(),
        Attention::ReadyToLand { changes } => {
            format!(
                "Ready to land ({}).",
                heiko_ui_state::attention::count(*changes, "change")
            )
        }
        Attention::WouldConflict { files } => {
            format!(
                "Landing would conflict in {}.",
                heiko_ui_state::attention::count(files.len(), "file")
            )
        }
        Attention::ConflictsOnMain { files } => {
            format!(
                "Conflicts on main in {}.",
                heiko_ui_state::attention::count(files.len(), "file")
            )
        }
        Attention::Queued(queued) => {
            format!("Queued at #{} to land.", queued.position)
        }
        Attention::Failed => "Run stopped with an error.".to_owned(),
        Attention::Interrupted => "Run was interrupted.".to_owned(),
        Attention::Working { turn } => {
            if unread > 0 {
                format!(
                    "{} unread while working (turn {turn}).",
                    heiko_ui_state::attention::count(unread, "reply")
                )
            } else {
                format!("Working on turn {turn}.")
            }
        }
        Attention::Landed => "Landed.".to_owned(),
        Attention::Dropped => "Dropped.".to_owned(),
        Attention::Idle => {
            if unread > 0 {
                format!(
                    "{} unread.",
                    heiko_ui_state::attention::count(unread, "reply")
                )
            } else {
                "Waiting for your next message.".to_owned()
            }
        }
    }
}

/// Maps a [`RunView`] to its ADR 0075 status mark [`State`].
pub(crate) fn run_state(workspace: &HeadlessWorkspace, run: &RunView) -> State {
    let attention = run_attention(run);
    let needs_attention = attention.needs_you() || workspace.unread(run) > 0;
    match project_run_status(&run.status, &attention) {
        RunStatus::Running => State::Working,
        RunStatus::Waiting => State::Asks,
        RunStatus::Failed => State::Failing,
        RunStatus::Done if needs_attention => State::ReadyToLand,
        RunStatus::Done => State::Met,
        RunStatus::Stopped => State::Idle,
    }
}

pub(crate) fn status_display_label(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Running => "Working",
        RunStatus::Waiting => "Waiting",
        RunStatus::Done => "Done",
        RunStatus::Failed => "Failed",
        RunStatus::Stopped => "Stopped",
    }
}

/// Formats an automatic retry delay into a compact human-readable duration.
pub(crate) fn format_retry_delay(delay: Duration) -> String {
    let secs = delay.as_secs();
    if secs >= 60 {
        let mins = secs / 60;
        let rem = secs % 60;
        if rem == 0 {
            format!("{mins}m")
        } else {
            format!("{mins}m {rem}s")
        }
    } else if secs > 0 {
        format!("{secs}s")
    } else {
        format!("{}ms", delay.as_millis())
    }
}

/// Formats the headline for an automatic retry event.
pub(crate) fn format_retry_label(attempt: u32, delay: Duration) -> String {
    format!(
        "Retrying (attempt {attempt}) in {}",
        format_retry_delay(delay)
    )
}

/// Formats a terminal [`StopReason`] into `(headline, detail, is_error)` when it
/// should be surfaced in the transcript or inspector.
pub(crate) fn format_stop_notice(
    stop: &StopReason,
) -> Option<(String, Option<String>, bool)> {
    match stop {
        StopReason::Stop => None,
        StopReason::Error(err) => Some((
            "Run failed".to_owned(),
            (!err.trim().is_empty()).then(|| err.clone()),
            true,
        )),
        StopReason::Limit(LimitKind::Turns) => Some((
            "Turn limit reached".to_owned(),
            Some("Send a follow-up message to continue.".to_owned()),
            false,
        )),
        StopReason::Limit(LimitKind::Tokens) => Some((
            "Token limit reached".to_owned(),
            Some(
                "Start a new run or send a follow-up message to continue."
                    .to_owned(),
            ),
            false,
        )),
        StopReason::Limit(LimitKind::Time) => Some((
            "Time limit reached".to_owned(),
            Some("Send a follow-up message to continue.".to_owned()),
            false,
        )),
        StopReason::Cancelled => Some((
            "Run stopped".to_owned(),
            Some("Send a message to continue.".to_owned()),
            false,
        )),
    }
}

/// Resolves display names for a run's own repository membership against the
/// catalog without falling back to unrelated catalog repositories.
pub(crate) fn resolve_run_repository_names(
    repo_ids: &[heiko_ui_plugin::RepoId],
    catalog_repos: &[heiko_ui_state::catalog::Repo],
) -> Vec<String> {
    repo_ids
        .iter()
        .map(|id| {
            catalog_repos
                .iter()
                .find(|r| r.id == *id)
                .map(|r| r.name.as_str())
                .filter(|name| !name.is_empty())
                .unwrap_or(id.0.as_str())
                .to_owned()
        })
        .collect()
}

pub(crate) fn content_width(s: &RuneShellState, layout: ShellLayout) -> f32 {
    let base = s.screen_width();
    if layout.is_phone() {
        (base - sp(8.0)).max(200.0)
    } else {
        (base - size::SIDEBAR - sp(12.0)).max(320.0)
    }
}

//! Shared formatting and status helpers for Luau shell slices.

use heiko_ui_kit_rune::{
    assets::State,
    theme::{size, sp},
};

use crate::state::{RunStatus, RunSummary, RuneShellState, ShellLayout};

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

/// Maps a [`RunSummary`] to its ADR 0075 status mark [`State`].
pub(crate) fn run_state(run: &RunSummary) -> State {
    match run.status {
        RunStatus::Running => State::Working,
        RunStatus::Waiting => State::Asks,
        RunStatus::Failed => State::Failing,
        RunStatus::Done if run.needs_attention => State::ReadyToLand,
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

pub(crate) fn content_width(s: &RuneShellState, layout: ShellLayout) -> f32 {
    let base = s.screen_width();
    if layout.is_phone() {
        (base - sp(8.0)).max(200.0)
    } else {
        (base - size::SIDEBAR - sp(12.0)).max(320.0)
    }
}

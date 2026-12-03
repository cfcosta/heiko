//! The pieces screens are built from. The shared components and
//! marked-up text come from `heiko-ui-kit`; this module adds the ones that
//! know heiko's own types, and how a run's status reads. The workspace
//! decides where screens go for the window's width.

pub mod chrome;
pub mod components;
pub mod crew;
pub mod ending;
pub mod inspector;
pub mod landing;
pub mod push;
pub mod queue;
pub mod screens;
pub mod stopped;
pub mod stretch;
pub mod transcript;

pub use components::*;
use gpui::{Hsla, SharedString};
use heiko_agent::event::StopReason;
pub use heiko_ui_kit::prose::*;

use crate::{
    theme::Theme,
    view::{RunStatus, RunView},
};

/// A row of the chat's column (`.thread` and `.col`): `content` in
/// from the panel's sides, and on a desktop at most 720 px wide in the
/// middle. The transcript's items, the composer and what plugins put
/// around them all sit in it.
pub fn thread_row(content: impl gpui::IntoElement, compact: bool) -> gpui::Div {
    use gpui::{ParentElement as _, Styled as _, div};

    use crate::theme::{size, sp};
    let row = div().w_full().flex_shrink_0();
    if compact {
        row.px(sp(4.)).child(content)
    } else {
        row.px(sp(6.))
            .child(div().w_full().max_w(size::THREAD).mx_auto().child(content))
    }
}

/// A run's short name, for its tag: its issue's id when it works on
/// one (ADR 0075), else its own id, or the start of a long one.
pub fn run_name(run: &RunView) -> String {
    if let Some(issue) = run.issue.as_deref().filter(|id| !id.is_empty()) {
        return issue.to_owned();
    }
    /// The longest id a tag shows whole.
    const WHOLE: usize = 24;
    /// How much of a longer one it shows.
    const SHORT: usize = 8;
    let id: &str = &run.id.0;
    if id.chars().count() <= WHOLE {
        id.to_owned()
    } else {
        id.chars().take(SHORT).collect()
    }
}

/// The mark a run's status is shown with: working while it plans or
/// runs, failing on an error, the limit it stopped at, and idle while it
/// waits for the person.
pub fn status_mark_state(status: &RunStatus) -> State {
    match status {
        RunStatus::Planning | RunStatus::Running => State::Working,
        RunStatus::Finished(StopReason::Limit(_)) => State::Limit,
        RunStatus::Finished(StopReason::Error(_)) => State::Failing,
        // Waiting for the person, whether it stopped or was stopped.
        RunStatus::Finished(StopReason::Stop | StopReason::Cancelled)
        | RunStatus::Interrupted => State::Idle,
    }
}

/// The color and words a run's status reads as.
pub fn status_look(status: &RunStatus, t: &Theme) -> (Hsla, SharedString) {
    match status {
        RunStatus::Planning => (t.green, "planning".into()),
        RunStatus::Running => (t.green, "running".into()),
        RunStatus::Finished(stop) => stop_look(stop, t),
        RunStatus::Interrupted => (t.muted, "interrupted".into()),
    }
}

pub fn stop_look(stop: &StopReason, t: &Theme) -> (Hsla, SharedString) {
    match stop {
        // A conversation that stopped is not over: it waits for the user.
        StopReason::Stop => (t.muted, "your turn".into()),
        StopReason::Limit(kind) => {
            (t.red, format!("limit · {kind:?}").to_lowercase().into())
        }
        StopReason::Cancelled => (t.muted, "cancelled".into()),
        StopReason::Error(_) => (t.red, "error".into()),
    }
}

/// Opens the file at `path` with the system's application for it, or
/// a folder in the file manager, by its `file://` link, as the platform
/// opens a link.
pub fn open_file(path: &std::path::Path, cx: &mut gpui::App) {
    if let Ok(link) = url::Url::from_file_path(path) {
        cx.open_url(link.as_str());
    }
}

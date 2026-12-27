//! The presentation of one session, derived once from its state.
//! Agent notices and questions belong to the owner's inbox.

use heiko_agent::event::StopReason;
use heiko_ui_data::format::counted;

use crate::view::{RunStatus, RunView};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunDisplay {
    Working { turn: u32 },
    Interrupted,
    Failed,
    Stopped,
    Done,
    Merged,
}

impl RunDisplay {
    pub fn of(run: &RunView) -> Self {
        if run.ending.is_some() {
            return Self::Merged;
        }
        match &run.status {
            RunStatus::Planning | RunStatus::Running => {
                Self::Working { turn: run.turn }
            }
            RunStatus::Interrupted => Self::Interrupted,
            RunStatus::Finished(stop) => match stop {
                StopReason::Error(_) => Self::Failed,
                StopReason::Cancelled | StopReason::Limit(_) => Self::Stopped,
                StopReason::Stop => Self::Done,
            },
        }
    }

    /// The marks the bundled client uses for session rows.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Working { .. } => "working",
            Self::Failed => "failed",
            Self::Stopped | Self::Interrupted => "stopped",
            Self::Done | Self::Merged => "done",
        }
    }

    pub fn summary(self, unread: usize) -> String {
        match self {
            Self::Failed => "Run stopped with an error.".into(),
            Self::Interrupted => "Run was interrupted.".into(),
            Self::Merged => "Merged.".into(),
            Self::Working { turn } if unread > 0 => format!(
                "{} unread while working (turn {turn}).",
                counted(unread, "reply"),
            ),
            Self::Working { turn: 0 } => "Starting…".into(),
            Self::Working { turn } => format!("Working on turn {turn}."),
            Self::Stopped | Self::Done if unread > 0 => {
                format!("{} unread.", counted(unread, "reply"))
            }
            Self::Stopped => "Stopped.".into(),
            Self::Done => "Waiting for your next message.".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use heiko_agent::{event::LimitKind, tool::RunId};

    use super::*;
    use crate::view::Ending;

    #[test]
    fn status_and_publication_determine_the_mark_and_summary() {
        let mut run =
            RunView::new(RunId("chat".into()), "Plan", "coder", "gpt");
        run.turn = 3;
        for (status, word, expected) in [
            (
                RunStatus::Planning,
                "working",
                "1 reply unread while working (turn 3).",
            ),
            (
                RunStatus::Running,
                "working",
                "1 reply unread while working (turn 3).",
            ),
            (
                RunStatus::Finished(StopReason::Stop),
                "done",
                "1 reply unread.",
            ),
            (
                RunStatus::Finished(StopReason::Cancelled),
                "stopped",
                "1 reply unread.",
            ),
            (
                RunStatus::Finished(StopReason::Limit(LimitKind::Turns)),
                "stopped",
                "1 reply unread.",
            ),
            (
                RunStatus::Finished(StopReason::Error("failed".into())),
                "failed",
                "Run stopped with an error.",
            ),
            (RunStatus::Interrupted, "stopped", "Run was interrupted."),
        ] {
            run.status = status;
            let display = RunDisplay::of(&run);
            assert_eq!(display.word(), word);
            assert_eq!(display.summary(1), expected);
            run.ending = Some(Ending::Merged { prs: 1 });
            assert_eq!(RunDisplay::of(&run).summary(1), "Merged.");
            run.ending = None;
        }
    }
}

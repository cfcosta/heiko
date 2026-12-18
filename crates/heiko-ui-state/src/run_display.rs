//! The one state a run is shown in, on every screen: working, asks,
//! ready, flagged, held, failed, stopped, landed, done.
//!
//! [`RunDisplay::of`] is the one place that decides it, from the run's
//! [`Attention`] and, for a run with nothing to say, how it stopped.
//! The host sends [`RunDisplay::word`] to the client and nothing else:
//! the words are a contract with it, so a screen that tells fewer
//! states apart groups them there (`run_group` in the client's
//! `ui-kit.luau`), not here.

use heiko_agent::event::StopReason;

use crate::{
    attention::Attention,
    view::{RunStatus, RunView},
    workspace::headless::run_attention,
};

/// The state a run is shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunDisplay {
    /// Going: planning, or in a turn.
    Working,
    /// Waiting on the person to answer a question.
    Asks,
    /// A finished fork whose changes would land cleanly.
    Ready,
    /// Its landing would conflict, or a turn left conflicts on it.
    Flagged,
    /// Waiting in its main chat's landing queue.
    Held,
    /// It stopped with an error.
    Failed,
    /// It did not finish: cancelled, at a limit, interrupted when heiko
    /// closed, or dropped.
    Stopped,
    /// It landed on its parent and closed.
    Landed,
    /// The model finished, and nothing waits to land.
    Done,
}

impl RunDisplay {
    /// Every state, in the order a list of them reads.
    pub const ALL: [Self; 9] = [
        Self::Working,
        Self::Asks,
        Self::Ready,
        Self::Flagged,
        Self::Held,
        Self::Failed,
        Self::Stopped,
        Self::Landed,
        Self::Done,
    ];

    /// What `run` is shown as.
    pub fn of(run: &RunView) -> Self {
        Self::from_attention(&run_attention(run), &run.status)
    }

    /// What a run with this attention and status is shown as. The
    /// attention decides; the status only tells apart the runs that
    /// have nothing to say ([`Attention::Idle`]).
    pub fn from_attention(attention: &Attention, status: &RunStatus) -> Self {
        match attention {
            Attention::Working { .. } => Self::Working,
            Attention::Asks { .. } => Self::Asks,
            Attention::ReadyToLand { .. } => Self::Ready,
            Attention::WouldConflict { .. }
            | Attention::ConflictsOnMain { .. } => Self::Flagged,
            Attention::Queued(_) => Self::Held,
            Attention::Failed => Self::Failed,
            Attention::Interrupted | Attention::Dropped => Self::Stopped,
            Attention::Landed => Self::Landed,
            Attention::Idle => match status {
                RunStatus::Planning | RunStatus::Running => Self::Working,
                RunStatus::Finished(StopReason::Stop) => Self::Done,
                RunStatus::Finished(StopReason::Error(_)) => Self::Failed,
                RunStatus::Interrupted
                | RunStatus::Finished(
                    StopReason::Cancelled | StopReason::Limit(_),
                ) => Self::Stopped,
            },
        }
    }

    /// The word the client is sent for it. Never rename one: the
    /// client's `ui-kit.luau` reads them.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Asks => "asks",
            Self::Ready => "ready",
            Self::Flagged => "flagged",
            Self::Held => "held",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Landed => "landed",
            Self::Done => "done",
        }
    }

    /// What a person reads for it.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::Asks => "Asks",
            Self::Ready => "Ready to land",
            Self::Flagged => "Flagged",
            Self::Held => "Held",
            Self::Failed => "Failed",
            Self::Stopped => "Stopped",
            Self::Landed => "Landed",
            Self::Done => "Done",
        }
    }
}

#[cfg(test)]
mod tests {
    use heiko_agent::event::LimitKind;

    use super::*;
    use crate::{
        attention::{Facts, Forecast, Queued, Status},
        view::Ending,
    };

    /// The words are the contract with the client: every state has the
    /// word written here, and no two share one. [`RunDisplay::ALL`] is
    /// every state: its length is checked against a match with no
    /// wildcard.
    #[test]
    fn every_state_has_its_own_word() {
        let count = |state| match state {
            RunDisplay::Working
            | RunDisplay::Asks
            | RunDisplay::Ready
            | RunDisplay::Flagged
            | RunDisplay::Held
            | RunDisplay::Failed
            | RunDisplay::Stopped
            | RunDisplay::Landed
            | RunDisplay::Done => 9,
        };
        assert_eq!(RunDisplay::ALL.len(), count(RunDisplay::Done));
        let words: Vec<&str> =
            RunDisplay::ALL.iter().map(|state| state.word()).collect();
        assert_eq!(
            words,
            [
                "working", "asks", "ready", "flagged", "held", "failed",
                "stopped", "landed", "done",
            ]
        );
    }

    #[test]
    fn every_state_has_a_label() {
        let labels: Vec<&str> =
            RunDisplay::ALL.iter().map(|state| state.label()).collect();
        assert_eq!(
            labels,
            [
                "Working",
                "Asks",
                "Ready to land",
                "Flagged",
                "Held",
                "Failed",
                "Stopped",
                "Landed",
                "Done",
            ]
        );
    }

    fn stopped() -> RunStatus {
        RunStatus::Finished(StopReason::Stop)
    }

    /// A run the model finished, with nothing to land, is done: it did
    /// not land. The phone's run list and the inbox drew it as landed.
    #[test]
    fn a_finished_run_that_did_not_land_is_done_not_landed() {
        let display = RunDisplay::from_attention(&Attention::Idle, &stopped());
        assert_eq!(display, RunDisplay::Done);
        assert_eq!(display.word(), "done");
    }

    /// A landed run says so whatever its status was: the sidebar read
    /// the status and drew a run cancelled before it landed as stopped.
    #[test]
    fn a_landed_run_is_landed_whatever_its_status() {
        for status in [
            RunStatus::Running,
            stopped(),
            RunStatus::Finished(StopReason::Cancelled),
            RunStatus::Finished(StopReason::Error("boom".into())),
            RunStatus::Interrupted,
        ] {
            assert_eq!(
                RunDisplay::from_attention(&Attention::Landed, &status),
                RunDisplay::Landed
            );
        }
    }

    /// A dropped run is stopped: its changes were abandoned. The
    /// sidebar read its status and drew one the model had finished as
    /// done.
    #[test]
    fn a_dropped_run_is_stopped_not_done() {
        assert_eq!(
            RunDisplay::from_attention(&Attention::Dropped, &stopped()),
            RunDisplay::Stopped
        );
    }

    /// A chat queued to land is held, and one whose landing would
    /// conflict is flagged: the issues board drew both as asking.
    #[test]
    fn queued_is_held_and_conflicts_are_flagged() {
        let queued = Attention::Queued(Queued {
            position: 1,
            needs_confirmation: false,
        });
        assert_eq!(
            RunDisplay::from_attention(&queued, &stopped()),
            RunDisplay::Held
        );
        let files = vec!["a.rs".to_owned()];
        for attention in [
            Attention::WouldConflict {
                files: files.clone(),
            },
            Attention::ConflictsOnMain { files },
        ] {
            assert_eq!(
                RunDisplay::from_attention(&attention, &stopped()),
                RunDisplay::Flagged
            );
        }
    }

    fn statuses() -> Vec<RunStatus> {
        vec![
            RunStatus::Planning,
            RunStatus::Running,
            stopped(),
            RunStatus::Finished(StopReason::Cancelled),
            RunStatus::Finished(StopReason::Limit(LimitKind::Turns)),
            RunStatus::Finished(StopReason::Error("boom".into())),
            RunStatus::Interrupted,
        ]
    }

    /// What a run is shown as follows from its facts alone, by rules
    /// written here without [`Attention`]: an ending wins, then a live
    /// run works or asks, then conflicts on a main chat, then how it
    /// stopped, then its place in the queue, then what landing would
    /// do.
    #[hegel::test(test_cases = 500)]
    fn the_display_follows_the_facts(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let index = |below: usize| {
            tc.draw(gs::integers::<usize>().max_value(below - 1))
        };
        let statuses = statuses();
        let status = statuses[index(statuses.len())].clone();
        let endings = [
            None,
            Some(Ending::Landed {
                on: heiko_agent::tool::RunId("main".into()),
                changes: 2,
            }),
            Some(Ending::Merged { prs: 1 }),
            Some(Ending::Dropped),
        ];
        let ending = endings[index(endings.len())].clone();
        let asks = tc.draw(gs::booleans()).then(|| "Which one?".to_owned());
        let main_conflicts =
            tc.draw(gs::booleans()).then(|| vec!["m.rs".to_owned()]);
        let queued = tc.draw(gs::booleans()).then(|| Queued {
            position: 1,
            needs_confirmation: tc.draw(gs::booleans()),
        });
        let forecast = tc.draw(gs::booleans()).then(|| Forecast {
            changes: tc.draw(gs::integers::<usize>().max_value(3)),
            conflicts: if tc.draw(gs::booleans()) {
                vec!["c.rs".to_owned()]
            } else {
                Vec::new()
            },
        });
        let facts = Facts {
            status: Status::of(&status),
            turn: 1,
            asks: asks.clone(),
            forecast: forecast.clone(),
            ending: ending.clone(),
            queued,
            main_conflicts: main_conflicts.clone(),
        };
        let attention = Attention::of(&facts);
        let display = RunDisplay::from_attention(&attention, &status);

        let expected = match (&ending, &status) {
            (Some(Ending::Dropped), _) => RunDisplay::Stopped,
            (Some(_), _) => RunDisplay::Landed,
            (None, RunStatus::Planning | RunStatus::Running) => {
                if asks.is_some() {
                    RunDisplay::Asks
                } else {
                    RunDisplay::Working
                }
            }
            (None, _) if main_conflicts.is_some() => RunDisplay::Flagged,
            (None, RunStatus::Interrupted) => RunDisplay::Stopped,
            (None, RunStatus::Finished(StopReason::Error(_))) => {
                RunDisplay::Failed
            }
            (None, RunStatus::Finished(stop)) => match (&queued, &forecast) {
                (Some(_), _) => RunDisplay::Held,
                (None, Some(f)) if !f.conflicts.is_empty() => {
                    RunDisplay::Flagged
                }
                (None, Some(f)) if f.changes > 0 => RunDisplay::Ready,
                _ if *stop == StopReason::Stop => RunDisplay::Done,
                _ => RunDisplay::Stopped,
            },
        };
        assert_eq!(display, expected, "{facts:?} {status:?}");

        // What counts in "N need you" is never shown as going, over or
        // failed.
        if attention.needs_you() {
            assert!(matches!(
                display,
                RunDisplay::Asks
                    | RunDisplay::Ready
                    | RunDisplay::Flagged
                    | RunDisplay::Held
            ));
        }
    }
}

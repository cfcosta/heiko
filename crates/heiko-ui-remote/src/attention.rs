//! Whether a chat needs the person, as its row in the sidebar and on a
//! phone says it (pure types and rules live in [`heiko_ui_state::attention`]).

use heiko_agent::event::StopReason;
use heiko_ui_plugin::points;
pub use heiko_ui_state::attention::*;

use crate::{
    assets::State,
    theme::Tone,
    view::{RunStatus, RunView},
    workspace::Workspace,
};

/// The one icon a run's row shows (ADR 0075, "Marks say state"): at work,
/// asking, ready to land, stopped, or done. `status` decides for a run
/// that waits on nothing, with what a plugin says of it at rest as
/// `goal`: a goal met, or stopped short. Never a word.
pub fn run_state(
    attention: &Attention,
    status: &RunStatus,
    goal: Option<Tone>,
) -> State {
    match attention {
        Attention::Working { .. } => State::Working,
        Attention::Asks { .. }
        | Attention::Queued(Queued {
            needs_confirmation: true,
            ..
        }) => State::Asks,
        Attention::ReadyToLand { .. } | Attention::Queued(_) => {
            State::ReadyToLand
        }
        Attention::WouldConflict { .. }
        | Attention::ConflictsOnMain { .. }
        | Attention::Interrupted
        | Attention::Failed
        | Attention::Dropped => State::Failing,
        Attention::Landed => State::Idle,
        Attention::Idle => rest_state(status, goal),
    }
}

/// The icon of a status alone: a run nothing else is known of, or one
/// that waits on nothing.
pub fn rest_state(status: &RunStatus, goal: Option<Tone>) -> State {
    match status {
        RunStatus::Planning | RunStatus::Running => State::Working,
        RunStatus::Finished(StopReason::Limit(_)) => State::Limit,
        RunStatus::Finished(StopReason::Error(_) | StopReason::Cancelled)
        | RunStatus::Interrupted => State::Failing,
        RunStatus::Finished(StopReason::Stop) => match goal {
            Some(Tone::Good) => State::Met,
            Some(Tone::Danger) => State::Failing,
            _ => State::Idle,
        },
    }
}

impl Workspace {
    /// What `run`'s row says about whether it needs the person.
    pub fn attention(&self, run: &RunView) -> Attention {
        Attention::of(&self.facts(run))
    }

    /// What [`Attention::of`] reads of `run`.
    pub fn facts(&self, run: &RunView) -> Facts {
        let asks = run
            .status
            .is_live()
            .then(|| {
                self.contributions(
                    points::ASKS,
                    &points::AtRun { run: run.info() },
                )
                .into_iter()
                .next()
            })
            .flatten();
        Facts {
            status: Status::of(&run.status),
            turn: run.turn,
            asks,
            forecast: run.landing_forecast(),
            ending: run.ending.clone(),
            queued: self.queued(&run.id).map(|(position, waiting)| Queued {
                position,
                needs_confirmation: waiting.needs_confirmation(),
            }),
            main_conflicts: run
                .main_conflicts
                .as_ref()
                .map(|conflicts| conflicts.files.clone()),
        }
    }

    /// The one icon `run`'s row shows ([`run_state`]).
    pub fn run_state(&self, run: &RunView) -> State {
        let rests = run.ending.is_none() && !run.status.is_live();
        let goal = rests
            .then(|| self.run_rows(run).first().map(|note| note.tone))
            .flatten();
        run_state(&self.attention(run), &run.status, goal)
    }
}

impl Workspace {
    /// `repo`'s runs that land and finished and are still open, newest
    /// first: those the host works out a landing forecast for. A
    /// top-level run lands on trunk and a fork on its parent (ADR 0076);
    /// a sub-agent's work is its caller's, and the run landings on trunk
    /// go on lands nowhere.
    pub fn finished_forks(&self, repo: &str) -> Vec<heiko_agent::tool::RunId> {
        self.runs
            .iter()
            .filter(|run| {
                !matches!(run.origin, crate::view::Origin::SubAgent { .. })
                    && !run.status.is_live()
                    && self.repo_of(run) == repo
                    && !self.is_closed(&run.id)
            })
            .map(|run| run.id.clone())
            .collect()
    }
}

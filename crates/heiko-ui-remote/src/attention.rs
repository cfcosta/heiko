//! Whether a chat needs the person, as its row in the sidebar and on a
//! phone says it: working, asking, conflicts on main, queued to land,
//! ready to land, would conflict, interrupted, landed, dropped.
//!
//! [`Attention::of`] is the one place that decides it, from a run's
//! [`Facts`]. The workspace gathers the facts
//! ([`Workspace::attention`]): the run's status and turn, what a plugin
//! holds it for ([`points::ASKS`]), the landing forecast the host works
//! out in the background ([`RunView::forecast`]), how it ended for good
//! ([`RunView::ending`]), its place in its main chat's landing queue
//! ([`RunView::landing_queue`]), and, for a main chat, the conflicts a
//! turn left on it ([`RunView::main_conflicts`]). All of them travel in a snapshot, so a
//! phone shows the same states.
//!
//! A row shows its state with one icon ([`run_state`]), and what waits
//! on the person is an item of its project's inbox ([`crate::inbox`]).

use heiko_agent::event::StopReason;
use heiko_ui_plugin::points;
use serde::{Deserialize, Serialize};

use crate::{
    assets::State,
    theme::Tone,
    view::{Ending, RunStatus, RunView},
    workspace::Workspace,
};

/// What landing a finished fork on its parent would do, as the host
/// last worked it out, in the background.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forecast {
    /// The changes it would land.
    pub changes: usize,
    /// The files that would conflict.
    pub conflicts: Vec<String>,
}

impl From<&heiko_ui_plugin::vcs::Landing> for Forecast {
    fn from(landing: &heiko_ui_plugin::vcs::Landing) -> Self {
        Self {
            changes: landing.changes.len(),
            conflicts: landing.conflicts.clone(),
        }
    }
}

/// Where a run is, as far as attention goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Status {
    /// Going: planning, or in a turn.
    #[default]
    Live,
    /// It stopped: done, cancelled, or at a limit. It waits for the
    /// person's next message, at their pace.
    Stopped,
    /// It stopped with an error.
    Failed,
    /// It was going when heiko closed.
    Interrupted,
}

impl Status {
    pub fn of(status: &RunStatus) -> Self {
        match status {
            RunStatus::Planning | RunStatus::Running => Self::Live,
            RunStatus::Interrupted => Self::Interrupted,
            RunStatus::Finished(StopReason::Error(_)) => Self::Failed,
            RunStatus::Finished(_) => Self::Stopped,
        }
    }
}

/// What [`Attention::of`] reads of a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub status: Status,
    /// The turn it is in.
    pub turn: u32,
    /// What a plugin holds it for the person to answer
    /// ([`points::ASKS`]).
    pub asks: Option<String>,
    /// What landing it on its parent would do, when the host worked it
    /// out.
    pub forecast: Option<Forecast>,
    /// How it ended for good: landed on its parent, or dropped.
    pub ending: Option<Ending>,
    /// Where it waits in its main chat's landing queue.
    pub queued: Option<Queued>,
    /// A main chat's: the files a turn left in conflict on it, while it
    /// is marked so.
    pub main_conflicts: Option<Vec<String>>,
}

/// A chat's place in its main chat's landing queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Queued {
    /// From 1: the first lands next.
    pub position: usize,
    /// It would conflict in a file the person did not confirm, so it
    /// waits for them ([`crate::queue::Waiting::needs_confirmation`]).
    pub needs_confirmation: bool,
}

/// Whether a run needs the person, and why. Rows never move for it:
/// the sidebar keeps its order, and only the row's icon and line change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attention {
    /// Going, in this turn.
    Working { turn: u32 },
    /// Waiting on the person to answer this.
    Asks { question: String },
    /// A finished fork whose changes would land cleanly.
    ReadyToLand { changes: usize },
    /// A finished fork whose landing would conflict in these files.
    WouldConflict { files: Vec<String> },
    /// A main chat a turn left conflicts on, in these files: nothing
    /// lands on it and no chat forks it until they are resolved.
    ConflictsOnMain { files: Vec<String> },
    /// Waiting in its main chat's landing queue.
    Queued(Queued),
    /// It was going when heiko closed.
    Interrupted,
    /// It stopped with an error.
    Failed,
    /// It landed on its parent and closed.
    Landed,
    /// It was dropped: its changes abandoned, and it closed.
    Dropped,
    /// Nothing: it waits for the person's next message, at their pace.
    Idle,
}

impl Attention {
    /// The one place a run's attention is decided. In order:
    ///
    /// 1. A run that landed or was dropped says so, whatever else it
    ///    says: it takes no more messages.
    /// 2. A live run asks, when a plugin holds it for an answer, and
    ///    otherwise works.
    /// 3. A main chat a turn left conflicts on says so.
    /// 4. A run heiko's closing interrupted, or that failed, says so: its
    ///    work did not finish, so what landing it would do is beside the
    ///    point.
    /// 5. A chat queued to land says where it waits.
    /// 6. A stopped fork says what landing it would do: conflict, or
    ///    land its changes. With nothing to land it is idle.
    pub fn of(facts: &Facts) -> Self {
        match facts.ending {
            Some(Ending::Landed { .. }) => return Self::Landed,
            Some(Ending::Dropped) => return Self::Dropped,
            None => {}
        }
        if facts.status == Status::Live {
            return match &facts.asks {
                Some(question) => Self::Asks {
                    question: question.clone(),
                },
                None => Self::Working { turn: facts.turn },
            };
        }
        if let Some(files) = &facts.main_conflicts {
            return Self::ConflictsOnMain {
                files: files.clone(),
            };
        }
        match facts.status {
            Status::Interrupted => return Self::Interrupted,
            Status::Failed => return Self::Failed,
            Status::Live | Status::Stopped => {}
        }
        if let Some(queued) = facts.queued {
            return Self::Queued(queued);
        }
        match &facts.forecast {
            Some(forecast) if !forecast.conflicts.is_empty() => {
                Self::WouldConflict {
                    files: forecast.conflicts.clone(),
                }
            }
            Some(forecast) if forecast.changes > 0 => Self::ReadyToLand {
                changes: forecast.changes,
            },
            _ => Self::Idle,
        }
    }

    /// Whether the repository's "N need you" counts it: it asks, would
    /// conflict, is ready to land, waits in the queue for the person to
    /// confirm its conflicts, or is a main chat with conflicts on it.
    pub fn needs_you(&self) -> bool {
        matches!(
            self,
            Self::Asks { .. }
                | Self::WouldConflict { .. }
                | Self::ReadyToLand { .. }
                | Self::ConflictsOnMain { .. }
                | Self::Queued(Queued {
                    needs_confirmation: true,
                    ..
                })
        )
    }

    /// One word for it, as a list shows it: `running`, `to land`. Empty
    /// for a run that waits on nothing.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Working { .. } => "running",
            Self::Asks { .. } => "asks you",
            Self::ReadyToLand { .. } => "to land",
            Self::WouldConflict { .. } | Self::ConflictsOnMain { .. } => {
                "conflicts"
            }
            Self::Queued(_) => "queued",
            Self::Interrupted => "interrupted",
            Self::Failed => "failed",
            Self::Landed => "landed",
            Self::Dropped => "dropped",
            Self::Idle => "",
        }
    }
}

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

/// The day a run started on, as a heading: Today, Yesterday, Sep 26.
pub fn day(started: &str) -> String {
    let mut words = started.split_whitespace();
    match words.next() {
        Some("today") => "Today".into(),
        Some("yesterday") => "Yesterday".into(),
        Some(month) => match words.next() {
            Some(date) => format!("{month} {date}"),
            None => month.to_owned(),
        },
        None => "Earlier".into(),
    }
}

/// A key that orders runs by when they started, from what the run
/// list shows: `today 14:02`, `yesterday 22:10`, `Sep 26 19:02`.
pub fn when(started: &str) -> (u8, u8, u8, String) {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct",
        "Nov", "Dec",
    ];
    let words: Vec<&str> = started.split_whitespace().collect();
    let clock = words.last().copied().unwrap_or_default().to_owned();
    match words.first().copied() {
        Some("today") => (2, 0, 0, clock),
        Some("yesterday") => (1, 0, 0, clock),
        Some(month) => {
            let month = MONTHS.iter().position(|m| *m == month).unwrap_or(0);
            let date = words.get(1).and_then(|d| d.parse().ok()).unwrap_or(0);
            (0, month as u8 + 1, date, clock)
        }
        None => (0, 0, 0, clock),
    }
}

/// When in its day a run started: `14:02`.
pub fn time(started: &str) -> String {
    started
        .split_whitespace()
        .last()
        .unwrap_or_default()
        .to_owned()
}

/// `1 change`, `2 changes`.
pub fn count(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

impl Workspace {
    /// What `run`'s row says about whether it needs the person.
    pub fn attention(&self, run: &RunView) -> Attention {
        Attention::of(&self.facts(run))
    }

    /// What [`Attention::of`] reads of `run`.
    pub fn facts(&self, run: &RunView) -> Facts {
        // Its own ask to work in another repository first (ADR 0075),
        // then what a plugin holds it for.
        let asks = run
            .status
            .is_live()
            .then(|| {
                run.repo_ask.as_ref().map(|ask| ask.reason.clone()).or_else(
                    || {
                        self.contributions(
                            points::ASKS,
                            &points::AtRun { run: run.info() },
                        )
                        .into_iter()
                        .next()
                    },
                )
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
    /// `repo`'s forks that finished and are still open, newest first:
    /// those the host works out a landing forecast for.
    pub fn finished_forks(&self, repo: &str) -> Vec<heiko_agent::tool::RunId> {
        self.runs
            .iter()
            .filter(|run| {
                matches!(run.origin, crate::view::Origin::Fork { .. })
                    && !run.status.is_live()
                    && self.repo_of(run) == repo
                    && !self.is_closed(&run.id)
            })
            .map(|run| run.id.clone())
            .collect()
    }
}

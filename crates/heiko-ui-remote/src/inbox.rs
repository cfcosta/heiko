//! A project's inbox (ADR 0075): what waits on the person, and what
//! they answered.
//!
//! **Waiting** is worked out, never kept: from the project's runs
//! ([`Attention`]), its repositories' changes the forge lacks, the book
//! of its issues ([`points::ISSUES`]) and what plugins put there
//! ([`points::INBOX`]). All of that travels to a phone, so a phone
//! works out the same list.
//!
//! A run is in the inbox at most once, as the one thing it waits for.
//! [`Rank`] is the order that decides it: its question first, then what
//! a plugin holds it for, then that it stopped, then that it is ready
//! to land, then the move it proposed for its issue. A run at work that
//! needs nothing is not there.
//!
//! **Done** is kept: each answer is a value of the interface's state
//! ([`heiko_ui_plugin::UiState`], ADR 0045) under [`STATE`], so the
//! computer saves it and every phone shows it. The device the person
//! answered on writes it once the item has left Waiting.

use std::collections::HashSet;

use gpui::Context;
use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_plugin::{
    ProjectId,
    points::{self, AtProject, InboxAction, InboxItem, InboxMark},
    tree::State as Shown,
};
use serde::{Deserialize, Serialize};

use crate::{
    assets::{Icon, State},
    attention::{self, Attention, Queued},
    route::Route,
    theme::Tone,
    view::{Origin, RunStatus, RunView},
    workspace::{Workspace, WorkspaceEvent},
};

/// Where the inbox keeps what it must: under this name in the
/// interface's state, as a plugin's keys are under its own.
pub const STATE: &str = "heiko-inbox";

/// How many answers Done keeps for a project: the newest.
pub const DONE_KEPT: usize = 50;

/// How many of a run's last items that draw something its item shows
/// beside the list, under the run's first message.
pub const TAIL: usize = 4;

/// How many a phone shows: the one it waits on (`phone-ask`).
pub const PHONE_TAIL: usize = 1;

/// What a run's one item is, in the order that decides it: a run with
/// several things to wait for shows the first.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Rank {
    /// It asks: a question, to work in another repository, or to
    /// confirm the conflicts it would land with.
    Ask,
    /// A plugin holds it for the person: a rule holds its final answer.
    Held,
    /// It stopped: cancelled, failed, at a limit, its goal not met, cut
    /// off, or with conflicts.
    Stopped,
    /// It is ready to land.
    Land,
    /// It proposed a move of its issue.
    Move,
}

/// What an item is drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    State(State),
    Icon(Icon),
}

impl Mark {
    /// Its name in what Done keeps.
    fn name(self) -> String {
        match self {
            Self::Icon(icon) => icon.name().to_owned(),
            Self::State(state) => format!(
                "state:{}",
                match state {
                    State::Working => "working",
                    State::Asks => "asks",
                    State::Failing => "failing",
                    State::Met => "met",
                    State::Limit => "limit",
                    State::Cap => "cap",
                    State::Idle => "idle",
                    State::ReadyToLand => "ready",
                    State::Flagged => "flagged",
                    State::Held => "held",
                    State::Goal => "goal",
                }
            ),
        }
    }

    fn named(name: &str) -> Self {
        match name.strip_prefix("state:") {
            Some(state) => Self::State(match state {
                "working" => State::Working,
                "asks" => State::Asks,
                "failing" => State::Failing,
                "met" => State::Met,
                "limit" => State::Limit,
                "cap" => State::Cap,
                "ready" => State::ReadyToLand,
                "flagged" => State::Flagged,
                "held" => State::Held,
                "goal" => State::Goal,
                _ => State::Idle,
            }),
            None => Self::Icon(Icon::named(name).unwrap_or(Icon::Note)),
        }
    }
}

impl From<InboxMark> for Mark {
    fn from(mark: InboxMark) -> Self {
        match mark {
            InboxMark::Icon(icon) => Self::Icon(icon),
            InboxMark::Status(state) => Self::State(match state {
                Shown::Working => State::Working,
                Shown::Ask => State::Asks,
                Shown::Stopped => State::Failing,
                Shown::Met => State::Met,
                Shown::Held => State::Held,
                Shown::Done | Shown::Idle => State::Idle,
                Shown::Ready => State::ReadyToLand,
                Shown::Flagged => State::Flagged,
                Shown::Goal => State::Goal,
            }),
        }
    }
}

/// What an item is about: what is drawn beside the list for it.
#[derive(Debug, Clone, PartialEq)]
pub enum About {
    /// A run that waits: the end of its chat, with the card it ends on.
    Run(RunId),
    /// A move of an issue a run proposed, by the move's id, from the
    /// plugin that keeps the issues.
    Move { plugin: String, id: String },
    /// The issues that are ready to pick up.
    Issues,
    /// A plugin's item.
    Plugin {
        plugin: String,
        item: Box<InboxItem>,
    },
    /// What a plugin's thing left for the person ([`points::WAITING`]):
    /// an agent's word.
    Left {
        /// The run opening it shows.
        run: Option<RunId>,
        /// The agent, by name, when it has no run to open.
        agent: String,
        body: String,
    },
}

/// One thing that waits on the person.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Its own among its project's, the same while it waits.
    pub id: String,
    pub mark: Mark,
    pub title: String,
    pub line: String,
    /// When, as a time of day; empty when there is none to say.
    pub time: String,
    /// The run it is the one item of, and what it is of that run's.
    pub run: Option<(RunId, Rank)>,
    /// The id of the issue it is about.
    pub issue: Option<String>,
    pub about: About,
}

/// An answer Done keeps: the item, and how the person answered it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    /// The id the item waited under.
    pub id: String,
    /// What it was drawn with, by name.
    pub mark: String,
    pub title: String,
    /// How it was answered: `You allowed heiko-plugins`.
    pub line: String,
    #[serde(default)]
    pub run: Option<RunId>,
    #[serde(default)]
    pub issue: Option<String>,
    /// When, in seconds since the epoch.
    #[serde(default)]
    pub at: i64,
}

impl Done {
    pub fn mark(&self) -> Mark {
        Mark::named(&self.mark)
    }

    fn of(item: &Item, line: String, at: i64) -> Self {
        Self {
            id: item.id.clone(),
            mark: item.mark.name(),
            title: item.title.clone(),
            line,
            run: item.run.as_ref().map(|(run, _)| run.clone()),
            issue: item.issue.clone(),
            at,
        }
    }
}

/// How the person answered an item, until it leaves Waiting: what Done
/// will say of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// In these words.
    Said(String),
    /// By landing it: Done names where, once it landed.
    Landed,
}

/// What a run waits for, if anything: its place in [`Rank`]'s order
/// from its attention alone. `rests` is what a run that waits on
/// nothing else rests in: its status, and a plugin's tone for it (a
/// goal stopped short is [`Tone::Danger`]). A sub-agent is its main
/// chat's to mind unless it asks.
pub fn waits(
    attention: &Attention,
    status: &RunStatus,
    goal: Option<Tone>,
    sub_agent: bool,
) -> Option<Rank> {
    let rank = match attention {
        Attention::Asks { .. }
        | Attention::Queued(Queued {
            needs_confirmation: true,
            ..
        }) => Rank::Ask,
        Attention::ConflictsOnMain { .. }
        | Attention::WouldConflict { .. }
        | Attention::Interrupted
        | Attention::Failed => Rank::Stopped,
        Attention::ReadyToLand { .. } => Rank::Land,
        Attention::Working { .. }
        | Attention::Queued(_)
        | Attention::Landed
        | Attention::Dropped => return None,
        Attention::Idle => match status {
            RunStatus::Finished(
                StopReason::Limit(_) | StopReason::Cancelled,
            ) => Rank::Stopped,
            RunStatus::Finished(StopReason::Stop)
                if goal == Some(Tone::Danger) =>
            {
                Rank::Stopped
            }
            _ => return None,
        },
    };
    (!sub_agent || rank == Rank::Ask).then_some(rank)
}

/// `items` with each run at most once: of a run's items the one first
/// in [`Rank`]'s order stays, where the first of them stood. Items of no
/// run all stay.
pub fn one_per_run(items: Vec<Item>) -> Vec<Item> {
    let mut best: std::collections::HashMap<RunId, (Rank, usize)> =
        std::collections::HashMap::new();
    for (at, item) in items.iter().enumerate() {
        if let Some((run, rank)) = &item.run {
            let kept = best.entry(run.clone()).or_insert((*rank, at));
            if *rank < kept.0 {
                *kept = (*rank, at);
            }
        }
    }
    items
        .into_iter()
        .enumerate()
        .filter(|(at, item)| match &item.run {
            Some((run, _)) => best.get(run).is_some_and(|kept| kept.1 == *at),
            None => true,
        })
        .map(|(_, item)| item)
        .collect()
}

/// The key Done keeps an answer of `project` under: its keys sort by
/// when they were written.
fn done_key(project: &ProjectId, stamp: u64, id: &str) -> String {
    format!("done/{project}/{stamp:020}/{id}")
}

/// The key that says the person left the item `id` of `project` as it
/// is: it waits no more, though nothing about it changed.
fn left_key(project: &ProjectId, id: &str) -> String {
    format!("left/{project}/{id}")
}

/// `A`, `A and B`, `A, B and C`.
pub fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

impl Workspace {
    /// What waits on the person in `project`, in the inbox's order:
    /// the runs that ask, those that stopped, those ready to land, the
    /// moves proposed for issues, each repository's changes the forge
    /// lacks, the issues ready to pick up, then plugins' items and what
    /// their things left. Each run is there at most once
    /// ([`one_per_run`]).
    pub fn waiting_in(&self, project: &ProjectId) -> Vec<Item> {
        if let Some(frame) = self.inbox_frame.borrow().as_ref()
            && let Some(waiting) = frame.get(project)
        {
            return waiting.clone();
        }
        let waiting = self.work_out_waiting(project);
        if let Some(frame) = self.inbox_frame.borrow_mut().as_mut() {
            frame.insert(project.clone(), waiting.clone());
        }
        waiting
    }

    fn work_out_waiting(&self, project: &ProjectId) -> Vec<Item> {
        // A project the person removed has no inbox: History names its
        // runs, and nothing of it waits.
        if self
            .catalog
            .project(project)
            .is_some_and(|project| project.hidden)
        {
            return Vec::new();
        }
        let left = self.left_in(project);
        let mut runs: Vec<(Rank, &RunView, Item)> = self
            .runs_of(project)
            .filter(|run| {
                !self.is_closed(&run.id)
                    && run.ending.is_none()
                    && !self.in_removed_repo(run)
            })
            .filter_map(|run| {
                let item = self.run_item(run)?;
                Some((item.run.as_ref()?.1, run, item))
            })
            .collect();
        // By what they wait for, the newest first.
        runs.sort_by(|(a_rank, a, _), (b_rank, b, _)| {
            a_rank.cmp(b_rank).then_with(|| {
                attention::when(&b.started).cmp(&attention::when(&a.started))
            })
        });
        let mut items: Vec<Item> =
            runs.into_iter().map(|(_, _, item)| item).collect();
        let book = self.issue_book_of(project);
        if let Some((plugin, book)) = &book {
            for proposed in &book.moves {
                let Some(head) = book
                    .issue(&proposed.issue)
                    .filter(|head| head.column != proposed.to)
                else {
                    continue;
                };
                // A move of a run that is not this project's, or not
                // here, is the issue's alone.
                let run = proposed.run.clone().filter(|run| {
                    self.run(run)
                        .is_some_and(|view| self.project_of(view) == project)
                });
                // Whose it is: the run that proposed it, else the issue.
                let title = run
                    .as_ref()
                    .and_then(|run| self.run(run))
                    .map_or_else(|| head.id.clone(), |run| run.title.clone());
                items.push(Item {
                    id: format!("move:{}", proposed.id),
                    mark: Mark::Icon(Icon::Runs),
                    title,
                    line: if proposed.line.is_empty() {
                        proposed.title.clone()
                    } else {
                        proposed.line.clone()
                    },
                    time: String::new(),
                    run: run.map(|run| (run, Rank::Move)),
                    issue: Some(head.id.clone()),
                    about: About::Move {
                        plugin: (*plugin).to_owned(),
                        id: proposed.id.clone(),
                    },
                });
            }
        }
        if let Some((_, book)) = &book {
            let ready = ready_issues(book).len();
            if ready > 0 {
                items.push(Item {
                    id: "issues".to_owned(),
                    mark: Mark::Icon(Icon::Runs),
                    title: "Issues".to_owned(),
                    line: format!(
                        "{ready} {} ready to pick up",
                        if ready == 1 { "is" } else { "are" }
                    ),
                    time: String::new(),
                    run: None,
                    issue: None,
                    about: About::Issues,
                });
            }
        }
        let at = AtProject {
            project: project.clone(),
        };
        for (plugin, item) in self.contributions_by(points::INBOX, &at) {
            // A plugin's item of a run is the run's while the run is
            // this project's and still listed.
            let run = item.run.clone().filter(|run| {
                self.run(run).is_some_and(|view| {
                    self.project_of(view) == project
                        && !self.is_closed(run)
                        && view.ending.is_none()
                })
            });
            items.push(Item {
                id: format!("plugin:{plugin}:{}", item.id),
                mark: item.mark.into(),
                title: item.title.clone(),
                line: item.line.clone(),
                time: item
                    .at
                    .map(|at| self.time_of_day(at))
                    .unwrap_or_default(),
                run: run.map(|run| (run, Rank::Held)),
                issue: item.issue.clone(),
                about: About::Plugin {
                    plugin: plugin.to_owned(),
                    item: Box::new(item),
                },
            });
        }
        items.extend(self.left_for(project));
        items.retain(|item| !left.contains(&item.id));
        one_per_run(items)
    }

    /// What plugins' things left for the person
    /// ([`points::WAITING`]), an agent's words: they are no project's,
    /// so every project the person lists has them, and the agent's own
    /// project has its own.
    fn left_for(&self, project: &ProjectId) -> Vec<Item> {
        let own = self
            .catalog
            .project(project)
            .and_then(|project| project.repos.first())
            .and_then(|home| self.catalog.repo_by_id(home))
            .filter(|home| home.kind.is_some())
            .map(|home| home.name.clone());
        if own.is_none() && !self.catalog.is_listed_project(project) {
            return Vec::new();
        }
        let mut items = Vec::new();
        for (plugin, waiting) in self.waiting() {
            for group in waiting.groups {
                if own.as_ref().is_some_and(|own| own != &group.name) {
                    continue;
                }
                for item in group.items {
                    items.push(Item {
                        id: format!("left:{plugin}:{}:{}", group.name, item.id),
                        mark: Mark::Icon(Icon::Note),
                        title: group.name.clone(),
                        line: if item.title.is_empty() {
                            item.body.clone()
                        } else {
                            item.title.clone()
                        },
                        time: String::new(),
                        run: None,
                        issue: None,
                        about: About::Left {
                            run: group.run.clone(),
                            agent: group.name.clone(),
                            body: item.body,
                        },
                    });
                }
            }
        }
        items
    }

    /// `run`'s own item, if it waits for the person: what it asks, how
    /// it stopped, that it is ready to land, or that its open pull
    /// request set needs attention or is ready to merge (ADR 0077).
    fn run_item(&self, run: &RunView) -> Option<Item> {
        let attention = self.attention(run);
        let note = self.run_rows(run).into_iter().next();
        let rests = !run.status.is_live();
        let sub_agent = matches!(run.origin, Origin::SubAgent { .. });
        let rank = waits(
            &attention,
            &run.status,
            note.as_ref().filter(|_| rests).map(|note| note.tone),
            sub_agent,
        );
        let Some(rank) = rank.filter(|rank| {
            !(*rank == Rank::Land
                && matches!(run.origin, Origin::Root)
                && (self.catalog.pull_requests
                    || self.pull_requests.contains_key(&run.id)))
        }) else {
            return self.pr_run_item(run);
        };
        // Conflicts the person said they will resolve themselves wait
        // on nobody.
        if matches!(attention, Attention::ConflictsOnMain { .. })
            && run
                .main_conflicts
                .as_ref()
                .is_some_and(|left| left.dismissed)
        {
            return None;
        }
        // A plugin's own words for the item, for a run at rest.
        let said = note
            .as_ref()
            .filter(|_| rests)
            .and_then(|note| note.waits.as_ref())
            .map(|waits| waits.line.clone())
            .filter(|line| !line.is_empty());
        let first = |text: &str| text.lines().next().unwrap_or("").to_owned();
        let (state, line) = match &attention {
            Attention::Asks { question } => (State::Asks, first(question)),
            Attention::Queued(_) => (
                State::Asks,
                "Queued to land, with conflicts to confirm".to_owned(),
            ),
            Attention::ConflictsOnMain { files } => (
                State::Failing,
                format!(
                    "Conflicts in {}",
                    attention::count(files.len(), "file")
                ),
            ),
            Attention::WouldConflict { files } => (
                State::Failing,
                format!(
                    "Would conflict in {}",
                    attention::count(files.len(), "file")
                ),
            ),
            Attention::Interrupted => (
                State::Failing,
                format!("heiko closed during turn {}", run.turn),
            ),
            Attention::Failed => (
                State::Failing,
                match &run.status {
                    RunStatus::Finished(StopReason::Error(error))
                        if !error.trim().is_empty() =>
                    {
                        first(error)
                    }
                    _ => "The run failed".to_owned(),
                },
            ),
            // A plugin's words for it, else what its newest call that
            // has something to say of the run says (a test run's
            // counts), else how much would land.
            Attention::ReadyToLand { changes } => (
                State::ReadyToLand,
                said.or_else(|| self.last_stat(run)).unwrap_or_else(|| {
                    format!(
                        "{} ready to land",
                        attention::count(*changes, "change")
                    )
                }),
            ),
            _ => (
                State::Failing,
                said.unwrap_or_else(|| stopped_line(&run.status)),
            ),
        };
        let id = match rank {
            Rank::Ask => format!("ask:{}", run.id),
            Rank::Stopped => format!("stopped:{}:{}", run.id, run.turn),
            _ => format!("land:{}", run.id),
        };
        // A run at work and one of today say no time: they are the
        // news.
        let (day, ..) = attention::when(&run.started);
        Some(Item {
            id,
            mark: Mark::State(state),
            title: run.title.clone(),
            line,
            time: if day == 2 || run.status.is_live() {
                String::new()
            } else {
                attention::time(&run.started)
            },
            run: Some((run.id.clone(), rank)),
            issue: run.issue.clone(),
            about: About::Run(run.id.clone()),
        })
    }

    /// Inbox item for a resting top-level run's pull request lifecycle:
    /// (1) an open PR set with failing CI, requested changes, or merge
    ///     conflicts (`pr-attention:{run}:{turn}`),
    /// (2) an open PR set ready to merge (`pr-merge:{run}`), or
    /// (3) a finished `Origin::Root` run with changes ready to open a
    ///     pull request (`pr-open:{run}`).
    fn pr_run_item(&self, run: &RunView) -> Option<Item> {
        if run.status.is_live()
            || run.ending.is_some()
            || matches!(run.origin, Origin::SubAgent { .. })
        {
            return None;
        }
        let (day, ..) = attention::when(&run.started);
        let time = if day == 2 {
            String::new()
        } else {
            attention::time(&run.started)
        };
        if let Some(pr) = self.pull_request(&run.id)
            && pr.has_live_prs()
        {
            if let Some(why) = pr.needs_attention() {
                return Some(Item {
                    id: format!("pr-attention:{}:{}", run.id, run.turn),
                    mark: Mark::State(State::Failing),
                    title: run.title.clone(),
                    line: why,
                    time,
                    run: Some((run.id.clone(), Rank::Stopped)),
                    issue: run.issue.clone(),
                    about: About::Run(run.id.clone()),
                });
            }
            if pr.ready_to_merge() {
                let total = pr.total_prs();
                let line = if total > 1 {
                    format!("{total} pull requests ready to merge")
                } else {
                    "Pull request ready to merge".to_owned()
                };
                return Some(Item {
                    id: format!("pr-merge:{}", run.id),
                    mark: Mark::State(State::ReadyToLand),
                    title: run.title.clone(),
                    line,
                    time,
                    run: Some((run.id.clone(), Rank::Land)),
                    issue: run.issue.clone(),
                    about: About::Run(run.id.clone()),
                });
            }
            return None;
        }
        if self.catalog.pull_requests
            && matches!(run.origin, Origin::Root)
            && run.status == RunStatus::Finished(StopReason::Stop)
            && self.pull_request(&run.id).is_none()
            && (self.lines_changed(run).is_some()
                || run.landing_forecast().is_some_and(|f| f.changes > 0))
        {
            return Some(Item {
                id: format!("pr-open:{}", run.id),
                mark: Mark::State(State::ReadyToLand),
                title: run.title.clone(),
                line: "Ready to open a pull request".to_owned(),
                time,
                run: Some((run.id.clone(), Rank::Land)),
                issue: run.issue.clone(),
                about: About::Run(run.id.clone()),
            });
        }
        None
    }

    /// What `run`'s newest call with something to say of the run says
    /// ([`points::CARD_STAT`]): `52 of 52 tests passed`.
    fn last_stat(&self, run: &RunView) -> Option<String> {
        run.items.iter().rev().find_map(|item| match item {
            crate::view::Item::Tool(card) => {
                let stat =
                    crate::ui::screens::compare::card_stat(self, run, card)?;
                Some(format!("{} {}", stat.state, stat.name))
            }
            _ => None,
        })
    }

    /// A time in seconds since the epoch, as a time of day: `14:02`.
    fn time_of_day(&self, at: i64) -> String {
        let secs = at.rem_euclid(86_400);
        format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60)
    }

    /// The ids of `project`'s items the person left as they are.
    fn left_in(&self, project: &ProjectId) -> HashSet<String> {
        let prefix = left_key(project, "");
        self.ui_state
            .of(STATE)
            .keys()
            .filter_map(|key| key.strip_prefix(&prefix))
            .map(str::to_owned)
            .collect()
    }

    /// What the person answered in `project`, the newest first.
    pub fn done_in(&self, project: &ProjectId) -> Vec<Done> {
        let prefix = format!("done/{project}/");
        let mut done: Vec<(&String, Done)> = self
            .ui_state
            .of(STATE)
            .iter()
            .filter(|(key, _)| key.starts_with(&prefix))
            .filter_map(|(key, value)| {
                Some((key, serde_json::from_value(value.clone()).ok()?))
            })
            .collect();
        done.sort_by(|(a, _), (b, _)| b.cmp(a));
        done.into_iter().map(|(_, done)| done).collect()
    }

    /// How many things wait on the person in `project`: what the
    /// switcher says beside it.
    pub fn waiting_count(&self, project: &ProjectId) -> usize {
        self.waiting_in(project).len()
    }

    /// How many things wait on the person in the open project: what
    /// the sidebar's Inbox counts.
    pub fn inbox_count(&self) -> usize {
        self.open_project()
            .map_or(0, |project| self.waiting_count(&project))
    }

    /// How many things wait on the person in every project they list,
    /// and in each agent's.
    pub fn waiting_everywhere(&self) -> usize {
        self.catalog
            .projects
            .iter()
            .filter(|project| !project.hidden)
            .map(|project| self.waiting_count(&project.id))
            .sum()
    }

    /// The open project's inbox: what waits in it.
    pub fn inbox_waiting(&self) -> Vec<Item> {
        self.open_project()
            .map(|project| self.waiting_in(&project))
            .unwrap_or_default()
    }

    /// The open project's inbox: what was answered in it.
    pub fn inbox_done(&self) -> Vec<Done> {
        self.open_project()
            .map(|project| self.done_in(&project))
            .unwrap_or_default()
    }

    /// The ids of the rows of the inbox's tab on screen, in order.
    pub fn inbox_rows(&self) -> Vec<String> {
        match &self.route {
            Route::Inbox { done: true, .. } => {
                self.inbox_done().into_iter().map(|done| done.id).collect()
            }
            _ => self
                .inbox_waiting()
                .into_iter()
                .map(|item| item.id)
                .collect(),
        }
    }

    /// The row of the inbox that is selected, from 0: the one the
    /// screen names while it is there; else the one that took its
    /// place, the first for a list not looked at yet. None for an empty
    /// tab, away from the inbox, and on a phone's list, which selects
    /// nothing until a row is opened.
    pub fn inbox_selected(&self) -> Option<usize> {
        let Route::Inbox { item, .. } = &self.route else {
            return None;
        };
        if item.is_none() && self.compact() {
            return None;
        }
        let rows = self.inbox_rows();
        let last = rows.len().checked_sub(1)?;
        Some(
            item.as_ref()
                .and_then(|id| rows.iter().position(|row| row == id))
                .unwrap_or_else(|| self.inbox_at.get().min(last)),
        )
    }

    /// The waiting item that is selected.
    pub fn inbox_item(&self) -> Option<Item> {
        if matches!(self.route, Route::Inbox { done: true, .. }) {
            return None;
        }
        self.inbox_waiting().into_iter().nth(self.inbox_selected()?)
    }

    /// The answered item that is selected.
    pub fn inbox_done_item(&self) -> Option<Done> {
        if !matches!(self.route, Route::Inbox { done: true, .. }) {
            return None;
        }
        self.inbox_done().into_iter().nth(self.inbox_selected()?)
    }

    /// The run the selected item is about: what the inbox shows the
    /// chat of, and what its composer writes to.
    pub fn inbox_run(&self) -> Option<RunId> {
        let run = match &self.route {
            Route::Inbox { done: true, .. } => self.inbox_done_item()?.run?,
            Route::Inbox { .. } => match self.inbox_item()?.about {
                About::Run(run) => run,
                _ => return None,
            },
            _ => return None,
        };
        self.run(&run).map(|run| run.id.clone())
    }

    /// Opens the inbox on its Waiting tab, or its Done one.
    pub fn open_inbox(&mut self, done: bool, cx: &mut Context<Self>) {
        self.inbox_at.set(0);
        self.navigate(Route::Inbox { done, item: None }, cx);
    }

    /// Whether the way back from the screen leads to the inbox: a
    /// run or an issue opened from one of its items.
    pub fn came_from_inbox(&self) -> bool {
        matches!(self.back_stack.last(), Some(Route::Inbox { .. }))
    }

    /// Shows the inbox's other tab, in place.
    pub fn show_inbox_tab(&mut self, done: bool, cx: &mut Context<Self>) {
        if matches!(self.route, Route::Inbox { done: on, .. } if on == done) {
            return;
        }
        self.inbox_at.set(0);
        self.route = Route::Inbox { done, item: None };
        self.entered(cx);
    }

    /// Selects the inbox's row `row`, in place: the way back still
    /// leads to where the inbox was opened from. A phone opens it: its
    /// list is a screen of its own to come back to.
    pub fn select_inbox(&mut self, row: usize, cx: &mut Context<Self>) {
        let Route::Inbox { done, .. } = self.route else {
            return;
        };
        let Some(id) = self.inbox_rows().into_iter().nth(row) else {
            return;
        };
        self.inbox_at.set(row);
        let route = Route::Inbox {
            done,
            item: Some(id),
        };
        if self.compact() {
            self.navigate(route, cx);
        } else {
            self.route = route;
            self.entered(cx);
        }
    }

    /// Moves the inbox's selection `by` rows, staying within them.
    pub fn move_inbox(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
        if !matches!(self.route, Route::Inbox { .. }) || self.compact() {
            return false;
        }
        let rows = self.inbox_rows().len();
        let Some(at) = self.inbox_selected() else {
            return false;
        };
        let to = at.saturating_add_signed(by).min(rows.saturating_sub(1));
        if to != at {
            self.select_inbox(to, cx);
        }
        true
    }

    /// Keeps the selection on a row that is there: once the selected
    /// item left its tab, the screen names the one that took its place.
    pub(crate) fn settle_inbox_route(&mut self) {
        let Route::Inbox {
            done,
            item: Some(id),
        } = &self.route
        else {
            return;
        };
        let rows = self.inbox_rows();
        if let Some(at) = rows.iter().position(|row| row == id) {
            self.inbox_at.set(at);
            return;
        }
        let done = *done;
        // A phone goes back to its list.
        let item = if self.compact() {
            None
        } else {
            self.inbox_selected().and_then(|at| rows.get(at).cloned())
        };
        self.route = Route::Inbox { done, item };
        if self.compact() {
            self.back_stack
                .retain(|route| !matches!(route, Route::Inbox { .. }));
        }
    }

    /// Enter on the selected item: opens what it is about in full, its
    /// run's issue on that run's tab, its issue, or its page. The way
    /// back returns to the same row.
    pub fn open_inbox_item(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.inbox_selected() else {
            return false;
        };
        // The screen names the row, so the way back finds it.
        self.select_inbox(at, cx);
        let done = matches!(self.route, Route::Inbox { done: true, .. });
        let route = if done {
            let Some(done) = self.inbox_done_item() else {
                return false;
            };
            done.run
                .filter(|run| self.run(run).is_some())
                .map(Route::Run)
                .or_else(|| done.issue.map(Route::issue))
        } else {
            let Some(item) = self.inbox_item() else {
                return false;
            };
            // What an agent left with no run to show opens the agent.
            if let About::Left {
                run: None, agent, ..
            } = &item.about
            {
                self.open_agent(agent, cx);
                return true;
            }
            self.inbox_item_route(&item)
        };
        match route {
            Some(route) => {
                self.navigate(route, cx);
                true
            }
            None => false,
        }
    }

    /// The way a detail's bar offers to the rest of what the selected
    /// item is about: a plugin's own page when it names one, else what
    /// Enter opens.
    pub fn open_inbox_way(&mut self, cx: &mut Context<Self>) -> bool {
        let own = self.inbox_item().and_then(|item| match &item.about {
            About::Plugin { plugin, item } => {
                let open = item.open.as_ref()?;
                self.link_route(&open.link.clone().from(plugin), None)
            }
            _ => None,
        });
        match own {
            Some(route) => {
                if let Some(at) = self.inbox_selected() {
                    self.select_inbox(at, cx);
                }
                self.navigate(route, cx);
                true
            }
            None => self.open_inbox_item(cx),
        }
    }

    /// What `item` opens in full.
    pub fn inbox_item_route(&self, item: &Item) -> Option<Route> {
        match &item.about {
            About::Run(run) => Some(Route::Run(run.clone())),
            About::Move { .. } => item.issue.clone().map(Route::issue),
            About::Issues => Some(Route::board()),
            About::Plugin { plugin, item } => item
                .run
                .clone()
                .filter(|run| self.run(run).is_some())
                .map(Route::Run)
                .or_else(|| item.issue.clone().map(Route::issue))
                .or_else(|| {
                    let open = item.open.as_ref()?;
                    self.link_route(&open.link.clone().from(plugin), None)
                }),
            About::Left { run, .. } => run.clone().map(Route::Run),
        }
    }

    /// The person answered the waiting item `id` of `project`: Done
    /// says so once the item has left Waiting ([`Self::settle_inbox`]).
    pub(crate) fn answering(
        &mut self,
        project: &ProjectId,
        id: &str,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self
            .waiting_in(project)
            .into_iter()
            .find(|item| item.id == id)
        else {
            return;
        };
        self.answers
            .retain(|(of, waiting, _)| !(of == project && waiting.id == id));
        self.answers.push((project.clone(), item, answer));
        self.settle_inbox(cx);
    }

    /// The person did something about `run`: when it has an item
    /// waiting, `say` gives what Done will say of it, from what the
    /// item is of the run; none when what they did answers no such
    /// item.
    pub(crate) fn answering_run(
        &mut self,
        run: &RunId,
        say: impl FnOnce(Rank) -> Option<Answer>,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.run(run) else {
            return;
        };
        let project = self.project_of(view).clone();
        let item = self
            .waiting_in(&project)
            .into_iter()
            .find(|item| matches!(&item.run, Some((of, _)) if of == run));
        let Some((id, rank)) =
            item.and_then(|item| Some((item.id, item.run?.1)))
        else {
            return;
        };
        if let Some(answer) = say(rank) {
            self.answering(&project, &id, answer, cx);
        }
    }

    /// Forgets the answer to `run`'s item.
    pub(crate) fn forget_answer_of(&mut self, run: &RunId) {
        self.answers.retain(
            |(_, item, _)| !matches!(&item.run, Some((of, _)) if of == run),
        );
    }

    /// Writes to Done each answered item that left Waiting since, and
    /// forgets an answer nothing came of once its item changed.
    pub(crate) fn settle_inbox(&mut self, cx: &mut Context<Self>) {
        if self.answers.is_empty() {
            return;
        }
        let answers = std::mem::take(&mut self.answers);
        for (project, item, answer) in answers {
            let waits = self
                .waiting_in(&project)
                .into_iter()
                .any(|waiting| waiting.id == item.id);
            if waits {
                self.answers.push((project, item, answer));
                continue;
            }
            let line = match answer {
                Answer::Said(line) => line,
                Answer::Landed => self.landed_line(&item),
            };
            self.record_done(&project, &item, line, cx);
        }
    }

    /// Where `item`'s run landed, as Done says it: `Landed in
    /// heiko-agent and heiko-plugins`.
    fn landed_line(&self, item: &Item) -> String {
        let names: Vec<String> = item
            .run
            .as_ref()
            .and_then(|(run, _)| self.run(run))
            .map(|run| {
                run.repos
                    .iter()
                    .filter(|repo| {
                        run.landings.is_empty()
                            || run.landings.iter().any(|landing| {
                                &landing.repo == *repo
                                    && landing.landed.is_some()
                            })
                    })
                    .filter_map(|repo| self.catalog.repo_by_id(repo))
                    .map(|repo| repo.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        if names.is_empty() {
            "You landed it".to_owned()
        } else {
            format!("Landed in {}", listed(&names))
        }
    }

    /// The answers the person gave here that wait for their item to
    /// leave Waiting.
    pub fn answers_pending(&self) -> usize {
        self.answers.len()
    }

    /// Sets a key of the inbox's state here and on every interface.
    fn set_inbox_state(
        &mut self,
        key: String,
        value: Option<serde_json::Value>,
        cx: &mut Context<Self>,
    ) {
        let event = heiko_ui_plugin::UiEvent {
            plugin: STATE.to_owned(),
            key: key.clone(),
            value: value.clone(),
        };
        let stamp = self.tick_hlc();
        let replica = self.hlc.replica();
        let delta = self.crdt.set_ui(STATE, key, value, replica, stamp);
        self.project_class_a();
        cx.emit(WorkspaceEvent::Ui {
            event,
            class_a: Some(crate::workspace::ClassAStamp::new(
                stamp,
                Some(delta),
            )),
        });
    }

    /// Adds an answer to `project`'s Done, and forgets the oldest past
    /// [`DONE_KEPT`].
    fn record_done(
        &mut self,
        project: &ProjectId,
        item: &Item,
        line: String,
        cx: &mut Context<Self>,
    ) {
        let done = Done::of(item, line, self.now_secs());
        let Ok(value) = serde_json::to_value(&done) else {
            return;
        };
        let key = done_key(project, self.now(), &item.id);
        self.set_inbox_state(key, Some(value), cx);
        let prefix = format!("done/{project}/");
        let mut keys: Vec<String> = self
            .ui_state
            .of(STATE)
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect();
        keys.sort();
        let over = keys.len().saturating_sub(DONE_KEPT);
        for key in keys.into_iter().take(over) {
            self.set_inbox_state(key, None, cx);
        }
        cx.notify();
    }

    /// Goes on with `run`, which stopped: one heiko's closing cut off
    /// resumes; `answer`, the plugin's own for it (a goal's "Continue, 2
    /// more"), is carried out on the run by the plugin that words its
    /// row; else the run is told to continue.
    pub fn continue_run(
        &mut self,
        run: &RunId,
        answer: Option<&InboxAction>,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.run(run) else {
            return;
        };
        if view.status == RunStatus::Interrupted {
            self.resume_cut_off(run, cx);
            return;
        }
        let Some(answer) = answer else {
            self.say(run, "Continue.".to_owned(), cx);
            return;
        };
        let plugin = self
            .contributions_by(
                points::RUN_ROW,
                &points::AtRun { run: view.info() },
            )
            .into_iter()
            .next()
            .map(|(plugin, _)| plugin);
        let Some(plugin) = plugin else {
            return;
        };
        let said = if answer.said.is_empty() {
            "You continued it".to_owned()
        } else {
            answer.said.clone()
        };
        self.answering_run(run, |_| Some(Answer::Said(said)), cx);
        let origin = crate::plugins::Origin {
            run: Some(run.clone()),
            params: Default::default(),
        };
        // Past `plugin_action`, which reads a plugin's action on a run
        // that asks as its answer.
        self.act_as(plugin, &answer.action, &answer.args, &origin, cx);
        self.settle_inbox(cx);
    }

    /// The person leaves the waiting item `id` of `project` as it is:
    /// it waits no more, and Done says so. For a run that stopped and
    /// cannot be closed, which nothing else would take out.
    pub fn leave_inbox_item(
        &mut self,
        project: &ProjectId,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self
            .waiting_in(project)
            .into_iter()
            .find(|item| item.id == id)
        else {
            return;
        };
        self.set_inbox_state(
            left_key(project, id),
            Some(serde_json::Value::Bool(true)),
            cx,
        );
        self.record_done(project, &item, "You left it as it is".into(), cx);
    }

    /// The person's answer to a plugin's item: the plugin carries out
    /// `action` in `project`, and Done says what the answer says.
    pub fn answer_inbox_item(
        &mut self,
        project: &ProjectId,
        id: &str,
        plugin: &str,
        action: &InboxAction,
        cx: &mut Context<Self>,
    ) {
        let said = if action.said.is_empty() {
            action.label.clone()
        } else {
            action.said.clone()
        };
        let origin = crate::plugins::Origin {
            run: None,
            params: [(
                crate::route::PROJECT_PARAM.to_owned(),
                project.0.clone(),
            )]
            .into(),
        };
        // Said before the plugin acts: its item may be gone at once.
        self.answering(project, id, Answer::Said(said), cx);
        self.act_as(plugin, &action.action, &action.args, &origin, cx);
        self.settle_inbox(cx);
    }
}

/// What a run that stopped says of itself, when no plugin does.
pub fn stopped_line(status: &RunStatus) -> String {
    match status {
        RunStatus::Finished(StopReason::Cancelled) => {
            "You stopped the run".to_owned()
        }
        RunStatus::Finished(StopReason::Limit(kind)) => {
            format!("The run reached its limit of {}", kind.name())
        }
        RunStatus::Finished(StopReason::Error(_)) => {
            "The run failed".to_owned()
        }
        RunStatus::Interrupted => "heiko closed while it ran".to_owned(),
        _ => "The run stopped".to_owned(),
    }
}

/// The issues of `book` that are ready to pick up: those of its first
/// column that show with no filter on.
pub fn ready_issues(book: &points::IssueBook) -> Vec<&points::IssueHead> {
    let none = std::collections::BTreeSet::new();
    book.columns
        .first()
        .map(|first| {
            book.in_column(&first.id)
                .filter(|issue| crate::workspace::issues::shows(issue, &none))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn item(id: &str, run: Option<(&str, Rank)>) -> Item {
        Item {
            id: id.to_owned(),
            mark: Mark::Icon(Icon::Note),
            title: id.to_owned(),
            line: String::new(),
            time: String::new(),
            run: run.map(|(run, rank)| (RunId(run.into()), rank)),
            issue: None,
            about: About::Issues,
        }
    }

    const RANKS: [Rank; 5] =
        [Rank::Ask, Rank::Held, Rank::Stopped, Rank::Land, Rank::Move];

    /// Whatever items a project has, a run is among the kept ones at
    /// most once, as the item first in the order of what a run waits
    /// for; items of no run all stay; and the kept ones stand in the
    /// order they came.
    #[hegel::test(test_cases = 300)]
    fn a_run_keeps_the_first_thing_it_waits_for(tc: TestCase) {
        let count = tc.draw(gs::integers::<usize>().max_value(12));
        let items: Vec<Item> = (0..count)
            .map(|n| {
                let run = tc.draw(gs::integers::<usize>().max_value(3));
                let rank = RANKS[tc.draw(gs::integers::<usize>().max_value(4))];
                let run = ["a", "b", "c"].get(run).map(|run| (*run, rank));
                item(&n.to_string(), run)
            })
            .collect();
        let kept = one_per_run(items.clone());
        // Order holds.
        let ids: Vec<usize> =
            kept.iter().map(|item| item.id.parse().unwrap()).collect();
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "{ids:?}");
        // Items of no run all stay.
        let free = |items: &[Item]| {
            items.iter().filter(|item| item.run.is_none()).count()
        };
        assert_eq!(free(&kept), free(&items));
        for run in ["a", "b", "c"] {
            let of = |items: &[Item]| -> Vec<Rank> {
                items
                    .iter()
                    .filter_map(|item| item.run.as_ref())
                    .filter(|(of, _)| &*of.0 == run)
                    .map(|(_, rank)| *rank)
                    .collect()
            };
            let (all, stays) = (of(&items), of(&kept));
            assert!(stays.len() <= 1, "{run} is there {} times", stays.len());
            assert_eq!(stays.first(), all.iter().min(), "{run}");
        }
    }

    /// Found by the property: of two items of one run with the same
    /// rank, the first stays, where it stood.
    #[test]
    fn of_two_alike_the_first_stays() {
        let kept = one_per_run(vec![
            item("0", Some(("a", Rank::Land))),
            item("1", None),
            item("2", Some(("a", Rank::Land))),
            item("3", Some(("a", Rank::Ask))),
        ]);
        let ids: Vec<&str> = kept.iter().map(|item| &*item.id).collect();
        assert_eq!(ids, ["1", "3"]);
    }

    /// A run at work, one that waits its turn to land, one that landed
    /// and one that was dropped wait for nobody, whatever else is said
    /// of them; a sub-agent is there only when it asks.
    #[test]
    fn what_a_run_waits_for() {
        let done = RunStatus::Finished(StopReason::Stop);
        let quiet = [
            Attention::Working { turn: 3 },
            Attention::Queued(Queued {
                position: 1,
                needs_confirmation: false,
            }),
            Attention::Landed,
            Attention::Dropped,
            Attention::Idle,
        ];
        for attention in &quiet {
            assert_eq!(waits(attention, &done, None, false), None);
        }
        let asks = Attention::Asks {
            question: "Which one?".into(),
        };
        assert_eq!(
            waits(&asks, &RunStatus::Running, None, false),
            Some(Rank::Ask)
        );
        assert_eq!(
            waits(&asks, &RunStatus::Running, None, true),
            Some(Rank::Ask)
        );
        let ready = Attention::ReadyToLand { changes: 2 };
        assert_eq!(waits(&ready, &done, None, false), Some(Rank::Land));
        assert_eq!(waits(&ready, &done, None, true), None);
        assert_eq!(
            waits(&Attention::Idle, &done, Some(Tone::Danger), false),
            Some(Rank::Stopped)
        );
        assert_eq!(
            waits(&Attention::Idle, &done, Some(Tone::Good), false),
            None
        );
        assert_eq!(
            waits(
                &Attention::Idle,
                &RunStatus::Finished(StopReason::Cancelled),
                None,
                false
            ),
            Some(Rank::Stopped)
        );
        assert_eq!(
            waits(&Attention::Failed, &RunStatus::Interrupted, None, false),
            Some(Rank::Stopped)
        );
    }

    /// A mark reads back from the name Done keeps it under.
    #[test]
    fn a_mark_reads_back_from_its_name() {
        let marks = [
            Mark::Icon(Icon::Shield),
            Mark::Icon(Icon::Branch),
            Mark::State(State::Asks),
            Mark::State(State::Failing),
            Mark::State(State::ReadyToLand),
            Mark::State(State::Met),
        ];
        for mark in marks {
            assert_eq!(Mark::named(&mark.name()), mark);
        }
    }

    #[test]
    fn names_are_listed_as_a_sentence_says_them() {
        let names = |names: &[&str]| {
            listed(
                &names
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(names(&[]), "");
        assert_eq!(names(&["a"]), "a");
        assert_eq!(names(&["a", "b"]), "a and b");
        assert_eq!(names(&["a", "b", "c"]), "a, b and c");
    }
}

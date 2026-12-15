//! Sub-agents that run beside their caller (ADR 0009, 0015, 0026,
//! 0031): [`Spawn`] starts one and answers at once, and [`SubAgents`]
//! keeps them between the caller's turns. Nothing waits for one: the
//! host lands each as it ends. Their workspaces are the VCS's
//! ([`RunWorkspace`]).
//!
//! 1. The caller's work must be committed (ADR 0014): `spawn` refuses
//!    while its workspace holds work not committed
//!    ([`RunWorkspace::fork_child`]). The sub-agent's workspace starts
//!    on the caller's newest commit.
//! 2. The sub-agent is a run of its own under the caller, in a chat of
//!    its own. It forks the caller: it sees the conversation, the batch
//!    its call is in, and then its task; a `fresh` one sees its task
//!    alone. It commits its work on its own stack. Up to
//!    [`MAX_RUNNING`] run at once; the caller goes on meanwhile, and
//!    stopping the caller does not stop them.
//! 3. When one ends, its work is checked. One that finished, or that a
//!    limit stopped, can land; one that failed or was stopped has its
//!    changes dropped and closes: its workspace and head go.
//! 4. The host takes each one that ended ([`SubAgents::take`]) and
//!    lands it on the caller when the caller is idle, one landing at a
//!    time. A landing that conflicts lands its conflicts for the caller
//!    to resolve. One spawned with `land: false` never lands: its
//!    commits stay beside the caller's, under its head, for the
//!    caller to read and take files from ([`Ending::Kept`]).

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use futures_util::{StreamExt, future::join_all};
use heiko_agent::{
    agent::{Agent, AgentError, Outcome, Run, RunControl},
    error::ToolError,
    event::{LimitKind, RunEvent, StopReason},
    tool::{AgentTool, ExecutionMode, RunId, ToolCtx, ToolOutput},
};
use heiko_ai::responses::request::ReasoningEffort;
use heiko_ui_plugin::{
    sub_agent_policy::SubAgentConfig,
    vcs::{RunWorkspace, SPAWN, SpawnNotes},
};
use serde_json::{Value, json};
use statig::{
    Outcome as Next,
    Outcome::{Handled, Super, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};

mod intercom;

pub use intercom::{
    INTERCOM,
    Intercom,
    IntercomMessage,
    IntercomTool,
    MAX_INTERCOM_MESSAGE_BYTES,
    MAX_INTERCOM_MESSAGES,
    Recipient,
    RefusingIntercom,
};

/// What a call asks of its sub-agent's model. `None` keeps the
/// caller's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChildModel {
    pub model: Option<String>,
    pub effort: Option<ReasoningEffort>,
}

/// Builds a sub-agent's agent around its workspace, on the model its
/// call asks for: the tools and plugins it runs with, the workspace's
/// among them.
pub type ChildAgent = Arc<
    dyn Fn(Arc<dyn RunWorkspace>, &ChildModel) -> ChildFuture + Send + Sync,
>;

/// What [`ChildAgent`] gives back: the sub-agent's agent, once the
/// plugins it runs with are built.
pub type ChildFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Agent, ToolError>> + Send>,
>;

/// Sub-agents of one caller that run at once. `spawn` past it is
/// refused.
pub const MAX_RUNNING: usize = 8;

/// How a sub-agent ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ending {
    /// Its work is committed and can land: it finished, or `limit` cut
    /// it short. `text` is its answer.
    Done {
        text: String,
        limit: Option<LimitKind>,
    },
    /// It finished, or `limit` cut it short, and was spawned not to
    /// land: its commits stay as they are, under its head, and its
    /// workspace closed. `changes` are its own, oldest first, by change
    /// id; none when it committed nothing.
    Kept {
        text: String,
        limit: Option<LimitKind>,
        changes: Vec<String>,
    },
    /// It failed: its changes were dropped.
    Failed { error: String },
    /// The person stopped it: its changes were dropped.
    Stopped,
    /// Its work could not be checked: nothing lands, and its workspace
    /// and head were kept at `workspace` for recovery.
    Retained { error: String, workspace: PathBuf },
}

/// Who gets a sub-agent that ended: [`SubAgents::take`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taken {
    /// Not one of these sub-agents, as after a restart: whoever asks
    /// may land it.
    Unknown,
    /// It is still running.
    Running,
    /// It is the asker's now, ended as it says.
    Now(Ending),
    /// Someone took it before.
    Before(Ending),
}

/// Hears that a sub-agent ended, after its work was checked.
pub type OnEnd = Arc<dyn Fn(&RunId, &Ending) + Send + Sync>;

/// One caller's sub-agents, between its turns. Clones share them.
#[derive(Clone)]
pub struct SubAgents(Arc<Inner>);

struct Inner {
    children: Mutex<Vec<Child>>,
    /// Parent-scoped intercom bus shared by sibling sub-agents.
    intercom: Intercom,
    /// Bumped whenever a sub-agent ends, for [`SubAgents::ended`].
    changed: watch::Sender<u64>,
    /// Slots for the sub-agents running at once.
    slots: Arc<Semaphore>,
    /// Where the sub-agents' events go; dropped when `None`.
    events: Option<mpsc::UnboundedSender<RunEvent>>,
    on_end: Option<OnEnd>,
}

/// Saved spawn context needed to resume a finished sub-agent in its
/// existing workspace and model configuration.
#[derive(Clone)]
struct ChildResume {
    workspace: Arc<dyn RunWorkspace>,
    base: String,
    land: bool,
    model: ChildModel,
}

/// One sub-agent, from its spawn until someone takes its ending.
struct Child {
    parent: RunId,
    run: RunId,
    title: Option<String>,
    task: String,
    control: RunControl,
    life: StateMachine<Life>,
    resume: Option<ChildResume>,
}

/// Snapshot of a sibling sub-agent for [`IntercomTool`] `list`.
pub(crate) struct SiblingInfo {
    pub(crate) run: RunId,
    pub(crate) title: Option<String>,
    pub(crate) task: String,
    pub(crate) status: &'static str,
}

/// Where a sub-agent is in its life: reading, ending, its work being
/// checked, ended, taken.
#[derive(Default)]
struct Life;

/// What happens to a sub-agent.
enum Event {
    /// The person stopped it.
    Stop,
    /// Its `RunEnd` went by: it reads nothing more.
    RunEnd,
    /// Its run came out: its work is checked now.
    Outcome,
    /// Its work is checked: it ended so, its end closing that workspace.
    Settled(Ending, Option<PathBuf>),
    /// Someone takes it, to land it or report it.
    Take,
    /// The parent resumes a finished sub-agent for a follow-up turn.
    Resume,
}

/// What a [`Life`] answers an [`Event`] with.
#[derive(Debug, Default)]
struct Answer {
    /// Whether a stop was heard.
    stopped: bool,
    /// The run is to be cancelled.
    cancel: bool,
    taken: Option<Taken>,
    /// Whether a resume transitioned an ended/taken child back to reading.
    resumed: bool,
}

#[state_machine(initial = "State::reading(false)", state(derive(Debug, Clone)))]
impl Life {
    /// Running, and reading what it is steered with; `stop` once the
    /// person stopped it.
    #[state(superstate = "running")]
    fn reading(
        stop: &mut bool,
        context: &mut Answer,
        event: &Event,
    ) -> Next<State> {
        match event {
            Event::Stop => {
                context.cancel = true;
                *stop = true;
                context.stopped = true;
                Handled
            }
            Event::RunEnd => Transition(State::ending(*stop)),
            Event::Outcome => Transition(State::checking(*stop)),
            _ => Super,
        }
    }

    /// Its `RunEnd` went by, its run not out yet: a stop is still in
    /// time to drop its work.
    #[state(superstate = "running")]
    fn ending(
        stop: &mut bool,
        context: &mut Answer,
        event: &Event,
    ) -> Next<State> {
        match event {
            Event::Stop => {
                *stop = true;
                context.stopped = true;
                Handled
            }
            Event::Outcome => Transition(State::checking(*stop)),
            _ => Super,
        }
    }

    /// Its work is being checked, as stopped or not: too late to stop.
    #[state(superstate = "running")]
    fn checking(stopped: &mut bool, event: &Event) -> Next<State> {
        let _ = stopped;
        match event {
            Event::Settled(ending, closed) => {
                Transition(State::ended(ending.clone(), closed.clone()))
            }
            _ => Super,
        }
    }

    /// Still going: nobody can take it yet.
    #[superstate]
    fn running(context: &mut Answer, event: &Event) -> Next<State> {
        if let Event::Take = event {
            context.taken = Some(Taken::Running);
        }
        Handled
    }

    /// It ended so, and nobody took it yet.
    #[state]
    fn ended(
        ending: &mut Ending,
        closed: &mut Option<PathBuf>,
        context: &mut Answer,
        event: &Event,
    ) -> Next<State> {
        match event {
            Event::Take => {
                context.taken = Some(Taken::Now(ending.clone()));
                Transition(State::taken(ending.clone(), closed.clone()))
            }
            Event::Resume => {
                context.resumed = true;
                Transition(State::reading(false))
            }
            _ => Handled,
        }
    }

    /// Someone took it, ended so.
    #[state]
    fn taken(
        ending: &mut Ending,
        closed: &mut Option<PathBuf>,
        context: &mut Answer,
        event: &Event,
    ) -> Next<State> {
        let _ = closed;
        match event {
            Event::Take => {
                context.taken = Some(Taken::Before(ending.clone()));
                Handled
            }
            Event::Resume => {
                context.resumed = true;
                Transition(State::reading(false))
            }
            _ => Handled,
        }
    }
}

impl State {
    fn is_running(&self) -> bool {
        matches!(
            self,
            Self::Reading { .. } | Self::Ending { .. } | Self::Checking { .. }
        )
    }

    /// How it ended, once its work was checked.
    fn outcome(&self) -> Option<&Ending> {
        match self {
            Self::Ended { ending, .. } | Self::Taken { ending, .. } => {
                Some(ending)
            }
            Self::Reading { .. }
            | Self::Ending { .. }
            | Self::Checking { .. } => None,
        }
    }

    fn status_label(&self) -> &'static str {
        match self {
            Self::Reading { .. } => "running",
            Self::Ending { .. } | Self::Checking { .. } => "ending",
            Self::Ended { ending, .. } | Self::Taken { ending, .. } => {
                match ending {
                    Ending::Done { .. } => "done",
                    Ending::Kept { .. } => "kept",
                    Ending::Failed { .. } => "failed",
                    Ending::Stopped => "stopped",
                    Ending::Retained { .. } => "retained",
                }
            }
        }
    }
}

impl Default for SubAgents {
    fn default() -> Self {
        Self::new(None, None)
    }
}

/// Maximum already-taken sub-agent records retained in memory so long-running
/// main chats do not grow `children` without bound.
const MAX_TAKEN: usize = 64;

fn prune_taken(children: &mut Vec<Child>) {
    prune_taken_by(children, |c| matches!(c.life.state(), State::Taken { .. }));
}

fn prune_taken_by<T>(items: &mut Vec<T>, is_taken: impl Fn(&T) -> bool) {
    let taken_count = items.iter().filter(|item| is_taken(item)).count();
    let mut excess = taken_count.saturating_sub(MAX_TAKEN);
    if excess == 0 {
        return;
    }
    items.retain(|item| {
        if excess > 0 && is_taken(item) {
            excess -= 1;
            false
        } else {
            true
        }
    });
}

impl SubAgents {
    /// Sub-agents whose events go to `events`, and whose ends `on_end`
    /// hears, using [`MAX_RUNNING`] as the concurrency limit.
    pub fn new(
        events: Option<mpsc::UnboundedSender<RunEvent>>,
        on_end: Option<OnEnd>,
    ) -> Self {
        Self::with_max_running(events, on_end, MAX_RUNNING)
    }

    /// Sub-agents with an explicit concurrency cap (`>= 1`).
    pub fn with_max_running(
        events: Option<mpsc::UnboundedSender<RunEvent>>,
        on_end: Option<OnEnd>,
        max_running: usize,
    ) -> Self {
        Self(Arc::new(Inner {
            children: Mutex::default(),
            intercom: Intercom::new(),
            changed: watch::Sender::new(0),
            slots: Arc::new(Semaphore::new(max_running.max(1))),
            events,
            on_end,
        }))
    }

    /// Parent-scoped intercom bus shared by sibling sub-agents.
    pub fn intercom(&self) -> Intercom {
        self.0.intercom.clone()
    }

    pub(crate) fn parent_of(&self, run: &RunId) -> Option<RunId> {
        self.with(|children| {
            children
                .iter()
                .find(|c| c.run == *run)
                .map(|c| c.parent.clone())
        })
    }

    pub(crate) fn siblings_of(
        &self,
        parent: &RunId,
        exclude: &RunId,
    ) -> Vec<SiblingInfo> {
        self.with(|children| {
            children
                .iter()
                .filter(|c| c.parent == *parent && c.run != *exclude)
                .map(|c| SiblingInfo {
                    run: c.run.clone(),
                    title: c.title.clone(),
                    task: c.task.clone(),
                    status: c.life.state().status_label(),
                })
                .collect()
        })
    }

    pub(crate) fn has_sibling(&self, parent: &RunId, run: &RunId) -> bool {
        self.with(|children| {
            children
                .iter()
                .any(|c| c.parent == *parent && c.run == *run)
        })
    }

    fn with<R>(&self, f: impl FnOnce(&mut Vec<Child>) -> R) -> R {
        f(&mut self.0.children.lock().expect("not poisoned"))
    }

    /// Gives `event` to `run`, if it is one of these, and its answer.
    fn tell(&self, run: &RunId, event: &Event) -> Option<Answer> {
        self.with(|children| {
            let child = children.iter_mut().find(|c| c.run == *run)?;
            let mut answer = Answer::default();
            child.life.handle_with_context(event, &mut answer);
            if answer.cancel {
                child.control.cancel();
            }
            Some(answer)
        })
    }

    /// `run`'s state, if it is one of these.
    fn state(&self, run: &RunId) -> Option<State> {
        self.with(|children| {
            children
                .iter()
                .find(|c| c.run == *run)
                .map(|c| c.life.state().clone())
        })
    }

    /// Whether `run` is one of these and still running.
    pub fn is_running(&self, run: &RunId) -> bool {
        self.state(run).is_some_and(|state| state.is_running())
    }

    /// The ones still running.
    pub fn running(&self) -> Vec<RunId> {
        self.with(|children| {
            children
                .iter()
                .filter(|c| c.life.state().is_running())
                .map(|c| c.run.clone())
                .collect()
        })
    }

    /// How to steer `run`, while it runs and still reads: none once
    /// its `RunEnd` went by, as what it was steered with then would be
    /// lost.
    pub fn control(&self, run: &RunId) -> Option<RunControl> {
        self.with(|children| {
            children
                .iter()
                .find(|c| {
                    c.run == *run
                        && matches!(c.life.state(), State::Reading { .. })
                })
                .map(|c| c.control.clone())
        })
    }

    /// Whether `run`'s `RunEnd` went by while its work is still being
    /// checked: it is running for a moment more.
    pub fn is_ending(&self, run: &RunId) -> bool {
        matches!(
            self.state(run),
            Some(State::Ending { .. } | State::Checking { .. })
        )
    }

    /// Stops `run`, if it is running and its work is not being checked
    /// yet: its changes are dropped. Returns whether it was.
    pub fn stop(&self, run: &RunId) -> bool {
        self.tell(run, &Event::Stop)
            .is_some_and(|answer| answer.stopped)
    }

    /// Waits for `run` to end and its work to be checked. `None` when it
    /// is not one of these.
    pub async fn ended(&self, run: &RunId) -> Option<Ending> {
        let mut changed = self.0.changed.subscribe();
        loop {
            if let Some(ending) = self.state(run)?.outcome() {
                return Some(ending.clone());
            }
            if changed.changed().await.is_err() {
                return None;
            }
        }
    }

    /// The directory of `run`'s workspace, if its end closed it: what
    /// it left running there has nowhere to go on.
    pub fn closed(&self, run: &RunId) -> Option<PathBuf> {
        match self.state(run)? {
            State::Ended { closed, .. } | State::Taken { closed, .. } => closed,
            State::Reading { .. }
            | State::Ending { .. }
            | State::Checking { .. } => None,
        }
    }

    /// Takes `run`, once it ended, to land it or report it: one taker
    /// gets it, the others learn it went.
    pub fn take(&self, run: &RunId) -> Taken {
        let taken = self
            .tell(run, &Event::Take)
            .and_then(|answer| answer.taken)
            .unwrap_or(Taken::Unknown);
        self.with(prune_taken);
        taken
    }

    /// Whether someone took `run` ([`Self::take`]); `None` when it is
    /// not one of these.
    pub fn taken(&self, run: &RunId) -> Option<bool> {
        self.state(run)
            .map(|state| matches!(state, State::Taken { .. }))
    }

    /// The task `run` was spawned on.
    pub fn task(&self, run: &RunId) -> Option<String> {
        self.with(|children| {
            children
                .iter()
                .find(|c| c.run == *run)
                .map(|c| c.task.clone())
        })
    }

    /// A slot for one more sub-agent, if fewer than [`MAX_RUNNING`]
    /// run.
    fn slot(&self) -> Option<OwnedSemaphorePermit> {
        self.0.slots.clone().try_acquire_owned().ok()
    }

    /// The explicit short title passed to `spawn` for `run`, if any.
    pub fn title(&self, run: &RunId) -> Option<String> {
        self.with(|children| {
            children
                .iter()
                .find(|c| c.run == *run)
                .and_then(|c| c.title.clone())
        })
    }

    /// Follows `run`, a sub-agent working in `workspace` from `base` on
    /// `task`: passes its events on, then checks its work as it ends,
    /// for landing or, when `land` is false, to keep beside the caller's.
    #[allow(clippy::too_many_arguments)]
    fn follow(
        &self,
        parent: RunId,
        run: Run,
        title: Option<String>,
        task: String,
        workspace: Arc<dyn RunWorkspace>,
        base: String,
        land: bool,
        model: ChildModel,
        slot: OwnedSemaphorePermit,
    ) {
        let id = run.id();
        let resume = ChildResume {
            workspace: workspace.clone(),
            base: base.clone(),
            land,
            model,
        };
        self.with(|children| {
            children.push(Child {
                parent,
                run: id.clone(),
                title,
                task,
                control: run.control(),
                life: Life.state_machine(),
                resume: Some(resume),
            })
        });
        self.spawn_follower(id, run, workspace, base, land, slot);
    }

    /// Transitions a finished child belonging to `parent` back to running
    /// on the resumed `run` and follows its events and settlement.
    fn follow_resumed(
        &self,
        parent: &RunId,
        run: Run,
        resume: ChildResume,
        slot: OwnedSemaphorePermit,
    ) -> Result<(), ResumeError> {
        let id = run.id();
        let control = run.control();
        self.with(|children| {
            let Some(child) = children.iter_mut().find(|c| c.run == id) else {
                return Err(ResumeError::Unknown);
            };
            if child.parent != *parent {
                return Err(ResumeError::WrongParent);
            }
            if child.life.state().is_running() {
                return Err(ResumeError::StillRunning(
                    child.life.state().status_label(),
                ));
            }
            let mut answer = Answer::default();
            child.life.handle_with_context(&Event::Resume, &mut answer);
            if !answer.resumed {
                return Err(ResumeError::StillRunning(
                    child.life.state().status_label(),
                ));
            }
            child.control = control;
            child.resume = Some(resume.clone());
            Ok(())
        })?;
        self.spawn_follower(
            id,
            run,
            resume.workspace,
            resume.base,
            resume.land,
            slot,
        );
        Ok(())
    }

    /// Validates parent ownership and delivers a live steering message to a
    /// currently running child sub-agent.
    fn steer_child(
        &self,
        parent: &RunId,
        run: &RunId,
        message: &str,
    ) -> Result<(), SteerError> {
        self.with(|children| {
            let Some(child) = children.iter().find(|c| c.run == *run) else {
                return Err(SteerError::Unknown);
            };
            if child.parent != *parent {
                return Err(SteerError::WrongParent);
            }
            match child.life.state() {
                State::Reading { .. } => {
                    child.control.steer(message);
                    Ok(())
                }
                State::Ending { .. } | State::Checking { .. } => {
                    Err(SteerError::Ending)
                }
                state @ (State::Ended { .. } | State::Taken { .. }) => {
                    Err(SteerError::Finished(state.status_label()))
                }
            }
        })
    }

    /// Validates parent ownership and non-running state before resuming a
    /// finished or stopped child sub-agent, returning its saved workspace
    /// and model context.
    fn prepare_resume(
        &self,
        parent: &RunId,
        run: &RunId,
    ) -> Result<ChildResume, ResumeError> {
        self.with(|children| {
            let Some(child) = children.iter().find(|c| c.run == *run) else {
                return Err(ResumeError::Unknown);
            };
            if child.parent != *parent {
                return Err(ResumeError::WrongParent);
            }
            if child.life.state().is_running() {
                return Err(ResumeError::StillRunning(
                    child.life.state().status_label(),
                ));
            }
            child.resume.clone().ok_or(ResumeError::NotResumable)
        })
    }

    fn spawn_follower(
        &self,
        id: RunId,
        mut run: Run,
        workspace: Arc<dyn RunWorkspace>,
        base: String,
        land: bool,
        slot: OwnedSemaphorePermit,
    ) {
        let agents = self.clone();
        tokio::spawn(async move {
            {
                let mut events = run.events();
                while let Some(event) = events.next().await {
                    // Marked before anyone hears its end, so nobody
                    // steers it after (`Self::control`).
                    if matches!(&event, RunEvent::RunEnd { run, .. } if *run == id)
                    {
                        agents.tell(&id, &Event::RunEnd);
                    }
                    if let Some(sink) = &agents.0.events {
                        let _ = sink.send(event);
                    }
                }
            }
            let outcome = run.outcome().await;
            drop(slot);
            // From here a stop is too late: the work is checked as it
            // stands.
            agents.tell(&id, &Event::Outcome);
            let stopped = matches!(
                agents.state(&id),
                Some(State::Checking { stopped: true })
            );
            let settled =
                settle(outcome, stopped, land, &id, workspace.as_ref(), &base)
                    .await;
            let ending = settled.ending;
            agents.tell(&id, &Event::Settled(ending.clone(), settled.closed));
            agents.0.changed.send_modify(|n| *n += 1);
            if let Some(on_end) = &agents.0.on_end {
                on_end(&id, &ending);
            }
        });
    }
}

enum SteerError {
    Unknown,
    WrongParent,
    Ending,
    Finished(&'static str),
}

impl SteerError {
    fn into_tool_error(self, run_id: &str) -> ToolError {
        let (code, status, message) = match self {
            Self::Unknown => (
                "unknown_run",
                "unknown",
                format!("Unknown sub-agent run `{run_id}`."),
            ),
            Self::WrongParent => (
                "not_owner",
                "forbidden",
                format!(
                    "Sub-agent `{run_id}` does not belong to this parent run."
                ),
            ),
            Self::Ending => (
                "ending",
                "ending",
                format!(
                    "Sub-agent `{run_id}` is already ending and no longer \
                     accepting steering; wait for it to finish and call \
                     `resume_subagent` if you need a follow-up."
                ),
            ),
            Self::Finished(status) => (
                "already_finished",
                status,
                format!(
                    "Sub-agent `{run_id}` is already finished ({status}); \
                     use `resume_subagent` to continue it with a follow-up \
                     message."
                ),
            ),
        };
        ToolError::output(ToolOutput {
            structured: Some(json!({
                "run_id": run_id,
                "steered": false,
                "error_code": code,
                "status": status,
                "error": message,
            })),
            ..ToolOutput::text(message)
        })
    }
}

enum ResumeError {
    Unknown,
    WrongParent,
    StillRunning(&'static str),
    NotResumable,
}

impl ResumeError {
    fn into_tool_error(self, run_id: &str) -> ToolError {
        let (code, status, message) = match self {
            Self::Unknown => (
                "unknown_run",
                "unknown",
                format!("Unknown sub-agent run `{run_id}`."),
            ),
            Self::WrongParent => (
                "not_owner",
                "forbidden",
                format!(
                    "Sub-agent `{run_id}` does not belong to this parent run."
                ),
            ),
            Self::StillRunning(status) => (
                "still_running",
                status,
                format!(
                    "Sub-agent `{run_id}` is still running ({status}); use \
                     `steer_subagent` to send it a live instruction instead."
                ),
            ),
            Self::NotResumable => (
                "not_resumable",
                "unavailable",
                format!(
                    "Sub-agent `{run_id}` does not have a resumable workspace \
                     attached."
                ),
            ),
        };
        ToolError::output(ToolOutput {
            structured: Some(json!({
                "run_id": run_id,
                "resumed": false,
                "error_code": code,
                "status": status,
                "error": message,
            })),
            ..ToolOutput::text(message)
        })
    }
}

/// How a sub-agent came out ([`settle`]), and the directory of the
/// workspace its end closed, if it closed one.
struct Settled {
    ending: Ending,
    closed: Option<PathBuf>,
}

/// How a sub-agent's run came out, once its work is checked: work that
/// can land is committed; work not to land is kept and its workspace
/// closes; a failed or stopped one's changes are dropped and it closes.
async fn settle(
    outcome: Result<Outcome, AgentError>,
    stopped: bool,
    land: bool,
    run: &RunId,
    workspace: &dyn RunWorkspace,
    base: &str,
) -> Settled {
    let ending = match outcome {
        // Stopped before its work was checked: dropped, however its run
        // came out.
        _ if stopped => Ending::Stopped,
        Ok(outcome) => match outcome.stop {
            StopReason::Stop => Ending::Done {
                text: outcome.text,
                limit: None,
            },
            // A sub-agent at a limit committed its work at its end, as
            // any run does (ADR 0014), so it lands like one that
            // finished.
            StopReason::Limit(limit) => Ending::Done {
                text: outcome.text,
                limit: Some(limit),
            },
            StopReason::Cancelled => Ending::Failed {
                error: "it was cancelled".into(),
            },
            StopReason::Error(error) => Ending::Failed { error },
        },
        Err(error) => Ending::Failed {
            error: error.to_string(),
        },
    };
    let open = |ending| Settled {
        ending,
        closed: None,
    };
    match ending {
        Ending::Done { text, limit } => match workspace.unlandable().await {
            Some(error) => open(Ending::Retained {
                error,
                workspace: workspace.dir(),
            }),
            None if land => open(Ending::Done { text, limit }),
            // Work that cannot be read back is retained for recovery,
            // like work that cannot be checked.
            None => match workspace.keep_work(run, base).await {
                Ok(changes) => Settled {
                    ending: Ending::Kept {
                        text,
                        limit,
                        changes,
                    },
                    closed: Some(workspace.dir()),
                },
                Err(error) => open(Ending::Retained {
                    error: error.to_string(),
                    workspace: workspace.dir(),
                }),
            },
        },
        ending => match workspace.drop_work(run, base).await {
            Ok(()) => Settled {
                ending,
                closed: Some(workspace.dir()),
            },
            Err(error) => open(Ending::Failed {
                error: format!(
                    "{}; its changes could not be dropped: {error}",
                    failure(&ending)
                ),
            }),
        },
    }
}

/// What an ending that dropped the work says.
fn failure(ending: &Ending) -> String {
    match ending {
        Ending::Done { .. } | Ending::Kept { .. } => "It finished".into(),
        Ending::Failed { error } => format!("It failed: {error}"),
        Ending::Stopped => "The person stopped it".into(),
        Ending::Retained { error, workspace } => format!(
            "It could not finalize its work: {error}. Its workspace was \
             kept at {}, with its commits, for recovery",
            workspace.display()
        ),
    }
}

/// The `spawn` tool's arguments, with `models` as the ones a call may
/// pick, `notes` the VCS's words, and `policy` the wording/limit config.
fn spawn_parameters(
    notes: &SpawnNotes,
    models: &[String],
    policy: &SubAgentConfig,
) -> Value {
    let efforts: Vec<&str> = ReasoningEffort::ALL
        .iter()
        .map(|effort| effort.as_str())
        .collect();
    json!({
        "type": "object",
        "properties": {
            "title": {
                "type": "string",
                "description": policy.title_description,
            },
            "task": {
                "type": "string",
                "description": policy.task_description,
            },
            "fresh": {
                "type": "boolean",
                "description": policy.fresh_description,
            },
            "land": {
                "type": "boolean",
                "description": policy.land_description(notes),
            },
            "model": {
                "type": "string",
                "enum": models,
                "description": policy.model_description,
            },
            "effort": {
                "type": "string",
                "enum": efforts,
                "description": policy.effort_description,
            },
        },
        "required": ["task"],
        "additionalProperties": false,
    })
}

/// A workspace name for a sub-agent of `parent`: its caller's name and
/// twelve random hex digits, so no process takes over a workspace an
/// earlier one left behind.
fn child_name(parent: &str) -> String {
    // A v7 uuid ends in random bits; its start is the time.
    let id = uuid::Uuid::now_v7().simple().to_string();
    format!("{parent}-sub-{}", &id[20..])
}

/// Starts a sub-agent working on the caller's code. Build one per run,
/// on that run's workspace and the caller's [`SubAgents`].
pub struct Spawn {
    parent: Arc<dyn RunWorkspace>,
    agents: SubAgents,
    child: ChildAgent,
    description: String,
    parameters: Value,
    max_running: usize,
}

impl Spawn {
    /// `notes` are the VCS's words for its description, and `models` the
    /// ids a call may pick a model from, with default [`SubAgentConfig`].
    pub fn new(
        parent: Arc<dyn RunWorkspace>,
        agents: SubAgents,
        notes: &SpawnNotes,
        models: &[String],
        child: impl Fn(Arc<dyn RunWorkspace>, &ChildModel) -> ChildFuture
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self::with_policy(
            parent,
            agents,
            notes,
            models,
            &SubAgentConfig::default(),
            child,
        )
    }

    /// Build `spawn` with explicit [`SubAgentConfig`] from `heiko.sub-agent-policy`.
    pub fn with_policy(
        parent: Arc<dyn RunWorkspace>,
        agents: SubAgents,
        notes: &SpawnNotes,
        models: &[String],
        policy: &SubAgentConfig,
        child: impl Fn(Arc<dyn RunWorkspace>, &ChildModel) -> ChildFuture
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            parent,
            agents,
            child: Arc::new(child),
            description: policy.spawn_description(notes),
            parameters: spawn_parameters(notes, models, policy),
            max_running: policy.effective_max_running(),
        }
    }
}

#[async_trait]
impl AgentTool for Spawn {
    fn name(&self) -> &str {
        SPAWN
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    // It reads the caller's working copy: the batch's other tools, a
    // `vcs_commit` among them, run before or after it, never beside.
    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Grouped
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        heiko_agent::tool::Exposure::Direct
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let title = args["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let task = args["task"].as_str().unwrap_or_default().to_owned();
        let fresh = args["fresh"].as_bool().unwrap_or(false);
        let land = args["land"].as_bool().unwrap_or(true);
        let asked = ChildModel {
            model: args["model"].as_str().map(str::to_owned),
            effort: args["effort"].as_str().and_then(ReasoningEffort::parse),
        };
        // The caller's committed work, as the sub-agent's base. The
        // model makes the commits (ADR 0014): with work not committed,
        // the sub-agent could not see it, so the VCS refuses.
        let child = self
            .parent
            .fork_child(child_name(self.parent.name()))
            .await?;
        let Some(slot) = self.agents.slot() else {
            return Err(format!(
                "{} sub-agents are running already, the most at \
                 once: end your turn, and spawn again when heiko reports one.",
                self.max_running
            )
            .into());
        };
        let agent = (self.child)(child.workspace.clone(), &asked).await?;
        let tool = agent.as_tool(SPAWN, "");
        let tool = if fresh { tool } else { tool.forking() };
        let run = tool
            .spawn(task.clone(), &ctx)
            .map_err(|error| ToolError::from(error.to_string()))?;
        let id = run.id();
        self.agents.follow(
            ctx.run.clone(),
            run,
            title,
            task,
            child.workspace,
            child.base,
            land,
            asked,
            slot,
        );
        let lands = if land {
            "its commits land on yours"
        } else {
            "heiko reports its commits, kept beside yours"
        };
        let crew_mirror = format!(".heiko/crew/{id}/context.md");
        Ok(ToolOutput {
            details: Some(json!({ "run": id.0.as_ref() })),
            structured: Some(json!({
                "run_id": id.0.as_ref(),
                "land": land,
                "crew_mirror": crew_mirror,
            })),
            ..ToolOutput::text(format!(
                "Sub-agent {id} started. It works on its own: when it \
                 finishes, {lands} and heiko starts a turn of yours with what \
                 it did. Spawn the other tasks that can start now, then end \
                 your turn (or await them inside codemode with \
                 `tools.await_subagents`)."
            ))
        })
    }
}

/// `spawn` on a run below the main chat. Runs nest one level (ADR
/// 0016), so every call fails with the policy's `only_main_spawns`
/// refusal. It is declared all the same, with the main chat's
/// description and arguments, so the run's tools match main's and it
/// can read main's prompt cache (ADR 0022).
pub struct RefusingSpawn {
    description: String,
    parameters: Value,
    refusal: String,
}

impl RefusingSpawn {
    /// `notes` and `models` are those the main chat's `spawn` has.
    pub fn new(notes: &SpawnNotes, models: &[String]) -> Self {
        Self::with_policy(notes, models, &SubAgentConfig::default())
    }

    /// Build a refusing `spawn` matching `policy` so its declaration stays
    /// byte-identical to main's (ADR 0022).
    pub fn with_policy(
        notes: &SpawnNotes,
        models: &[String],
        policy: &SubAgentConfig,
    ) -> Self {
        Self {
            description: policy.spawn_description(notes),
            parameters: spawn_parameters(notes, models, policy),
            refusal: policy.only_main_spawns.clone(),
        }
    }
}

#[async_trait]
impl AgentTool for RefusingSpawn {
    fn name(&self) -> &str {
        SPAWN
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Grouped
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        heiko_agent::tool::Exposure::Direct
    }

    async fn call(
        &self,
        _args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Err(self.refusal.clone().into())
    }
}

/// Tool name for programmatically awaiting spawned sub-agents inside
/// `codemode`.
pub const AWAIT_SUBAGENTS: &str = "await_subagents";

fn await_subagents_description() -> &'static str {
    "Wait for one or more spawned sub-agents to finish and return their \
     structured results (`status`, `text`, `changes`, `limit`, `error`, \
     `will_land`, `crew_mirror`). For `land = false` (`kept`) or failed runs, \
     takes ownership of the result so heiko does not fire a duplicate \
     follow-up turn; use `vcs_diff` / `vcs_show` / `vcs_restore` with the \
     returned `changes` to inspect or apply winning work. For `land = true` \
     (`done`) runs, returns the answer while leaving landing to the host \
     when this turn ends."
}

fn await_subagents_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "run_ids": {
                "type": "array",
                "items": { "type": "string" },
                "minItems": 1,
                "description": "Sub-agent run IDs returned by `tools.spawn`."
            },
            "timeout_ms": {
                "type": "integer",
                "minimum": 1,
                "description": "Optional maximum milliseconds to wait; omits or 0 waits until all finish or the turn is cancelled."
            }
        },
        "required": ["run_ids"],
        "additionalProperties": false
    })
}

/// Programmatically awaits spawned sub-agents from inside `codemode`
/// (`Exposure::Nested`, so it costs zero top-level tool schema tokens).
pub struct AwaitSubAgents {
    agents: SubAgents,
    parameters: Value,
}

impl AwaitSubAgents {
    pub fn new(agents: SubAgents) -> Self {
        Self {
            agents,
            parameters: await_subagents_parameters(),
        }
    }
}

fn crew_mirror_path(run_id: &str) -> String {
    format!(".heiko/crew/{run_id}/context.md")
}

fn ending_result_json(
    agents: &SubAgents,
    run_id: &RunId,
    ending: Ending,
) -> Value {
    let crew_mirror = crew_mirror_path(&run_id.0);
    match ending {
        Ending::Kept {
            text,
            limit,
            changes,
        } => {
            let _ = agents.take(run_id);
            json!({
                "run_id": run_id.0.as_ref(),
                "status": "kept",
                "text": text,
                "changes": changes,
                "limit": limit.map(|l| l.name()),
                "error": Value::Null,
                "will_land": false,
                "crew_mirror": crew_mirror,
            })
        }
        Ending::Done { text, limit } => json!({
            "run_id": run_id.0.as_ref(),
            "status": "done",
            "text": text,
            "changes": Vec::<String>::new(),
            "limit": limit.map(|l| l.name()),
            "error": Value::Null,
            "will_land": true,
            "crew_mirror": crew_mirror,
        }),
        Ending::Failed { error } => {
            let _ = agents.take(run_id);
            json!({
                "run_id": run_id.0.as_ref(),
                "status": "failed",
                "text": "",
                "changes": Vec::<String>::new(),
                "limit": Value::Null,
                "error": error,
                "will_land": false,
                "crew_mirror": crew_mirror,
            })
        }
        Ending::Stopped => {
            let _ = agents.take(run_id);
            json!({
                "run_id": run_id.0.as_ref(),
                "status": "stopped",
                "text": "",
                "changes": Vec::<String>::new(),
                "limit": Value::Null,
                "error": Value::Null,
                "will_land": false,
                "crew_mirror": crew_mirror,
            })
        }
        Ending::Retained { error, workspace } => {
            let _ = agents.take(run_id);
            json!({
                "run_id": run_id.0.as_ref(),
                "status": "retained",
                "text": "",
                "changes": Vec::<String>::new(),
                "limit": Value::Null,
                "error": format!(
                    "{error} (workspace retained at {})",
                    workspace.display()
                ),
                "will_land": false,
                "crew_mirror": crew_mirror,
            })
        }
    }
}

#[async_trait]
impl AgentTool for AwaitSubAgents {
    fn name(&self) -> &str {
        AWAIT_SUBAGENTS
    }

    fn description(&self) -> &str {
        await_subagents_description()
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        heiko_agent::tool::Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let Some(raw_ids) = args["run_ids"].as_array() else {
            return Err("run_ids must be a non-empty array of strings".into());
        };
        let run_ids: Vec<RunId> = raw_ids
            .iter()
            .filter_map(|v| v.as_str().map(str::trim))
            .filter(|s| !s.is_empty())
            .map(|s| RunId(s.into()))
            .collect();
        if run_ids.is_empty() {
            return Err(
                "run_ids must contain at least one sub-agent run id".into()
            );
        }
        let deadline = args["timeout_ms"]
            .as_u64()
            .filter(|&ms| ms > 0)
            .map(|ms| tokio::time::Instant::now() + Duration::from_millis(ms));

        let waits = run_ids.iter().map(|id| {
            let agents = self.agents.clone();
            let cancel = ctx.cancel.clone();
            let id = id.clone();
            async move {
                let outcome = match deadline {
                    Some(until) => tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Err(ToolError::from("cancelled while awaiting sub-agents")),
                        ended = agents.ended(&id) => Ok(Some(ended)),
                        _ = tokio::time::sleep_until(until) => Ok(None),
                    },
                    None => tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Err(ToolError::from("cancelled while awaiting sub-agents")),
                        ended = agents.ended(&id) => Ok(Some(ended)),
                    },
                }?;
                let entry = match outcome {
                    None => json!({
                        "run_id": id.0.as_ref(),
                        "status": "timeout",
                        "text": "",
                        "changes": Vec::<String>::new(),
                        "limit": Value::Null,
                        "error": Value::Null,
                        "will_land": false,
                        "crew_mirror": crew_mirror_path(&id.0),
                    }),
                    Some(None) => json!({
                        "run_id": id.0.as_ref(),
                        "status": "unknown",
                        "text": "",
                        "changes": Vec::<String>::new(),
                        "limit": Value::Null,
                        "error": "unknown sub-agent run id",
                        "will_land": false,
                        "crew_mirror": crew_mirror_path(&id.0),
                    }),
                    Some(Some(ending)) => ending_result_json(&agents, &id, ending),
                };
                Ok::<Value, ToolError>(entry)
            }
        });

        let results: Vec<Value> = join_all(waits)
            .await
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
        let body = json!({ "results": results });
        let summary = format!(
            "Awaited {} sub-agent(s).",
            body["results"].as_array().map_or(0, Vec::len)
        );
        Ok(ToolOutput {
            structured: Some(body),
            ..ToolOutput::text(summary)
        })
    }
}

/// Refusing counterpart of [`AwaitSubAgents`] on sub-agents so their
/// `codemode` tool catalog stays byte-identical to main's (ADR 0022).
pub struct RefusingAwaitSubAgents {
    parameters: Value,
    refusal: String,
}

impl RefusingAwaitSubAgents {
    pub fn with_policy(policy: &SubAgentConfig) -> Self {
        Self {
            parameters: await_subagents_parameters(),
            refusal: policy.only_main_spawns.clone(),
        }
    }
}

#[async_trait]
impl AgentTool for RefusingAwaitSubAgents {
    fn name(&self) -> &str {
        AWAIT_SUBAGENTS
    }

    fn description(&self) -> &str {
        await_subagents_description()
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        heiko_agent::tool::Exposure::Nested
    }

    async fn call(
        &self,
        _args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Err(self.refusal.clone().into())
    }
}

/// Tool name for non-blocking sub-agent status polling inside `codemode`.
pub const POLL_SUBAGENTS: &str = "poll_subagents";
/// Tool name for mid-flight sub-agent steering inside `codemode`.
pub const STEER_SUBAGENT: &str = "steer_subagent";
/// Tool name for early sub-agent cancellation inside `codemode`.
pub const STOP_SUBAGENT: &str = "stop_subagent";
/// Tool name for resuming a finished or stopped sub-agent inside `codemode`.
pub const RESUME_SUBAGENT: &str = "resume_subagent";

fn poll_subagents_description() -> &'static str {
    "Non-blocking status check for spawned sub-agents (`running`, `ending`, \
     `kept`, `done`, `failed`, `stopped`, `retained`, or `unknown`). Omit \
     `run_ids` to poll all known sub-agents. Does not take ownership; pair \
     with reading `.heiko/crew/<id>/context.md`, `tools.steer_subagent`, \
     `tools.resume_subagent`, `tools.stop_subagent`, and `tools.await_subagents`."
}

fn poll_subagents_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "run_ids": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Optional list of sub-agent run IDs to poll; omits to poll all tracked sub-agents."
            }
        },
        "additionalProperties": false
    })
}

fn steer_subagent_description() -> &'static str {
    "Send a live steering instruction to a currently running sub-agent \
     owned by this parent run without restarting it. Returns \
     `{ run_id, steered }` on success, or errors if unknown, owned by \
     another parent, or already finished (use `resume_subagent` instead)."
}

fn steer_subagent_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "run_id": {
                "type": "string",
                "description": "Running sub-agent run ID returned by `tools.spawn`."
            },
            "message": {
                "type": "string",
                "description": "Steering instruction to inject into the sub-agent's active run."
            }
        },
        "required": ["run_id", "message"],
        "additionalProperties": false
    })
}

fn resume_subagent_description() -> &'static str {
    "Continue a finished or stopped sub-agent owned by this parent run with \
     a follow-up message, resuming its existing conversation and workspace. \
     Returns `{ run_id, resumed, land, crew_mirror }` on success, or errors \
     if unknown, owned by another parent, or still running (use \
     `steer_subagent` instead)."
}

fn resume_subagent_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "run_id": {
                "type": "string",
                "description": "Finished or stopped sub-agent run ID returned by `tools.spawn`."
            },
            "message": {
                "type": "string",
                "description": "Follow-up task or instruction to continue the sub-agent's conversation."
            }
        },
        "required": ["run_id", "message"],
        "additionalProperties": false
    })
}

fn stop_subagent_description() -> &'static str {
    "Stop a running sub-agent early and drop its uncommitted work. Returns \
     `{ run_id, stopped }`. Use to prune doomed branches early."
}

fn stop_subagent_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "run_id": {
                "type": "string",
                "description": "Sub-agent run ID returned by `tools.spawn`."
            }
        },
        "required": ["run_id"],
        "additionalProperties": false
    })
}

fn poll_entry_json(agents: &SubAgents, run_id: &RunId) -> Value {
    let crew_mirror = crew_mirror_path(&run_id.0);
    let title = agents.title(run_id);
    let Some(state) = agents.state(run_id) else {
        return json!({
            "run_id": run_id.0.as_ref(),
            "title": title,
            "status": "unknown",
            "taken": false,
            "will_land": false,
            "crew_mirror": crew_mirror,
        });
    };
    let taken = matches!(state, State::Taken { .. });
    match state {
        State::Reading { .. } => json!({
            "run_id": run_id.0.as_ref(),
            "title": title,
            "status": "running",
            "taken": false,
            "will_land": false,
            "crew_mirror": crew_mirror,
        }),
        State::Ending { .. } | State::Checking { .. } => json!({
            "run_id": run_id.0.as_ref(),
            "title": title,
            "status": "ending",
            "taken": false,
            "will_land": false,
            "crew_mirror": crew_mirror,
        }),
        State::Ended { ending, .. } | State::Taken { ending, .. } => {
            match ending {
                Ending::Kept {
                    text,
                    limit,
                    changes,
                } => json!({
                    "run_id": run_id.0.as_ref(),
                    "title": title,
                    "status": "kept",
                    "text": text,
                    "changes": changes,
                    "limit": limit.map(|l| l.name()),
                    "error": Value::Null,
                    "will_land": false,
                    "taken": taken,
                    "crew_mirror": crew_mirror,
                }),
                Ending::Done { text, limit } => json!({
                    "run_id": run_id.0.as_ref(),
                    "title": title,
                    "status": "done",
                    "text": text,
                    "changes": Vec::<String>::new(),
                    "limit": limit.map(|l| l.name()),
                    "error": Value::Null,
                    "will_land": true,
                    "taken": taken,
                    "crew_mirror": crew_mirror,
                }),
                Ending::Failed { error } => json!({
                    "run_id": run_id.0.as_ref(),
                    "title": title,
                    "status": "failed",
                    "text": "",
                    "changes": Vec::<String>::new(),
                    "limit": Value::Null,
                    "error": error,
                    "will_land": false,
                    "taken": taken,
                    "crew_mirror": crew_mirror,
                }),
                Ending::Stopped => json!({
                    "run_id": run_id.0.as_ref(),
                    "title": title,
                    "status": "stopped",
                    "text": "",
                    "changes": Vec::<String>::new(),
                    "limit": Value::Null,
                    "error": Value::Null,
                    "will_land": false,
                    "taken": taken,
                    "crew_mirror": crew_mirror,
                }),
                Ending::Retained { error, workspace } => json!({
                    "run_id": run_id.0.as_ref(),
                    "title": title,
                    "status": "retained",
                    "text": "",
                    "changes": Vec::<String>::new(),
                    "limit": Value::Null,
                    "error": format!(
                        "{error} (workspace retained at {})",
                        workspace.display()
                    ),
                    "will_land": false,
                    "taken": taken,
                    "crew_mirror": crew_mirror,
                }),
            }
        }
    }
}

/// Non-blocking sub-agent status polling for `codemode` supervisor loops
/// (`Exposure::Nested`).
pub struct PollSubAgents {
    agents: SubAgents,
    parameters: Value,
}

impl PollSubAgents {
    pub fn new(agents: SubAgents) -> Self {
        Self {
            agents,
            parameters: poll_subagents_parameters(),
        }
    }
}

#[async_trait]
impl AgentTool for PollSubAgents {
    fn name(&self) -> &str {
        POLL_SUBAGENTS
    }

    fn description(&self) -> &str {
        poll_subagents_description()
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        heiko_agent::tool::Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let run_ids: Vec<RunId> = match args.get("run_ids") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|v| v.as_str().map(str::trim))
                .filter(|s| !s.is_empty())
                .map(|s| RunId(s.into()))
                .collect(),
            Some(Value::Null) | None => self.agents.with(|children| {
                children.iter().map(|c| c.run.clone()).collect()
            }),
            Some(_) => {
                return Err("run_ids must be an array of strings".into());
            }
        };
        let results: Vec<Value> = run_ids
            .iter()
            .map(|id| poll_entry_json(&self.agents, id))
            .collect();
        let running = results
            .iter()
            .filter(|r| {
                matches!(r["status"].as_str(), Some("running" | "ending"))
            })
            .count();
        let body = json!({
            "results": results,
            "running": running,
        });
        let summary = format!(
            "Polled {} sub-agent(s) ({running} running).",
            run_ids.len()
        );
        Ok(ToolOutput {
            structured: Some(body),
            ..ToolOutput::text(summary)
        })
    }
}

/// Mid-flight steering for a running sub-agent inside `codemode`
/// (`Exposure::Nested`).
pub struct SteerSubAgent {
    agents: SubAgents,
    parameters: Value,
}

impl SteerSubAgent {
    pub fn new(agents: SubAgents) -> Self {
        Self {
            agents,
            parameters: steer_subagent_parameters(),
        }
    }
}

#[async_trait]
impl AgentTool for SteerSubAgent {
    fn name(&self) -> &str {
        STEER_SUBAGENT
    }

    fn description(&self) -> &str {
        steer_subagent_description()
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        heiko_agent::tool::Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let run_id = args["run_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ToolError::from("run_id must be a non-empty string")
            })?;
        let message = args["message"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ToolError::from("message must be a non-empty string")
            })?;
        let id = RunId(run_id.into());
        self.agents
            .steer_child(&ctx.run, &id, message)
            .map_err(|err| err.into_tool_error(run_id))?;
        let body = json!({
            "run_id": run_id,
            "steered": true,
        });
        Ok(ToolOutput {
            structured: Some(body),
            ..ToolOutput::text(format!("Steered sub-agent {run_id}."))
        })
    }
}

/// Continues a finished or stopped sub-agent owned by the calling parent run
/// with a follow-up prompt (`Exposure::Nested`).
pub struct ResumeSubAgent {
    agents: SubAgents,
    child: ChildAgent,
    parameters: Value,
    max_running: usize,
}

impl ResumeSubAgent {
    pub fn new(
        agents: SubAgents,
        child: impl Fn(Arc<dyn RunWorkspace>, &ChildModel) -> ChildFuture
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self::with_policy(agents, &SubAgentConfig::default(), child)
    }

    pub fn with_policy(
        agents: SubAgents,
        policy: &SubAgentConfig,
        child: impl Fn(Arc<dyn RunWorkspace>, &ChildModel) -> ChildFuture
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            agents,
            child: Arc::new(child),
            parameters: resume_subagent_parameters(),
            max_running: policy.effective_max_running(),
        }
    }
}

#[async_trait]
impl AgentTool for ResumeSubAgent {
    fn name(&self) -> &str {
        RESUME_SUBAGENT
    }

    fn description(&self) -> &str {
        resume_subagent_description()
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        heiko_agent::tool::Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let run_id = args["run_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ToolError::from("run_id must be a non-empty string")
            })?;
        let message = args["message"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ToolError::from("message must be a non-empty string")
            })?;
        let id = RunId(run_id.into());
        let resume_ctx = self
            .agents
            .prepare_resume(&ctx.run, &id)
            .map_err(|err| err.into_tool_error(run_id))?;
        let Some(slot) = self.agents.slot() else {
            return Err(format!(
                "{} sub-agents are running already, the most at \
                 once: wait for one to finish before resuming `{run_id}`.",
                self.max_running
            )
            .into());
        };
        let agent =
            (self.child)(resume_ctx.workspace.clone(), &resume_ctx.model)
                .await?;
        let run = agent
            .as_tool(RESUME_SUBAGENT, "")
            .resume(&id, message.to_owned(), &ctx)
            .map_err(|error| ToolError::from(error.to_string()))?;
        let land = resume_ctx.land;
        self.agents
            .follow_resumed(&ctx.run, run, resume_ctx, slot)
            .map_err(|err| err.into_tool_error(run_id))?;
        let crew_mirror = crew_mirror_path(run_id);
        let lands = if land {
            "its commits land on yours"
        } else {
            "heiko reports its commits, kept beside yours"
        };
        Ok(ToolOutput {
            details: Some(json!({ "run": run_id })),
            structured: Some(json!({
                "run_id": run_id,
                "resumed": true,
                "land": land,
                "crew_mirror": crew_mirror,
            })),
            ..ToolOutput::text(format!(
                "Resumed sub-agent {run_id}. When it finishes, {lands} and \
                 heiko reports its updated result."
            ))
        })
    }
}

/// Early cancellation for a running sub-agent inside `codemode`
/// (`Exposure::Nested`).
pub struct StopSubAgent {
    agents: SubAgents,
    parameters: Value,
}

impl StopSubAgent {
    pub fn new(agents: SubAgents) -> Self {
        Self {
            agents,
            parameters: stop_subagent_parameters(),
        }
    }
}

#[async_trait]
impl AgentTool for StopSubAgent {
    fn name(&self) -> &str {
        STOP_SUBAGENT
    }

    fn description(&self) -> &str {
        stop_subagent_description()
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        heiko_agent::tool::Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let run_id = args["run_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ToolError::from("run_id must be a non-empty string")
            })?;
        let id = RunId(run_id.into());
        let stopped = self.agents.stop(&id);
        let body = json!({
            "run_id": run_id,
            "stopped": stopped,
        });
        let text = if stopped {
            format!("Stopped sub-agent {run_id}.")
        } else {
            format!("Sub-agent {run_id} was not running or already checking.")
        };
        Ok(ToolOutput {
            structured: Some(body),
            ..ToolOutput::text(text)
        })
    }
}

/// Refusing counterpart of a nested sub-agent control tool so sub-agents'
/// `codemode` tool catalog stays byte-identical to main's (ADR 0022).
pub struct RefusingNestedSubAgentTool {
    name: &'static str,
    description: &'static str,
    parameters: Value,
    refusal: String,
}

impl RefusingNestedSubAgentTool {
    pub fn poll(policy: &SubAgentConfig) -> Self {
        Self {
            name: POLL_SUBAGENTS,
            description: poll_subagents_description(),
            parameters: poll_subagents_parameters(),
            refusal: policy.only_main_spawns.clone(),
        }
    }

    pub fn steer(policy: &SubAgentConfig) -> Self {
        Self {
            name: STEER_SUBAGENT,
            description: steer_subagent_description(),
            parameters: steer_subagent_parameters(),
            refusal: policy.only_main_spawns.clone(),
        }
    }

    pub fn stop(policy: &SubAgentConfig) -> Self {
        Self {
            name: STOP_SUBAGENT,
            description: stop_subagent_description(),
            parameters: stop_subagent_parameters(),
            refusal: policy.only_main_spawns.clone(),
        }
    }

    pub fn resume(policy: &SubAgentConfig) -> Self {
        Self {
            name: RESUME_SUBAGENT,
            description: resume_subagent_description(),
            parameters: resume_subagent_parameters(),
            refusal: policy.only_main_spawns.clone(),
        }
    }
}

/// Refusing counterpart of [`SteerSubAgent`] on child sub-agents so their
/// tool catalog stays byte-identical to their parent's (ADR 0022).
pub struct RefusingSteerSubagent {
    inner: RefusingNestedSubAgentTool,
}

impl RefusingSteerSubagent {
    pub fn with_policy(policy: &SubAgentConfig) -> Self {
        Self {
            inner: RefusingNestedSubAgentTool::steer(policy),
        }
    }
}

#[async_trait]
impl AgentTool for RefusingSteerSubagent {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn parameters(&self) -> &Value {
        self.inner.parameters()
    }

    fn execution_mode(&self) -> ExecutionMode {
        self.inner.execution_mode()
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        self.inner.exposure()
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        self.inner.call(args, ctx).await
    }
}

/// Refusing counterpart of [`ResumeSubAgent`] on child sub-agents so their
/// tool catalog stays byte-identical to their parent's (ADR 0022).
pub struct RefusingResumeSubagent {
    inner: RefusingNestedSubAgentTool,
}

impl RefusingResumeSubagent {
    pub fn with_policy(policy: &SubAgentConfig) -> Self {
        Self {
            inner: RefusingNestedSubAgentTool::resume(policy),
        }
    }
}

#[async_trait]
impl AgentTool for RefusingResumeSubagent {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn parameters(&self) -> &Value {
        self.inner.parameters()
    }

    fn execution_mode(&self) -> ExecutionMode {
        self.inner.execution_mode()
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        self.inner.exposure()
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        self.inner.call(args, ctx).await
    }
}

#[async_trait]
impl AgentTool for RefusingNestedSubAgentTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        self.description
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        heiko_agent::tool::Exposure::Nested
    }

    async fn call(
        &self,
        _args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Err(self.refusal.clone().into())
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    /// Where the model says the sub-agent is.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Phase {
        Reading,
        Ending,
        Checking,
        Ended,
        Taken,
    }

    /// A sub-agent's life against a model of it: its run ends (with or
    /// without its `RunEnd` seen first), its work is checked and settles,
    /// while the person stops it and the host takes it at any point.
    struct Model {
        life: StateMachine<Life>,
        phase: Phase,
        /// A stop was heard.
        heard: bool,
        /// How it ended, once it did.
        ending: Option<Ending>,
    }

    impl Model {
        fn tell(&mut self, event: &Event) -> Answer {
            let mut answer = Answer::default();
            self.life.handle_with_context(event, &mut answer);
            answer
        }
    }

    #[hegel::state_machine]
    impl Model {
        /// The person stops it: heard until its work is checked, and the
        /// run is cancelled only while it still reads.
        #[rule(weight = 3)]
        fn stop(&mut self, _tc: TestCase) {
            let answer = self.tell(&Event::Stop);
            let in_time = matches!(self.phase, Phase::Reading | Phase::Ending);
            assert_eq!(answer.stopped, in_time, "a stop at {:?}", self.phase);
            assert_eq!(answer.cancel, self.phase == Phase::Reading);
            self.heard |= in_time;
        }

        #[rule]
        fn run_end(&mut self, tc: TestCase) {
            if self.phase != Phase::Reading {
                tc.reject();
            }
            self.tell(&Event::RunEnd);
            self.phase = Phase::Ending;
        }

        /// Its run comes out, its `RunEnd` seen or not.
        #[rule]
        fn outcome(&mut self, tc: TestCase) {
            if !matches!(self.phase, Phase::Reading | Phase::Ending) {
                tc.reject();
            }
            self.tell(&Event::Outcome);
            self.phase = Phase::Checking;
            // The check sees every stop that was heard.
            assert!(
                matches!(
                    self.life.state(),
                    State::Checking { stopped } if *stopped == self.heard
                ),
                "{:?}",
                self.life.state()
            );
        }

        #[rule]
        fn settled(&mut self, tc: TestCase) {
            if self.phase != Phase::Checking {
                tc.reject();
            }
            let ending = if self.heard {
                Ending::Stopped
            } else {
                Ending::Done {
                    text: tc.draw(gs::text().max_size(4)),
                    limit: None,
                }
            };
            self.tell(&Event::Settled(ending.clone(), None));
            self.ending = Some(ending);
            self.phase = Phase::Ended;
        }

        /// The host takes it: one taker gets its ending, once it ended.
        #[rule(weight = 2)]
        fn take(&mut self, _tc: TestCase) {
            let taken = self.tell(&Event::Take).taken;
            let want = match (self.phase, &self.ending) {
                (Phase::Ended, Some(ending)) => Taken::Now(ending.clone()),
                (Phase::Taken, Some(ending)) => Taken::Before(ending.clone()),
                _ => Taken::Running,
            };
            assert_eq!(taken, Some(want));
            if self.phase == Phase::Ended {
                self.phase = Phase::Taken;
            }
        }

        /// The parent resumes it once it ended or was taken.
        #[rule]
        fn resume(&mut self, _tc: TestCase) {
            let answer = self.tell(&Event::Resume);
            let can_resume = matches!(self.phase, Phase::Ended | Phase::Taken);
            assert_eq!(
                answer.resumed, can_resume,
                "resume at {:?}",
                self.phase
            );
            if can_resume {
                self.phase = Phase::Reading;
                self.heard = false;
                self.ending = None;
            }
        }

        #[invariant(always_run)]
        fn the_life_is_the_model(&self, _tc: TestCase) {
            let state = self.life.state();
            let phase = match state {
                State::Reading { .. } => Phase::Reading,
                State::Ending { .. } => Phase::Ending,
                State::Checking { .. } => Phase::Checking,
                State::Ended { .. } => Phase::Ended,
                State::Taken { .. } => Phase::Taken,
            };
            assert_eq!(phase, self.phase);
            assert_eq!(
                state.is_running(),
                matches!(
                    self.phase,
                    Phase::Reading | Phase::Ending | Phase::Checking
                )
            );
            assert_eq!(state.outcome(), self.ending.as_ref());
        }
    }

    #[hegel::test(test_cases = 500)]
    fn a_sub_agents_life_keeps_to_its_model(tc: TestCase) {
        let model = Model {
            life: Life.state_machine(),
            phase: Phase::Reading,
            heard: false,
            ending: None,
        };
        hegel::stateful::machine(model).steps(20).run(tc);
    }

    /// Stop after the `RunEnd`, before the work is checked: heard, and
    /// the check drops the work; the run is not cancelled again.
    #[test]
    fn a_stop_after_the_run_end_is_heard_by_the_check() {
        let mut life = Life.state_machine();
        life.handle_with_context(&Event::RunEnd, &mut Answer::default());
        let mut answer = Answer::default();
        life.handle_with_context(&Event::Stop, &mut answer);
        assert!(answer.stopped && !answer.cancel, "{answer:?}");
        life.handle_with_context(&Event::Outcome, &mut Answer::default());
        assert!(matches!(life.state(), State::Checking { stopped: true }));
    }

    /// Stop while the work is checked is too late, and says so.
    #[test]
    fn a_stop_while_the_work_is_checked_stops_nothing() {
        let mut life = Life.state_machine();
        life.handle_with_context(&Event::Outcome, &mut Answer::default());
        let mut answer = Answer::default();
        life.handle_with_context(&Event::Stop, &mut answer);
        assert!(!answer.stopped && !answer.cancel, "{answer:?}");
        assert!(matches!(life.state(), State::Checking { stopped: false }));
    }

    #[test]
    fn spawn_and_refusing_spawn_are_direct() {
        use heiko_agent::tool::{AgentTool as _, Exposure};
        let notes = SpawnNotes {
            commit_first: "commit first".into(),
            kept: "kept".into(),
        };
        let refused = RefusingSpawn::new(&notes, &[]);
        assert_eq!(refused.exposure(), Exposure::Direct);
    }

    #[test]
    fn await_subagents_and_refusing_counterpart_match_schema_and_exposure() {
        use heiko_agent::tool::{AgentTool as _, Exposure};
        let agents = SubAgents::default();
        let await_tool = AwaitSubAgents::new(agents);
        let refused =
            RefusingAwaitSubAgents::with_policy(&SubAgentConfig::default());
        assert_eq!(await_tool.name(), refused.name());
        assert_eq!(await_tool.description(), refused.description());
        assert_eq!(await_tool.parameters(), refused.parameters());
        assert_eq!(await_tool.exposure(), Exposure::Nested);
        assert_eq!(refused.exposure(), Exposure::Nested);
    }

    fn insert_child(agents: &SubAgents, id: &str) -> RunId {
        insert_child_under(agents, "parent-main", id)
    }

    fn insert_child_under(agents: &SubAgents, parent: &str, id: &str) -> RunId {
        let run = RunId(id.into());
        let control = heiko_agent::agent::RunControl::detached(run.clone());
        agents.with(|children| {
            children.push(Child {
                parent: RunId(parent.into()),
                run: run.clone(),
                title: Some(format!("task-{id}")),
                task: format!("do {id}"),
                control,
                life: Life.state_machine(),
                resume: None,
            });
        });
        run
    }

    fn ctx_for(run: &str) -> ToolCtx {
        let mut ctx = ToolCtx::detached();
        ctx.run = RunId(run.into());
        ctx
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn await_subagents_takes_kept_and_failed_but_leaves_done_for_landing()
    {
        let agents = SubAgents::default();
        let kept_id = insert_child(&agents, "sub-kept");
        let done_id = insert_child(&agents, "sub-done");
        let failed_id = insert_child(&agents, "sub-fail");

        let settle_as = |id: &RunId, ending: Ending| {
            agents.tell(id, &Event::Outcome);
            agents.tell(id, &Event::Settled(ending, None));
            agents.0.changed.send_modify(|n| *n += 1);
        };
        settle_as(
            &kept_id,
            Ending::Kept {
                text: "winner".into(),
                limit: None,
                changes: vec!["kabc123".into()],
            },
        );
        settle_as(
            &done_id,
            Ending::Done {
                text: "land me".into(),
                limit: None,
            },
        );
        settle_as(
            &failed_id,
            Ending::Failed {
                error: "boom".into(),
            },
        );

        let tool = AwaitSubAgents::new(agents.clone());
        let out = tool
            .call(
                json!({ "run_ids": ["sub-kept", "sub-done", "sub-fail", "missing"] }),
                ToolCtx::detached(),
            )
            .await
            .expect("await_subagents succeeds");
        let results = out
            .structured
            .expect("structured output")
            .get("results")
            .and_then(Value::as_array)
            .cloned()
            .expect("results array");
        assert_eq!(results.len(), 4);

        assert_eq!(results[0]["run_id"], "sub-kept");
        assert_eq!(results[0]["status"], "kept");
        assert_eq!(results[0]["text"], "winner");
        assert_eq!(results[0]["changes"], json!(["kabc123"]));
        assert_eq!(results[0]["will_land"], false);
        assert_eq!(
            results[0]["crew_mirror"],
            ".heiko/crew/sub-kept/context.md"
        );
        assert_eq!(agents.taken(&kept_id), Some(true));

        assert_eq!(results[1]["run_id"], "sub-done");
        assert_eq!(results[1]["status"], "done");
        assert_eq!(results[1]["text"], "land me");
        assert_eq!(results[1]["will_land"], true);
        assert_eq!(agents.taken(&done_id), Some(false));

        assert_eq!(results[2]["run_id"], "sub-fail");
        assert_eq!(results[2]["status"], "failed");
        assert_eq!(results[2]["error"], "boom");
        assert_eq!(agents.taken(&failed_id), Some(true));

        assert_eq!(results[3]["run_id"], "missing");
        assert_eq!(results[3]["status"], "unknown");
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn await_subagents_respects_timeout_and_refusing_variant_errors() {
        let agents = SubAgents::default();
        let _slow = insert_child(&agents, "sub-slow");
        let tool = AwaitSubAgents::new(agents);
        let out = tool
            .call(
                json!({ "run_ids": ["sub-slow"], "timeout_ms": 15 }),
                ToolCtx::detached(),
            )
            .await
            .expect("timeout returns structured status");
        let results = out.structured.unwrap()["results"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(results[0]["status"], "timeout");

        let refused =
            RefusingAwaitSubAgents::with_policy(&SubAgentConfig::default());
        let err = refused
            .call(json!({ "run_ids": ["sub-slow"] }), ToolCtx::detached())
            .await
            .expect_err("sub-agent cannot await");
        assert!(!err.to_string().is_empty());
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn poll_steer_and_stop_subagents_work_and_match_refusing_schemas() {
        use heiko_agent::tool::{AgentTool as _, Exposure};
        let agents = SubAgents::default();
        let running_id = insert_child(&agents, "sub-run");
        let kept_id = insert_child(&agents, "sub-kept");
        agents.tell(&kept_id, &Event::Outcome);
        agents.tell(
            &kept_id,
            &Event::Settled(
                Ending::Kept {
                    text: "done".into(),
                    limit: None,
                    changes: vec!["k99".into()],
                },
                None,
            ),
        );

        let poll = PollSubAgents::new(agents.clone());
        let steer = SteerSubAgent::new(agents.clone());
        let stop = StopSubAgent::new(agents.clone());
        let policy = SubAgentConfig::default();

        for (live, refused) in [
            (
                &poll as &dyn AgentTool,
                RefusingNestedSubAgentTool::poll(&policy),
            ),
            (&steer, RefusingNestedSubAgentTool::steer(&policy)),
            (&stop, RefusingNestedSubAgentTool::stop(&policy)),
        ] {
            assert_eq!(live.name(), refused.name());
            assert_eq!(live.description(), refused.description());
            assert_eq!(live.parameters(), refused.parameters());
            assert_eq!(live.exposure(), Exposure::Nested);
            assert_eq!(refused.exposure(), Exposure::Nested);
            assert!(
                refused.call(json!({}), ToolCtx::detached()).await.is_err()
            );
        }

        // Poll all without taking ownership.
        let polled = poll
            .call(json!({}), ToolCtx::detached())
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(polled["running"], 1);
        assert_eq!(polled["results"][0]["status"], "running");
        assert_eq!(polled["results"][1]["status"], "kept");
        assert_eq!(polled["results"][1]["taken"], false);
        assert_eq!(agents.taken(&kept_id), Some(false));

        // Steer running succeeds for owning parent; finished errors with
        // structured output hinting `resume_subagent`.
        let steered = steer
            .call(
                json!({ "run_id": "sub-run", "message": "focus on perf" }),
                ctx_for("parent-main"),
            )
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(steered["steered"], true);
        let not_steered_err = steer
            .call(
                json!({ "run_id": "sub-kept", "message": "too late" }),
                ctx_for("parent-main"),
            )
            .await
            .expect_err("steering finished child must error");
        assert!(
            not_steered_err.to_string().contains("resume_subagent"),
            "error should hint resume_subagent: {not_steered_err}"
        );
        match not_steered_err {
            ToolError::Output(out) => {
                let body = out.structured.expect("structured error body");
                assert_eq!(body["steered"], false);
                assert_eq!(body["error_code"], "already_finished");
            }
            other => panic!("expected ToolError::Output, got {other:?}"),
        }

        // Stop running succeeds; second stop on checking/ended returns false.
        let stopped = stop
            .call(json!({ "run_id": "sub-run" }), ToolCtx::detached())
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(stopped["stopped"], true);
        agents.tell(&running_id, &Event::Outcome);
        let stopped_again = stop
            .call(json!({ "run_id": "sub-run" }), ToolCtx::detached())
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(stopped_again["stopped"], false);
    }

    #[hegel::test(test_cases = 100)]
    fn prune_taken_caps_taken_children_and_never_drops_active_ones(
        tc: TestCase,
    ) {
        let total =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(120));
        let mut items: Vec<(usize, bool)> = Vec::with_capacity(total);
        let mut active_ids = Vec::new();
        let mut taken_ids = Vec::new();
        for i in 0..total {
            let is_taken = tc.draw(gs::booleans());
            if is_taken {
                taken_ids.push(i);
            } else {
                active_ids.push(i);
            }
            items.push((i, is_taken));
        }
        prune_taken_by(&mut items, |(_, taken)| *taken);

        let kept_taken: Vec<_> = items
            .iter()
            .filter(|(_, taken)| *taken)
            .map(|(id, _)| *id)
            .collect();
        let kept_active: Vec<_> = items
            .iter()
            .filter(|(_, taken)| !*taken)
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(kept_active, active_ids, "must never prune active children");
        assert!(kept_taken.len() <= MAX_TAKEN);
        let expect_taken_start = taken_ids.len().saturating_sub(MAX_TAKEN);
        assert_eq!(kept_taken, &taken_ids[expect_taken_start..]);
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn intercom_and_refusing_counterpart_match_schema_and_exposure() {
        use heiko_agent::tool::{AgentTool as _, Exposure};
        let agents = SubAgents::default();
        let live = IntercomTool::new(agents.clone(), agents.intercom());
        let refused = RefusingIntercom::new();

        assert_eq!(live.name(), INTERCOM);
        assert_eq!(live.name(), refused.name());
        assert_eq!(live.description(), refused.description());
        assert_eq!(live.parameters(), refused.parameters());
        assert_eq!(live.execution_mode(), refused.execution_mode());
        assert_eq!(live.exposure(), Exposure::Direct);
        assert_eq!(refused.exposure(), Exposure::Direct);

        let err = refused
            .call(json!({ "action": "list" }), ctx_for("parent-main"))
            .await
            .expect_err("main run cannot call RefusingIntercom");
        assert!(!err.to_string().is_empty());
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn intercom_siblings_list_send_and_read_with_cursor_advancement() {
        let agents = SubAgents::default();
        let _sub_a = insert_child_under(&agents, "parent-1", "sub-a");
        let _sub_b = insert_child_under(&agents, "parent-1", "sub-b");
        let tool = IntercomTool::new(agents.clone(), agents.intercom());

        // sub-a lists siblings and sees sub-b.
        let list_a = tool
            .call(json!({ "action": "list" }), ctx_for("sub-a"))
            .await
            .expect("list succeeds")
            .structured
            .unwrap();
        assert_eq!(list_a["self_run_id"], "sub-a");
        assert_eq!(list_a["unread_count"], 0);
        let siblings = list_a["siblings"].as_array().unwrap();
        assert_eq!(siblings.len(), 1);
        assert_eq!(siblings[0]["run_id"], "sub-b");
        assert_eq!(siblings[0]["title"], "task-sub-b");
        assert_eq!(siblings[0]["task"], "do sub-b");
        assert_eq!(siblings[0]["status"], "running");
        assert_eq!(siblings[0]["unread_count"], 0);

        // sub-a sends a broadcast ("all") and a targeted message to sub-b.
        let sent_all = tool
            .call(
                json!({
                    "action": "send",
                    "to": "all",
                    "message": "I am editing auth.rs"
                }),
                ctx_for("sub-a"),
            )
            .await
            .expect("broadcast succeeds")
            .structured
            .unwrap();
        assert_eq!(sent_all["seq"], 1);
        assert_eq!(sent_all["to"], "all");
        assert_eq!(sent_all["truncated"], false);

        let sent_direct = tool
            .call(
                json!({
                    "action": "send",
                    "to": "sub-b",
                    "message": "Please keep Token::verify signature stable"
                }),
                ctx_for("sub-a"),
            )
            .await
            .expect("targeted send succeeds")
            .structured
            .unwrap();
        assert_eq!(sent_direct["seq"], 2);
        assert_eq!(sent_direct["to"], "sub-b");

        // sub-a does not see its own messages as unread; sub-b sees 2 unread.
        let list_b = tool
            .call(json!({ "action": "list" }), ctx_for("sub-b"))
            .await
            .expect("sub-b list succeeds")
            .structured
            .unwrap();
        assert_eq!(list_b["unread_count"], 2);
        assert_eq!(list_b["siblings"][0]["run_id"], "sub-a");
        assert_eq!(list_b["siblings"][0]["unread_count"], 0);

        // sub-b reads both messages in order and advances its cursor to 2.
        let read_b = tool
            .call(json!({ "action": "read" }), ctx_for("sub-b"))
            .await
            .expect("sub-b read succeeds")
            .structured
            .unwrap();
        assert_eq!(read_b["cursor"], 2);
        let msgs = read_b["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["seq"], 1);
        assert_eq!(msgs[0]["from"], "sub-a");
        assert_eq!(msgs[0]["to"], "all");
        assert_eq!(msgs[0]["message"], "I am editing auth.rs");
        assert_eq!(msgs[1]["seq"], 2);
        assert_eq!(msgs[1]["from"], "sub-a");
        assert_eq!(msgs[1]["to"], "sub-b");

        // Subsequent read with no new messages returns empty and keeps cursor.
        let read_b_again = tool
            .call(json!({ "action": "read" }), ctx_for("sub-b"))
            .await
            .expect("empty read succeeds")
            .structured
            .unwrap();
        assert_eq!(read_b_again["cursor"], 2);
        assert!(read_b_again["messages"].as_array().unwrap().is_empty());

        // Explicit since_seq replays matching messages without regressing cursor.
        let replay = tool
            .call(
                json!({ "action": "read", "since_seq": 1 }),
                ctx_for("sub-b"),
            )
            .await
            .expect("replay succeeds")
            .structured
            .unwrap();
        assert_eq!(replay["cursor"], 2);
        assert_eq!(replay["messages"].as_array().unwrap().len(), 1);
        assert_eq!(replay["messages"][0]["seq"], 2);

        // sub-b replies to sub-a; sub-a reads seq 3.
        let reply = tool
            .call(
                json!({
                    "action": "send",
                    "to": "sub-a",
                    "message": "Ack, leaving Token::verify untouched"
                }),
                ctx_for("sub-b"),
            )
            .await
            .expect("reply succeeds")
            .structured
            .unwrap();
        assert_eq!(reply["seq"], 3);

        let read_a = tool
            .call(json!({ "action": "read" }), ctx_for("sub-a"))
            .await
            .expect("sub-a read succeeds")
            .structured
            .unwrap();
        assert_eq!(read_a["cursor"], 3);
        let msgs_a = read_a["messages"].as_array().unwrap();
        assert_eq!(msgs_a.len(), 1);
        assert_eq!(msgs_a[0]["seq"], 3);
        assert_eq!(msgs_a[0]["from"], "sub-b");
        assert_eq!(msgs_a[0]["to"], "sub-a");
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn intercom_isolates_different_parent_runs() {
        let agents = SubAgents::default();
        let _a1 = insert_child_under(&agents, "parent-a", "sub-a1");
        let _a2 = insert_child_under(&agents, "parent-a", "sub-a2");
        let _b1 = insert_child_under(&agents, "parent-b", "sub-b1");
        let tool = IntercomTool::new(agents.clone(), agents.intercom());

        // sub-a1 broadcasts under parent-a.
        tool.call(
            json!({
                "action": "send",
                "to": "all",
                "message": "secret for parent-a"
            }),
            ctx_for("sub-a1"),
        )
        .await
        .expect("parent-a broadcast succeeds");

        // sub-b1 under parent-b sees no siblings and zero messages.
        let list_b1 = tool
            .call(json!({ "action": "list" }), ctx_for("sub-b1"))
            .await
            .expect("sub-b1 list succeeds")
            .structured
            .unwrap();
        assert!(list_b1["siblings"].as_array().unwrap().is_empty());
        assert_eq!(list_b1["unread_count"], 0);

        let read_b1 = tool
            .call(json!({ "action": "read" }), ctx_for("sub-b1"))
            .await
            .expect("sub-b1 read succeeds")
            .structured
            .unwrap();
        assert!(read_b1["messages"].as_array().unwrap().is_empty());

        // sub-b1 cannot send directly to sub-a1 across parent runs.
        let cross_err = tool
            .call(
                json!({
                    "action": "send",
                    "to": "sub-a1",
                    "message": "cross-parent probe"
                }),
                ctx_for("sub-b1"),
            )
            .await
            .expect_err("cross-parent send must fail");
        assert!(cross_err.to_string().contains("unknown sibling"));

        // Unregistered run (e.g. detached / main) cannot use IntercomTool.
        let unregistered_err = tool
            .call(json!({ "action": "list" }), ToolCtx::detached())
            .await
            .expect_err("unregistered run must fail");
        assert!(!unregistered_err.to_string().is_empty());
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn intercom_bounds_queue_and_truncates_long_messages() {
        let agents = SubAgents::default();
        let _a = insert_child_under(&agents, "parent-q", "sub-a");
        let _b = insert_child_under(&agents, "parent-q", "sub-b");
        let tool = IntercomTool::new(agents.clone(), agents.intercom());

        // Post more than MAX_INTERCOM_MESSAGES; only the newest 64 remain.
        let total = MAX_INTERCOM_MESSAGES + 10;
        for i in 1..=total {
            tool.call(
                json!({
                    "action": "send",
                    "to": "all",
                    "message": format!("msg-{i}")
                }),
                ctx_for("sub-a"),
            )
            .await
            .expect("send succeeds");
        }
        let read_b = tool
            .call(json!({ "action": "read" }), ctx_for("sub-b"))
            .await
            .expect("read succeeds")
            .structured
            .unwrap();
        let msgs = read_b["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), MAX_INTERCOM_MESSAGES);
        assert_eq!(msgs[0]["seq"], 11);
        assert_eq!(msgs[msgs.len() - 1]["seq"], total as u64);

        // Long multibyte message is truncated safely at a UTF-8 char boundary.
        let long_msg = "é".repeat(MAX_INTERCOM_MESSAGE_BYTES);
        let sent = tool
            .call(
                json!({
                    "action": "send",
                    "to": "sub-b",
                    "message": long_msg
                }),
                ctx_for("sub-a"),
            )
            .await
            .expect("long send succeeds")
            .structured
            .unwrap();
        assert_eq!(sent["truncated"], true);

        let read_long = tool
            .call(json!({ "action": "read" }), ctx_for("sub-b"))
            .await
            .expect("read long succeeds")
            .structured
            .unwrap();
        let body = read_long["messages"][0]["message"].as_str().unwrap();
        assert!(body.len() <= MAX_INTERCOM_MESSAGE_BYTES);
        assert!(!body.is_empty());
    }

    struct FakeWorkspace {
        name: String,
    }

    impl FakeWorkspace {
        fn new(name: impl Into<String>) -> Arc<Self> {
            Arc::new(Self { name: name.into() })
        }
    }

    type TestHostFuture<'a, T> =
        std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

    impl RunWorkspace for FakeWorkspace {
        fn name(&self) -> &str {
            &self.name
        }

        fn dir(&self) -> PathBuf {
            PathBuf::from(format!("/tmp/fake-ws-{}", self.name))
        }

        fn turns(&self) -> heiko_ui_plugin::host::TurnHooks {
            heiko_ui_plugin::host::TurnHooks::default()
        }

        fn agent_plugins(&self) -> Vec<Box<dyn heiko_agent::plugin::Plugin>> {
            Vec::new()
        }

        fn enter<'a>(
            &'a self,
            _repo: &'a str,
            _name: &'a str,
            _other: Arc<dyn RunWorkspace>,
        ) -> TestHostFuture<'a, anyhow::Result<()>> {
            Box::pin(async { Ok(()) })
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn conflicts(&self) -> TestHostFuture<'_, anyhow::Result<Vec<String>>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn fork_child(
            &self,
            name: String,
        ) -> TestHostFuture<
            '_,
            Result<heiko_ui_plugin::vcs::ChildWorkspace, String>,
        > {
            Box::pin(async move {
                Ok(heiko_ui_plugin::vcs::ChildWorkspace {
                    workspace: FakeWorkspace::new(name),
                    base: "base0000".to_owned(),
                })
            })
        }

        fn unlandable(&self) -> TestHostFuture<'_, Option<String>> {
            Box::pin(async { None })
        }

        fn keep_work<'a>(
            &'a self,
            _run: &'a RunId,
            _base: &'a str,
        ) -> TestHostFuture<'a, anyhow::Result<Vec<String>>> {
            Box::pin(async { Ok(vec!["k1".to_owned()]) })
        }

        fn drop_work<'a>(
            &'a self,
            _run: &'a RunId,
            _base: &'a str,
        ) -> TestHostFuture<'a, anyhow::Result<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[derive(Clone)]
    enum MockReply {
        Text(String),
        ToolCall {
            id: String,
            name: String,
            args: Value,
        },
    }

    #[derive(Clone)]
    struct MockLlm {
        replies: Arc<Mutex<std::collections::VecDeque<MockReply>>>,
        seen: Arc<Mutex<Vec<Vec<heiko_ai::message::Message>>>>,
    }

    impl MockLlm {
        fn new(replies: Vec<MockReply>) -> Self {
            Self {
                replies: Arc::new(Mutex::new(replies.into())),
                seen: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    struct MockSession {
        settings: heiko_ai::llm::Settings,
        replies: Arc<Mutex<std::collections::VecDeque<MockReply>>>,
        seen: Arc<Mutex<Vec<Vec<heiko_ai::message::Message>>>>,
    }

    impl heiko_ai::llm::Llm for MockLlm {
        fn open(
            &self,
            settings: heiko_ai::llm::Settings,
        ) -> futures_util::future::BoxFuture<
            'static,
            Result<Box<dyn heiko_ai::llm::LlmSession>, heiko_ai::llm::LlmError>,
        > {
            let replies = self.replies.clone();
            let seen = self.seen.clone();
            Box::pin(async move {
                Ok(Box::new(MockSession {
                    settings,
                    replies,
                    seen,
                }) as Box<dyn heiko_ai::llm::LlmSession>)
            })
        }
    }

    impl heiko_ai::llm::LlmSession for MockSession {
        fn settings(&self) -> &heiko_ai::llm::Settings {
            &self.settings
        }

        fn set_reasoning(&mut self, _effort: Option<ReasoningEffort>) {}

        fn respond(
            &mut self,
            transcript: &[heiko_ai::message::Message],
            timestamp: heiko_ai::message::Timestamp,
        ) -> heiko_ai::llm::EventStream {
            use heiko_ai::{
                event::{AssistantEvent, DoneReason},
                message::{TextContent, ToolCall, Usage},
            };
            self.seen
                .lock()
                .expect("not poisoned")
                .push(transcript.to_vec());
            let reply = self
                .replies
                .lock()
                .expect("not poisoned")
                .pop_front()
                .unwrap_or_else(|| MockReply::Text("ok".to_owned()));
            let model = self.settings.model.clone();
            let events = match reply {
                MockReply::Text(text) => vec![
                    AssistantEvent::Start {
                        model,
                        response_id: None,
                        timestamp,
                    },
                    AssistantEvent::TextStart { index: 0 },
                    AssistantEvent::TextDelta {
                        index: 0,
                        delta: text.clone(),
                    },
                    AssistantEvent::TextEnd {
                        index: 0,
                        content: TextContent {
                            text,
                            text_signature: None,
                        },
                    },
                    AssistantEvent::Done {
                        reason: DoneReason::Stop,
                        usage: Usage::default(),
                        response_id: None,
                    },
                ],
                MockReply::ToolCall { id, name, args } => vec![
                    AssistantEvent::Start {
                        model,
                        response_id: None,
                        timestamp,
                    },
                    AssistantEvent::ToolCallStart {
                        index: 0,
                        id: id.clone(),
                        name: name.clone(),
                    },
                    AssistantEvent::ToolCallEnd {
                        index: 0,
                        tool_call: ToolCall {
                            id,
                            name,
                            arguments: args
                                .as_object()
                                .cloned()
                                .unwrap_or_default(),
                            arguments_error: None,
                        },
                    },
                    AssistantEvent::Done {
                        reason: DoneReason::ToolUse,
                        usage: Usage::default(),
                        response_id: None,
                    },
                ],
            };
            Box::pin(futures_util::stream::iter(events))
        }
    }

    struct GateTool {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        parameters: Value,
    }

    #[async_trait]
    impl AgentTool for GateTool {
        fn name(&self) -> &str {
            "gate"
        }

        fn description(&self) -> &str {
            "Wait until test releases the gate."
        }

        fn parameters(&self) -> &Value {
            &self.parameters
        }

        async fn call(
            &self,
            _args: Value,
            _ctx: ToolCtx,
        ) -> Result<ToolOutput, ToolError> {
            self.entered.notify_one();
            self.release.notified().await;
            Ok(ToolOutput::text("gate released"))
        }
    }

    type DriveFuture = std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<ToolOutput, ToolError>>
                + Send,
        >,
    >;
    type DriveAction = Arc<dyn Fn(ToolCtx) -> DriveFuture + Send + Sync>;

    struct DriveSubAgentsTool {
        action: DriveAction,
        parameters: Value,
    }

    #[async_trait]
    impl AgentTool for DriveSubAgentsTool {
        fn name(&self) -> &str {
            "drive"
        }

        fn description(&self) -> &str {
            "Run test assertions with a real parent ToolCtx."
        }

        fn parameters(&self) -> &Value {
            &self.parameters
        }

        async fn call(
            &self,
            _args: Value,
            ctx: ToolCtx,
        ) -> Result<ToolOutput, ToolError> {
            (self.action)(ctx).await
        }
    }

    fn user_messages_in(
        transcript: &[heiko_ai::message::Message],
    ) -> Vec<String> {
        transcript
            .iter()
            .filter_map(|m| match m {
                heiko_ai::message::Message::User(u) => match &u.content {
                    heiko_ai::message::UserContent::Text(t) => Some(t.clone()),
                    heiko_ai::message::UserContent::Blocks(blocks) => {
                        Some(heiko_ai::message::text_of(blocks))
                    }
                },
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn steer_and_resume_refusing_counterparts_match_schema_and_exposure()
    {
        use heiko_agent::tool::{AgentTool as _, Exposure};
        let agents = SubAgents::default();
        let policy = SubAgentConfig::default();

        let steer = SteerSubAgent::new(agents.clone());
        let refused_steer = RefusingSteerSubagent::with_policy(&policy);
        let refused_steer_nested = RefusingNestedSubAgentTool::steer(&policy);

        for refused in [
            &refused_steer as &dyn AgentTool,
            &refused_steer_nested as &dyn AgentTool,
        ] {
            assert_eq!(steer.name(), STEER_SUBAGENT);
            assert_eq!(steer.name(), refused.name());
            assert_eq!(steer.description(), refused.description());
            assert_eq!(steer.parameters(), refused.parameters());
            assert_eq!(steer.execution_mode(), refused.execution_mode());
            assert_eq!(steer.exposure(), Exposure::Nested);
            assert_eq!(refused.exposure(), Exposure::Nested);
            assert!(refused.call(json!({}), ctx_for("child-1")).await.is_err());
        }

        let resume =
            ResumeSubAgent::with_policy(agents, &policy, |_ws, _model| {
                Box::pin(async {
                    Err(ToolError::from("unused in schema test"))
                })
            });
        let refused_resume = RefusingResumeSubagent::with_policy(&policy);
        let refused_resume_nested = RefusingNestedSubAgentTool::resume(&policy);

        for refused in [
            &refused_resume as &dyn AgentTool,
            &refused_resume_nested as &dyn AgentTool,
        ] {
            assert_eq!(resume.name(), RESUME_SUBAGENT);
            assert_eq!(resume.name(), refused.name());
            assert_eq!(resume.description(), refused.description());
            assert_eq!(resume.parameters(), refused.parameters());
            assert_eq!(resume.execution_mode(), refused.execution_mode());
            assert_eq!(resume.exposure(), Exposure::Nested);
            assert_eq!(refused.exposure(), Exposure::Nested);
            assert!(refused.call(json!({}), ctx_for("child-1")).await.is_err());
        }
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn steer_subagent_enforces_ownership_and_delivers_live_message() {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agents = SubAgents::default();
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());

        let child_llm = MockLlm::new(vec![
            MockReply::ToolCall {
                id: "tc-gate".into(),
                name: "gate".into(),
                args: json!({}),
            },
            MockReply::Text("steered final answer".into()),
        ]);
        let child_seen = child_llm.seen.clone();

        let entered_for_child = entered.clone();
        let release_for_child = release.clone();
        let child_factory: ChildAgent = Arc::new(move |_ws, _model| {
            let llm = child_llm.clone();
            let entered = entered_for_child.clone();
            let release = release_for_child.clone();
            Box::pin(async move {
                Ok(Agent::new(llm).model("test-model").tool(GateTool {
                    entered,
                    release,
                    parameters: json!({
                        "type": "object",
                        "properties": {},
                        "additionalProperties": false
                    }),
                }))
            })
        });

        let notes = SpawnNotes {
            commit_first: "commit".into(),
            kept: "kept".into(),
        };
        let spawn_factory = child_factory.clone();
        let spawn_tool = Arc::new(Spawn::new(
            FakeWorkspace::new("parent-ws"),
            agents.clone(),
            &notes,
            &[],
            move |ws, m| spawn_factory(ws, m),
        ));
        let steer_tool = Arc::new(SteerSubAgent::new(agents.clone()));

        let drive_agents = agents.clone();
        let drive = DriveSubAgentsTool {
            parameters: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            action: Arc::new(move |ctx| {
                let spawn_tool = spawn_tool.clone();
                let steer_tool = steer_tool.clone();
                let agents = drive_agents.clone();
                let entered = entered.clone();
                let release = release.clone();
                Box::pin(async move {
                    let spawned = spawn_tool
                        .call(
                            json!({
                                "task": "initial task",
                                "fresh": true,
                                "land": false,
                            }),
                            ctx.clone(),
                        )
                        .await?
                        .structured
                        .unwrap();
                    let child_id =
                        spawned["run_id"].as_str().unwrap().to_owned();
                    let child_run = RunId(child_id.as_str().into());

                    // Wait until child is mid-run inside GateTool.
                    entered.notified().await;

                    // Unknown run_id is rejected.
                    let unknown_err = steer_tool
                        .call(
                            json!({ "run_id": "nonexistent", "message": "hi" }),
                            ctx.clone(),
                        )
                        .await
                        .expect_err("unknown run must error");
                    match unknown_err {
                        ToolError::Output(out) => {
                            assert_eq!(
                                out.structured.unwrap()["error_code"],
                                "unknown_run"
                            );
                        }
                        other => panic!("unexpected error: {other:?}"),
                    }

                    // Cross-parent call is rejected.
                    let cross_err = steer_tool
                        .call(
                            json!({ "run_id": child_id, "message": "hijack" }),
                            ctx_for("other-parent"),
                        )
                        .await
                        .expect_err("cross-parent steer must error");
                    match cross_err {
                        ToolError::Output(out) => {
                            assert_eq!(
                                out.structured.unwrap()["error_code"],
                                "not_owner"
                            );
                        }
                        other => panic!("unexpected error: {other:?}"),
                    }

                    // Owning parent steers running child.
                    let ok = steer_tool
                        .call(
                            json!({
                                "run_id": child_id,
                                "message": "pivot to edge cases"
                            }),
                            ctx.clone(),
                        )
                        .await?
                        .structured
                        .unwrap();
                    assert_eq!(ok["steered"], true);

                    // Release the gate and wait for child to finish.
                    release.notify_one();
                    let ending =
                        agents.ended(&child_run).await.expect("child settles");
                    assert!(matches!(ending, Ending::Kept { .. }));

                    // Steering after finish errors and hints `resume_subagent`.
                    let finished_err = steer_tool
                        .call(
                            json!({ "run_id": child_id, "message": "too late" }),
                            ctx,
                        )
                        .await
                        .expect_err("finished child must reject steer");
                    assert!(
                        finished_err.to_string().contains("resume_subagent"),
                        "should hint resume_subagent: {finished_err}"
                    );
                    match finished_err {
                        ToolError::Output(out) => {
                            assert_eq!(
                                out.structured.unwrap()["error_code"],
                                "already_finished"
                            );
                        }
                        other => panic!("unexpected error: {other:?}"),
                    }

                    Ok(ToolOutput::text("done"))
                })
            }),
        };

        let parent_llm = MockLlm::new(vec![
            MockReply::ToolCall {
                id: "tc-drive".into(),
                name: "drive".into(),
                args: json!({}),
            },
            MockReply::Text("parent done".into()),
        ]);
        let parent = Agent::new(parent_llm).model("test-model").tool(drive);
        parent
            .start("run test", &store)
            .outcome()
            .await
            .expect("parent completes");

        let seen = child_seen.lock().expect("not poisoned");
        assert_eq!(seen.len(), 2, "child should have 2 LLM turns");
        let turn2_users = user_messages_in(&seen[1]);
        assert!(
            turn2_users
                .iter()
                .any(|m| m.contains("pivot to edge cases")),
            "steering message must arrive in child's transcript: {turn2_users:?}"
        );
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn resume_subagent_continues_completed_child_and_enforces_ownership_and_state()
     {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agents = SubAgents::default();
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());

        let child_llm = MockLlm::new(vec![
            // First run: pause on gate, then answer.
            MockReply::ToolCall {
                id: "tc-gate-1".into(),
                name: "gate".into(),
                args: json!({}),
            },
            MockReply::Text("first pass complete".into()),
            // Resumed run: answer follow-up.
            MockReply::Text("second pass complete".into()),
        ]);
        let child_seen = child_llm.seen.clone();
        let workspaces_seen: Arc<Mutex<Vec<String>>> = Arc::default();

        let entered_for_child = entered.clone();
        let release_for_child = release.clone();
        let ws_seen_for_child = workspaces_seen.clone();
        let child_factory: ChildAgent = Arc::new(move |ws, _model| {
            ws_seen_for_child
                .lock()
                .expect("not poisoned")
                .push(ws.name().to_owned());
            let llm = child_llm.clone();
            let entered = entered_for_child.clone();
            let release = release_for_child.clone();
            Box::pin(async move {
                Ok(Agent::new(llm).model("test-model").tool(GateTool {
                    entered,
                    release,
                    parameters: json!({
                        "type": "object",
                        "properties": {},
                        "additionalProperties": false
                    }),
                }))
            })
        });

        let notes = SpawnNotes {
            commit_first: "commit".into(),
            kept: "kept".into(),
        };
        let spawn_factory = child_factory.clone();
        let spawn_tool = Arc::new(Spawn::new(
            FakeWorkspace::new("parent-ws"),
            agents.clone(),
            &notes,
            &[],
            move |ws, m| spawn_factory(ws, m),
        ));
        let resume_factory = child_factory.clone();
        let resume_tool =
            Arc::new(ResumeSubAgent::new(agents.clone(), move |ws, m| {
                resume_factory(ws, m)
            }));

        let drive_agents = agents.clone();
        let drive = DriveSubAgentsTool {
            parameters: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            action: Arc::new(move |ctx| {
                let spawn_tool = spawn_tool.clone();
                let resume_tool = resume_tool.clone();
                let agents = drive_agents.clone();
                let entered = entered.clone();
                let release = release.clone();
                Box::pin(async move {
                    let spawned = spawn_tool
                        .call(
                            json!({
                                "task": "implement feature alpha",
                                "fresh": true,
                                "land": false,
                            }),
                            ctx.clone(),
                        )
                        .await?
                        .structured
                        .unwrap();
                    let child_id =
                        spawned["run_id"].as_str().unwrap().to_owned();
                    let child_run = RunId(child_id.as_str().into());

                    // Wait until child is running inside GateTool.
                    entered.notified().await;

                    // Resuming a still-running child errors and hints `steer_subagent`.
                    let running_err = resume_tool
                        .call(
                            json!({
                                "run_id": child_id,
                                "message": "not yet"
                            }),
                            ctx.clone(),
                        )
                        .await
                        .expect_err("resuming running child must error");
                    assert!(
                        running_err.to_string().contains("steer_subagent"),
                        "should hint steer_subagent: {running_err}"
                    );
                    match running_err {
                        ToolError::Output(out) => {
                            assert_eq!(
                                out.structured.unwrap()["error_code"],
                                "still_running"
                            );
                        }
                        other => panic!("unexpected error: {other:?}"),
                    }

                    // Release gate and wait for child to finish.
                    release.notify_one();
                    let first_ending = agents
                        .ended(&child_run)
                        .await
                        .expect("first run settles");
                    assert!(
                        matches!(
                            &first_ending,
                            Ending::Kept { text, .. } if text == "first pass complete"
                        ),
                        "unexpected first ending: {first_ending:?}"
                    );

                    // Unknown run_id is rejected.
                    let unknown_err = resume_tool
                        .call(
                            json!({
                                "run_id": "missing-child",
                                "message": "continue"
                            }),
                            ctx.clone(),
                        )
                        .await
                        .expect_err("unknown child must error");
                    match unknown_err {
                        ToolError::Output(out) => {
                            assert_eq!(
                                out.structured.unwrap()["error_code"],
                                "unknown_run"
                            );
                        }
                        other => panic!("unexpected error: {other:?}"),
                    }

                    // Cross-parent resume is rejected.
                    let cross_err = resume_tool
                        .call(
                            json!({
                                "run_id": child_id,
                                "message": "hijack"
                            }),
                            ctx_for("other-parent"),
                        )
                        .await
                        .expect_err("cross-parent resume must error");
                    match cross_err {
                        ToolError::Output(out) => {
                            assert_eq!(
                                out.structured.unwrap()["error_code"],
                                "not_owner"
                            );
                        }
                        other => panic!("unexpected error: {other:?}"),
                    }

                    // Owning parent resumes completed child on same run_id.
                    let resumed = resume_tool
                        .call(
                            json!({
                                "run_id": child_id,
                                "message": "now add error handling"
                            }),
                            ctx,
                        )
                        .await?
                        .structured
                        .unwrap();
                    assert_eq!(resumed["resumed"], true);
                    assert_eq!(resumed["run_id"], child_id);
                    assert_eq!(resumed["land"], false);

                    let second_ending = agents
                        .ended(&child_run)
                        .await
                        .expect("resumed run settles");
                    assert!(
                        matches!(
                            &second_ending,
                            Ending::Kept { text, .. } if text == "second pass complete"
                        ),
                        "unexpected second ending: {second_ending:?}"
                    );

                    Ok(ToolOutput::text("done"))
                })
            }),
        };

        let parent_llm = MockLlm::new(vec![
            MockReply::ToolCall {
                id: "tc-drive".into(),
                name: "drive".into(),
                args: json!({}),
            },
            MockReply::Text("parent done".into()),
        ]);
        let parent = Agent::new(parent_llm).model("test-model").tool(drive);
        parent
            .start("run resume test", &store)
            .outcome()
            .await
            .expect("parent completes");

        // Workspace was reused (not forked anew).
        let ws_seen = workspaces_seen.lock().expect("not poisoned");
        assert_eq!(ws_seen.len(), 2);
        assert_eq!(
            ws_seen[0], ws_seen[1],
            "resumed child must reuse workspace"
        );

        // Resumed turn sees both the original task and the follow-up prompt.
        let seen = child_seen.lock().expect("not poisoned");
        assert_eq!(
            seen.len(),
            3,
            "child should have 2 initial + 1 resumed turn"
        );
        let resumed_users = user_messages_in(&seen[2]);
        assert!(
            resumed_users
                .iter()
                .any(|m| m.contains("implement feature alpha")),
            "resumed transcript must keep original task: {resumed_users:?}"
        );
        assert!(
            resumed_users
                .iter()
                .any(|m| m.contains("now add error handling")),
            "resumed transcript must include follow-up message: {resumed_users:?}"
        );
    }
}

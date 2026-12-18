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
};

use futures_util::StreamExt;
use heiko_agent::{
    agent::{Agent, AgentError, Outcome, Run, RunControl},
    error::ToolError,
    event::{LimitKind, RunEvent, StopReason},
    tool::{RunId, ToolOutput},
};
use heiko_ai::responses::request::ReasoningEffort;
use heiko_ui_plugin::{
    vcs::RunWorkspace,
};
use serde_json::json;
use statig::{
    Outcome as Next,
    Outcome::{Handled, Super, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};

mod intercom;
mod tools;

pub use intercom::{
    INTERCOM,
    Intercom,
    IntercomMessage,
    IntercomTool,
    MAX_INTERCOM_MESSAGE_BYTES,
    MAX_INTERCOM_MESSAGES,
    Recipient,
};
pub use tools::{
    AWAIT_SUBAGENTS,
    AwaitSubAgents,
    POLL_SUBAGENTS,
    PollSubAgents,
    RESUME_SUBAGENT,
    RefusingTool,
    ResumeSubAgent,
    STEER_SUBAGENT,
    STOP_SUBAGENT,
    Spawn,
    SteerSubAgent,
    StopSubAgent,
    SubAgentTool,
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

/// A refusal of a call on the sub-agent `run_id`, as the model reads it
/// and as `codemode` does: `done`, the call's own key (`steered`,
/// `resumed`), is false.
fn refused(
    run_id: &str,
    done: &str,
    (code, status, message): (&str, &str, String),
) -> ToolError {
    ToolError::output(ToolOutput {
        structured: Some(json!({
            "run_id": run_id,
            done: false,
            "error_code": code,
            "status": status,
            "error": message,
        })),
        ..ToolOutput::text(message)
    })
}

fn unknown_run(run_id: &str) -> (&'static str, &'static str, String) {
    (
        "unknown_run",
        "unknown",
        format!("Unknown sub-agent run `{run_id}`."),
    )
}

fn not_owner(run_id: &str) -> (&'static str, &'static str, String) {
    (
        "not_owner",
        "forbidden",
        format!("Sub-agent `{run_id}` does not belong to this parent run."),
    )
}

enum SteerError {
    Unknown,
    WrongParent,
    Ending,
    Finished(&'static str),
}

impl SteerError {
    fn into_tool_error(self, run_id: &str) -> ToolError {
        let said = match self {
            Self::Unknown => unknown_run(run_id),
            Self::WrongParent => not_owner(run_id),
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
        refused(run_id, "steered", said)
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
        let said = match self {
            Self::Unknown => unknown_run(run_id),
            Self::WrongParent => not_owner(run_id),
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
        refused(run_id, "resumed", said)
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

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_agent::tool::{AgentTool as _, ToolCtx};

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
    fn a_refused_steer_or_resume_says_which_run_and_why() {
        let ToolError::Output(steer) =
            SteerError::Unknown.into_tool_error("r1")
        else {
            panic!("a refusal is an output");
        };
        assert_eq!(
            steer.structured.unwrap(),
            json!({
                "run_id": "r1",
                "steered": false,
                "error_code": "unknown_run",
                "status": "unknown",
                "error": "Unknown sub-agent run `r1`.",
            })
        );
        let ToolError::Output(resume) =
            ResumeError::WrongParent.into_tool_error("r2")
        else {
            panic!("a refusal is an output");
        };
        assert_eq!(
            resume.structured.unwrap(),
            json!({
                "run_id": "r2",
                "resumed": false,
                "error_code": "not_owner",
                "status": "forbidden",
                "error": "Sub-agent `r2` does not belong to this parent run.",
            })
        );
    }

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

    pub(crate) fn insert_child(agents: &SubAgents, id: &str) -> RunId {
        insert_child_under(agents, "parent-main", id)
    }

    pub(crate) fn insert_child_under(agents: &SubAgents, parent: &str, id: &str) -> RunId {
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

    pub(crate) fn ctx_for(run: &str) -> ToolCtx {
        let mut ctx = ToolCtx::detached();
        ctx.run = RunId(run.into());
        ctx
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
        let refused = RefusingTool::intercom();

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
            .expect_err("main run cannot call the refusing intercom");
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

}

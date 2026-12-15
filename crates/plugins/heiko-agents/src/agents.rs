//! The agents on this host (ADR 0037): what wakes each one, the events
//! that wait for its next turn, and the turns that hear them.
//!
//! Every second each agent's schedules that came due fire, those its
//! `src/agent.luau` declares and those it scheduled itself (`scheduled`),
//! and its queue is looked at. Its events wait a coalescing window from the
//! oldest, then go to its conversation as one message from heiko, unless
//! a turn of it is going (they wait for the next), the person paused it,
//! or it used its day's cap. An event leaves the queue once the turn
//! that hears it started: heiko closed before then delivers it again.
//!
//! Polls run beside the ticks, each in a task of its own, so a slow one
//! holds up nothing else; what one finds joins the queue when it ends.
//! Streams are kept open in tasks of their own (`streams`), one per
//! stream a live version declares, and so are watches on MCP resources
//! (`resources`), one per `mcp` trigger.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use heiko_ui_client::operation::create::Frozen;
use heiko_ui_plugin::{
    By,
    PluginHost,
    ScopedHostCx,
    Turn,
    agent_policy::{
        AgentPolicy,
        BatchEvent,
        BatchInput,
        DeliveryInput,
        ScheduleEvalInput,
    },
    client_services::Origin,
    luau::long_string,
};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

use crate::{
    Act,
    Agent,
    Last,
    NAME,
    Overview,
    ROOT,
    SKILL,
    SecretState,
    Settings,
    Status,
    Trigger,
    TriggerKind,
    clock::{self, Clock, SystemClock},
    creation::{Created, Journal, Recovery, Stage},
    env::{Env, HostEnv},
    event::{Event, Kind},
    poll::{self, Polled},
    registry::{Read, Registry},
    state::{Due, Kept, Store},
};

pub(crate) mod scheduled;
pub(crate) mod talk;

mod resources;
mod streams;
mod watchers;

/// How often schedules and queues are looked at.
const TICK: Duration = Duration::from_secs(1);

/// How long a day's use, as counted, is good for.
const USE_FOR: i64 = 30;

/// How long reading a poll's items in its agent's Luau may take.
const ITEMS_LIMIT: Duration = Duration::from_secs(2);

/// Precomputes 8 days of local midnights and weekday indices (`0 = Mon .. 6 = Sun`)
/// starting at the local day of `after`, for `heiko.agent-policy` schedule
/// evaluation (ADR 0070).
pub(crate) fn local_week(
    clock: &dyn Clock,
    after: i64,
) -> (Vec<i64>, Vec<usize>) {
    let midnight = clock::midnight(clock, after);
    let mut midnights = Vec::with_capacity(8);
    let mut weekdays = Vec::with_capacity(8);
    for day in 0..8 {
        let day_midnight = midnight.saturating_add(day * 86_400);
        midnights.push(day_midnight);
        weekdays.push(clock::weekday(clock, day_midnight));
    }
    (midnights, weekdays)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn eval_next_due(
    policy: &dyn heiko_ui_plugin::agent_policy::AgentPolicy,
    agent: &str,
    label: &str,
    name: &str,
    every: Option<String>,
    at: Option<String>,
    days: Vec<String>,
    after: i64,
    fired_due: Option<i64>,
    day_midnights: &[i64],
    day_weekdays: &[usize],
) -> Option<i64> {
    match policy
        .next_due(ScheduleEvalInput {
            every,
            at,
            days,
            after,
            fired_due,
            day_midnights: day_midnights.to_vec(),
            day_weekdays: day_weekdays.to_vec(),
        })
        .await
    {
        Ok(next) => Some(next),
        Err(error) => {
            eprintln!("{NAME}: {agent}: {label} `{name}`: {error}");
            None
        }
    }
}

/// Aborts tracked background tasks when the owning host drops.
#[derive(Default)]
struct BackgroundTasks(std::sync::OnceLock<[tokio::task::AbortHandle; 2]>);

impl BackgroundTasks {
    fn set(&self, handles: [tokio::task::AbortHandle; 2]) {
        let _ = self.0.set(handles);
    }
}

impl Drop for BackgroundTasks {
    fn drop(&mut self) {
        if let Some(handles) = self.0.get_mut() {
            for handle in handles {
                handle.abort();
            }
        }
    }
}

struct AgentKept {
    kept: Kept,
    /// Whether changes wait to be written ([`Agents::with_kept_soon`]).
    unsaved: bool,
}

type KeptSlot = Arc<Mutex<Option<AgentKept>>>;

/// heiko-agents on the host. Clones share it.
#[derive(Clone)]
pub struct Agents(Arc<Inner>);

/// A weak handle to [`Agents`] for services and registries that must not
/// outlive the host (keeping `HostEnv`'s `ScopedHostCx` and SQLite store alive in
/// a reference cycle).
#[derive(Clone)]
pub struct WeakAgents(std::sync::Weak<Inner>);

impl WeakAgents {
    pub(crate) fn upgrade(&self) -> Option<Agents> {
        self.0.upgrade().map(Agents)
    }
}

struct Inner {
    /// Where the agents' repositories are: one directory each.
    root: PathBuf,
    registry: Registry,
    env: Arc<dyn Env>,
    clock: Arc<dyn Clock>,
    store: Store,
    creations: PathBuf,
    /// What is kept of each agent, sharded per agent so one agent's disk I/O
    /// never blocks another agent's ticks, streams, or overview reads.
    kept: std::sync::Mutex<BTreeMap<String, KeptSlot>>,
    /// The tokens each agent used today, as last counted, and when.
    used: std::sync::Mutex<BTreeMap<String, (u64, i64)>>,
    /// What the registry tells agents: their versions that failed.
    told: std::sync::Mutex<mpsc::UnboundedReceiver<(String, Event)>>,
    /// The polls going now, by agent and trigger.
    polling: std::sync::Mutex<BTreeSet<(String, String)>>,
    /// The polls that ran since heiko started: one that has not runs at
    /// once.
    polled: std::sync::Mutex<BTreeSet<(String, String)>>,
    /// The polls' tasks.
    tasks: Mutex<JoinSet<()>>,
    /// Where each agent's home is kept, one directory each.
    homes: PathBuf,
    /// The `bwrap` its commands run in; without one that can make a
    /// sandbox here, why, and they have no command tools.
    bwrap: Result<PathBuf, String>,
    /// The streams kept open, by agent and trigger.
    streams: watchers::WatcherPool,
    /// The MCP resources watched, by agent and trigger.
    resources: watchers::WatcherPool,
    /// Background watcher and ticker tasks aborted when `Agents` drops.
    background: BackgroundTasks,
}

/// How long a stream's changes to what is kept of its agent may wait
/// before they are written ([`Agents::with_kept_soon`]).
pub const SAVE_SOON: Duration = Duration::from_secs(1);

impl PluginHost for Agents {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        // Probe `bwrap` availability asynchronously via `tokio::process::Command`.
        let bwrap = crate::sandbox::usable_bwrap_async().await;
        let agents = Self::at_with_bwrap(
            cx.dir.join(ROOT),
            cx.plugin_dir(NAME),
            Arc::new(HostEnv::new(cx.clone())),
            Arc::new(SystemClock),
            bwrap,
        );
        // Its repositories' MCP servers connect without the person and
        // start only in its sandbox (ADR 0037). Offered weakly so
        // `ScopedHostCx::unattended` does not form a reference cycle with
        // `HostEnv`'s `ScopedHostCx`.
        if let Some(unattended) = cx.unattended() {
            unattended.offer(Arc::new(agents.downgrade()));
        }
        let watcher = agents.registry().clone();
        let watcher_task =
            cx.runtime.spawn(async move { watcher.watch().await });
        let weak = Arc::downgrade(&agents.0);
        let ticker_task = cx.runtime.spawn(async move {
            loop {
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                Agents(inner).tick().await;
                tokio::time::sleep(TICK).await;
            }
        });
        agents
            .0
            .background
            .set([watcher_task.abort_handle(), ticker_task.abort_handle()]);
        Ok(agents)
    }
}

/// An agent's repository is one no person attends: its MCP servers
/// connect without the person's approval, and its stdio servers start
/// only in its sandbox, or not at all without one (ADR 0037).
impl heiko_ui_plugin::UnattendedSource for WeakAgents {
    fn unattended(
        &self,
        checkout: &std::path::Path,
    ) -> Option<heiko_ui_plugin::UnattendedRepo> {
        self.upgrade()?.unattended_repo(checkout)
    }
}

impl Agents {
    pub fn downgrade(&self) -> WeakAgents {
        WeakAgents(Arc::downgrade(&self.0))
    }

    pub fn unattended_repo(
        &self,
        checkout: &std::path::Path,
    ) -> Option<heiko_ui_plugin::UnattendedRepo> {
        let agent = self.agent_at(checkout)?;
        let sandbox = match self.sandbox(&agent, checkout) {
            Some(sandbox) => Ok(heiko_ui_plugin::RepoLauncher {
                launcher: Arc::new(sandbox),
                dir: checkout.to_owned(),
            }),
            None => Err(self.sandbox_problem().unwrap_or_else(|| {
                "this agent has no sandbox to start its servers in".to_owned()
            })),
        };
        Some(heiko_ui_plugin::UnattendedRepo { sandbox })
    }

    /// Binds services provided by other plugins once `HostHalf::provide`
    /// has run (`HostHalf::resume`).
    pub(crate) fn bind(&self, cx: &ScopedHostCx) {
        self.0.env.bind(cx);
        if let Some(vcs) = self.0.env.vcs() {
            self.0.registry.bind_vcs(vcs);
        }
        if let Some(luau) = self.0.env.luau_packages() {
            self.0.registry.bind_luau(luau);
        }
        if let Some(policy) = self.0.env.agent_policy() {
            self.0.registry.bind_policy(policy);
        }
    }

    /// Live models offered by signed-in providers.
    pub(crate) fn live_models(
        &self,
    ) -> Vec<heiko_ui_plugin::provider::ModelOption> {
        self.0.env.models()
    }

    /// The active `heiko.agent-policy` provider, or a fail-closed error when
    /// none is bound (ADR 0070).
    pub(crate) fn policy(&self) -> Result<Arc<dyn AgentPolicy>, String> {
        self.0.env.agent_policy().ok_or_else(|| {
            "no active plugin fills heiko.agent-policy".to_owned()
        })
    }
    /// The agents under `root`, keeping what it must in `dir`, reaching
    /// the host through `env`. Nothing runs until [`Self::tick`] and
    /// the registry's scans are called.
    pub fn at(
        root: PathBuf,
        dir: PathBuf,
        env: Arc<dyn Env>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self::at_with_bwrap(
            root,
            dir,
            env,
            clock,
            crate::sandbox::usable_bwrap(),
        )
    }

    fn at_with_bwrap(
        root: PathBuf,
        dir: PathBuf,
        env: Arc<dyn Env>,
        clock: Arc<dyn Clock>,
        bwrap: Result<PathBuf, String>,
    ) -> Self {
        let (tell, told) = mpsc::unbounded_channel();
        let refresher = env.clone();
        let registry = Registry::at(
            root.clone(),
            dir.join("versions.json"),
            env.vcs(),
            env.luau_packages(),
            clock.clone(),
            move || refresher.refresh(),
            move |agent, event| {
                let _ = tell.send((agent.to_owned(), event));
            },
        );
        if let Some(policy) = env.agent_policy() {
            registry.bind_policy(policy);
        }
        Self(Arc::new(Inner {
            root,
            registry,
            env,
            clock,
            store: Store::at(dir.join("agents")),
            creations: dir.join("agent-creations"),
            kept: std::sync::Mutex::default(),
            used: std::sync::Mutex::default(),
            told: std::sync::Mutex::new(told),
            polling: std::sync::Mutex::default(),
            polled: std::sync::Mutex::default(),
            tasks: Mutex::default(),
            homes: dir.join("homes"),
            bwrap,
            streams: watchers::WatcherPool::default(),
            resources: watchers::WatcherPool::default(),
            background: BackgroundTasks::default(),
        }))
    }

    /// The same agents, their commands run in `bwrap`, or with no
    /// command tools when there is none, for the reason given. Before it
    /// is shared.
    pub fn with_bwrap(mut self, bwrap: Result<PathBuf, String>) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("set before the agents are shared")
            .bwrap = bwrap;
        self
    }

    /// What the commands of the repository at `checkout` run in, when it
    /// is an agent's: its sandbox, or nothing when there is no `bwrap`
    /// that can make one (its runs then have no `exec_command`).
    pub fn sandbox(
        &self,
        name: &str,
        checkout: &std::path::Path,
    ) -> Option<crate::sandbox::Sandbox> {
        if checkout.parent() != Some(self.0.root.as_path()) {
            return None;
        }
        Some(crate::sandbox::Sandbox {
            bwrap: self.0.bwrap.clone().ok()?,
            home: self.0.homes.join(name),
        })
    }

    /// Why an agent's commands cannot run, if they cannot.
    pub fn sandbox_problem(&self) -> Option<String> {
        self.0.bwrap.as_ref().err().map(|why| {
            format!(
                "commands are off: {why}, and an agent's commands never run \
                 outside it"
            )
        })
    }

    /// Each agent's versions.
    pub fn registry(&self) -> &Registry {
        &self.0.registry
    }

    /// Fires what came due, and starts the turns whose events waited
    /// long enough; redraws the agents when something changed.
    pub async fn tick(&self) {
        let now = self.0.clock.now();
        let mut changed = false;
        let told: Vec<(String, Event)> = {
            let mut told = self.0.told.lock().expect("not poisoned");
            std::iter::from_fn(|| told.try_recv().ok()).collect()
        };
        for (agent, event) in told {
            self.enqueue(&agent, event).await;
            changed = true;
        }
        // Let go of the polls that ended.
        {
            let mut tasks = self.0.tasks.lock().await;
            while tasks.try_join_next().is_some() {}
        }
        let (mut streams, mut watches) = (Vec::new(), Vec::new());
        for (name, read) in self.0.registry.agents().await {
            streams.push((name.clone(), streams::declared(&read)));
            watches.push((name.clone(), resources::declared(&read)));
            changed |= self.fire_schedules(&name, &read, now).await;
            changed |= self.fire_scheduled(&name, now).await;
            changed |= self.start_polls(&name, &read, now).await;
            let counted = self
                .0
                .used
                .lock()
                .expect("not poisoned")
                .get(&name)
                .copied();
            if counted.is_none_or(|(_, at)| now - at >= USE_FOR) {
                let before = counted.map(|(used, _)| used);
                changed |= Some(self.count_used(&name, now).await) != before;
            }
            changed |= self.deliver(&name, now).await;
        }
        changed |= self.keep_streams(streams).await;
        changed |= self.keep_watches(watches).await;
        if changed {
            self.0.env.refresh();
        }
    }

    fn kept_slot(&self, agent: &str) -> KeptSlot {
        self.0
            .kept
            .lock()
            .expect("not poisoned")
            .entry(agent.to_owned())
            .or_default()
            .clone()
    }

    /// Reads what is kept of `agent` without cloning for change detection or
    /// writing to disk.
    pub(crate) async fn read_kept<T>(
        &self,
        agent: &str,
        read: impl FnOnce(&Kept) -> T,
    ) -> T {
        let slot = self.kept_slot(agent);
        let mut guard = slot.lock().await;
        let state = match &*guard {
            Some(state) => state,
            None => {
                let kept = self.0.store.load(agent).await;
                guard.insert(AgentKept {
                    kept,
                    unsaved: false,
                })
            }
        };
        read(&state.kept)
    }

    /// Runs `change` on what is kept of `agent`, read the first time,
    /// and keeps what it leaves.
    async fn with_kept<T>(
        &self,
        agent: &str,
        change: impl FnOnce(&mut Kept) -> T,
    ) -> T {
        let slot = self.kept_slot(agent);
        let mut guard = slot.lock().await;
        let state = match &mut *guard {
            Some(state) => state,
            None => {
                let kept = self.0.store.load(agent).await;
                guard.insert(AgentKept {
                    kept,
                    unsaved: false,
                })
            }
        };
        let before = state.kept.clone();
        let answer = change(&mut state.kept);
        if state.kept != before {
            // Written whole: what waited to be written goes with it.
            state.unsaved = false;
            if let Err(error) = self.0.store.save(agent, &state.kept).await {
                eprintln!("{NAME}: cannot keep {agent}'s events: {error:#}");
            }
        }
        answer
    }

    /// [`Self::with_kept`], but what changed is written within
    /// [`SAVE_SOON`], with whatever else changes until then: a busy
    /// stream writes its agent's file once a second, not once a frame.
    /// heiko closed in between loses at most that second, which the
    /// stream sends again from the id last written.
    pub(crate) async fn with_kept_soon<T>(
        &self,
        agent: &str,
        change: impl FnOnce(&mut Kept) -> T,
    ) -> T {
        let slot = self.kept_slot(agent);
        let mut guard = slot.lock().await;
        let state = match &mut *guard {
            Some(state) => state,
            None => {
                let kept = self.0.store.load(agent).await;
                guard.insert(AgentKept {
                    kept,
                    unsaved: false,
                })
            }
        };
        let before = state.kept.clone();
        let answer = change(&mut state.kept);
        let schedule = state.kept != before && !state.unsaved;
        if schedule {
            state.unsaved = true;
        }
        drop(guard);
        if schedule {
            let (agents, agent) = (self.clone(), agent.to_owned());
            tokio::spawn(async move {
                tokio::time::sleep(SAVE_SOON).await;
                agents.save_unsaved(&agent).await;
            });
        }
        answer
    }

    /// Writes what is kept of `agent`, if changes wait to be written.
    async fn save_unsaved(&self, agent: &str) {
        let slot = {
            let kept = self.0.kept.lock().expect("not poisoned");
            let Some(slot) = kept.get(agent).cloned() else {
                return;
            };
            slot
        };
        let mut guard = slot.lock().await;
        if let Some(state) = guard.as_mut()
            && state.unsaved
        {
            state.unsaved = false;
            if let Err(error) = self.0.store.save(agent, &state.kept).await {
                eprintln!("{NAME}: cannot keep {agent}'s events: {error:#}");
            }
        }
    }

    /// Writes every change that waits to be written, now.
    pub async fn flush(&self) {
        let names: Vec<String> = self
            .0
            .kept
            .lock()
            .expect("not poisoned")
            .keys()
            .cloned()
            .collect();
        for agent in names {
            self.save_unsaved(&agent).await;
        }
    }

    /// How many times an agent's kept file was written.
    pub fn kept_writes(&self) -> u64 {
        self.0.store.writes()
    }

    /// Puts `event` in `agent`'s queue, unless the same one waits there.
    async fn enqueue(&self, agent: &str, event: Event) {
        self.with_kept(agent, |kept| {
            let known = kept.queue.iter().any(|queued| {
                queued.trigger == event.trigger && queued.id == event.id
            });
            if !known {
                kept.fired.insert(event.trigger.clone(), event.at);
                kept.queue.push(event);
            }
        })
        .await;
    }

    /// Allocates a persisted monotonic event sequence number for `agent` and
    /// queues the resulting event, preventing id collisions across restarts.
    pub(crate) async fn enqueue_seq(
        &self,
        agent: &str,
        make: impl FnOnce(u64) -> Event,
    ) {
        self.with_kept(agent, |kept| {
            kept.event_seq = kept.event_seq.saturating_add(1);
            let event = make(kept.event_seq);
            kept.fired.insert(event.trigger.clone(), event.at);
            kept.queue.push(event);
        })
        .await;
    }

    /// Keeps `agent`'s schedules as its live version declares them, and
    /// queues those that came due. Whether anything changed.
    async fn fire_schedules(&self, agent: &str, read: &Read, now: i64) -> bool {
        let declared: Vec<(String, TriggerKind)> = read
            .live
            .iter()
            .flat_map(|live| &live.declared.triggers)
            .filter(|trigger| {
                matches!(trigger.kind, TriggerKind::Schedule { .. })
            })
            .map(|trigger| (trigger.name.clone(), trigger.kind.clone()))
            .collect();
        let (pruned, missing, due_now) = self
            .with_kept(agent, |kept| {
                let before_len = kept.schedules.len();
                kept.schedules.retain(|name, _| {
                    declared.iter().any(|(known, _)| known == name)
                });
                let pruned = kept.schedules.len() != before_len;
                let mut missing = Vec::new();
                let mut due_now = Vec::new();
                for (name, kind) in &declared {
                    match kept.schedules.get(name) {
                        Some(due) if due.kind == *kind => {
                            if due.next <= now {
                                due_now.push((
                                    name.clone(),
                                    kind.clone(),
                                    due.next,
                                ));
                            }
                        }
                        _ => missing.push((name.clone(), kind.clone())),
                    }
                }
                (pruned, missing, due_now)
            })
            .await;
        if missing.is_empty() && due_now.is_empty() {
            return pruned;
        }
        let policy = match self.policy() {
            Ok(policy) => policy,
            Err(error) => {
                eprintln!(
                    "{NAME}: {agent}: cannot evaluate schedules: {error}"
                );
                return pruned;
            }
        };
        let (day_midnights, day_weekdays) =
            local_week(self.0.clock.as_ref(), now);
        let mut initialized = Vec::with_capacity(missing.len());
        for (name, kind) in missing {
            let TriggerKind::Schedule(cadence) = &kind else {
                continue;
            };
            let (every, at, days) = cadence.as_policy_parts();
            if let Some(next) = eval_next_due(
                policy.as_ref(),
                agent,
                "schedule",
                &name,
                every,
                at,
                days,
                now,
                None,
                &day_midnights,
                &day_weekdays,
            )
            .await
            {
                initialized.push((name, kind, next));
            }
        }
        let mut advanced = Vec::with_capacity(due_now.len());
        for (name, kind, fired) in due_now {
            let TriggerKind::Schedule(cadence) = &kind else {
                continue;
            };
            let (every, at, days) = cadence.as_policy_parts();
            if let Some(next) = eval_next_due(
                policy.as_ref(),
                agent,
                "schedule",
                &name,
                every,
                at,
                days,
                now,
                Some(fired),
                &day_midnights,
                &day_weekdays,
            )
            .await
            {
                advanced.push((name, kind, fired, next));
            }
        }
        if initialized.is_empty() && advanced.is_empty() {
            return pruned;
        }
        let applied = self
            .with_kept(agent, |kept| {
                let before = kept.clone();
                for (name, kind, next) in initialized {
                    let same = kept
                        .schedules
                        .get(&name)
                        .is_some_and(|due| due.kind == kind);
                    if !same {
                        kept.schedules.insert(name, Due { kind, next });
                    }
                }
                for (name, kind, fired, next) in advanced {
                    let Some(due) = kept.schedules.get_mut(&name) else {
                        continue;
                    };
                    if due.kind != kind || due.next != fired {
                        continue;
                    }
                    due.next = next;
                    kept.fired.insert(name.clone(), now);
                    kept.queue.push(Event {
                        trigger: name.clone(),
                        kind: Kind::Schedule,
                        id: format!("{name}:{fired}"),
                        at: now,
                        data: json!({ "due": fired }),
                    });
                }
                *kept != before
            })
            .await;
        pruned || applied
    }

    /// Waits for every poll going to end: for tests, which tick by
    /// hand.
    pub async fn polls_settled(&self) {
        let mut tasks = self.0.tasks.lock().await;
        while tasks.join_next().await.is_some() {}
    }

    /// Keeps `agent`'s polls as its live version declares them, and
    /// starts those that are due and not going. Whether anything
    /// changed.
    async fn start_polls(&self, agent: &str, read: &Read, now: i64) -> bool {
        let declared: Vec<(String, TriggerKind, i64)> = read
            .live
            .iter()
            .flat_map(|live| &live.declared.triggers)
            .filter_map(|trigger| match &trigger.kind {
                TriggerKind::Poll { every, .. } => {
                    poll::every(every).ok().map(|every| {
                        (trigger.name.clone(), trigger.kind.clone(), every)
                    })
                }
                _ => None,
            })
            .collect();
        let fresh: Vec<bool> = {
            let mut polled = self.0.polled.lock().expect("not poisoned");
            declared
                .iter()
                .map(|(name, ..)| {
                    polled.insert((agent.to_owned(), name.clone()))
                })
                .collect()
        };
        let (changed, due) = self
            .with_kept(agent, |kept| {
                let before = kept.polls.clone();
                kept.polls.retain(|name, _| {
                    declared.iter().any(|(known, ..)| known == name)
                });
                let mut due = Vec::new();
                for ((name, kind, every), fresh) in declared.iter().zip(fresh) {
                    let same = kept
                        .polls
                        .get(name)
                        .is_some_and(|polled| polled.kind == *kind);
                    // New, or polling something else: from scratch, now.
                    if !same {
                        kept.polls.insert(
                            name.clone(),
                            Polled::new(kind.clone(), now),
                        );
                    }
                    let polled = kept.polls.get_mut(name).expect("just kept");
                    // Every poll runs at once when heiko starts.
                    if fresh {
                        polled.next = polled.next.min(now);
                    }
                    if polled.next <= now {
                        due.push((name.clone(), kind.clone(), *every));
                    }
                }
                (kept.polls != before, due)
            })
            .await;
        if !due.is_empty() {
            let to_spawn: Vec<_> = {
                let mut polling = self.0.polling.lock().expect("not poisoned");
                due.into_iter()
                    .filter(|(trigger, ..)| {
                        polling.insert((agent.to_owned(), trigger.clone()))
                    })
                    .collect()
            };
            if !to_spawn.is_empty() {
                let mut tasks = self.0.tasks.lock().await;
                for (trigger, kind, every) in to_spawn {
                    let (agents, agent) = (self.clone(), agent.to_owned());
                    tasks.spawn(async move {
                        agents.run_poll(&agent, &trigger, &kind, every).await;
                    });
                }
            }
        }
        changed
    }

    /// Polls `agent`'s `trigger` once: queues what it found that is new,
    /// or keeps why it failed.
    async fn run_poll(
        &self,
        agent: &str,
        trigger: &str,
        kind: &TriggerKind,
        every: i64,
    ) {
        let result = match kind {
            TriggerKind::Poll {
                poll: crate::PollSource::Tool { name: tool, args },
                ..
            } => {
                let args = args.clone().unwrap_or_else(|| json!({}));
                let checkout = self.0.root.join(agent);
                self.0.env.call_tool(&checkout, tool, args).await
            }
            TriggerKind::Poll {
                poll: crate::PollSource::Http(spec),
                ..
            } => self.0.env.fetch(agent, spec.clone()).await,
            _ => unreachable!("run_poll is only called for Poll triggers"),
        };
        let items = match result {
            Ok(result) => self.poll_items(agent, trigger, &result).await,
            Err(error) => Err(error),
        };
        let now = self.0.clock.now();
        self.with_kept(agent, |kept| {
            let Some(polled) = kept.polls.get_mut(trigger) else {
                return;
            };
            // It changed while it polled: the new one polls afresh.
            if polled.kind != *kind {
                return;
            }
            match items {
                Ok(items) => {
                    let events = polled.found(trigger, items, every, now);
                    if !events.is_empty() {
                        kept.fired.insert(trigger.to_owned(), now);
                    }
                    for event in events {
                        let known = kept.queue.iter().any(|queued| {
                            queued.trigger == event.trigger
                                && queued.id == event.id
                        });
                        if !known {
                            kept.queue.push(event);
                        }
                    }
                }
                Err(error) => {
                    eprintln!("{NAME}: {agent}'s poll {trigger}: {error}");
                    polled.failed(error, every, now);
                }
            }
        })
        .await;
        self.0
            .polling
            .lock()
            .expect("not poisoned")
            .remove(&(agent.to_owned(), trigger.to_owned()));
        self.0.env.refresh();
    }

    /// The items, with their keys, `result` holds for `agent`'s poll
    /// `trigger`, as its live version's `key` and `items` read them.
    async fn poll_items(
        &self,
        agent: &str,
        trigger: &str,
        result: &Value,
    ) -> Result<Vec<(String, Value)>, String> {
        let live = self
            .0
            .registry
            .live(agent)
            .await
            .ok_or("no version of it is live")?;
        let result = result.to_string();
        if result.len() > heiko_net::http::MAX_JSON_BYTES {
            return Err("the answer is longer than a poll reads".into());
        }
        let script = format!(
            "local heiko = require(\"heiko\")\n\
             return heiko._poll_items(require(\"agent\"), {trigger}, \
             json.decode({result}))\n",
            trigger = long_string(trigger),
            result = long_string(&result),
        );
        let found = live
            .package
            .evaluate(agent, script, ITEMS_LIMIT, CancellationToken::new())
            .await?;
        poll::items(found)
    }

    /// Counts the tokens `agent` used today: everything in its
    /// repository since the host's local midnight.
    async fn count_used(&self, agent: &str, now: i64) -> u64 {
        let since = clock::midnight(self.0.clock.as_ref(), now);
        let used = match self.0.env.used_since(agent, since).await {
            Ok(used) => used,
            Err(error) => {
                eprintln!("{NAME}: cannot count {agent}'s tokens: {error:#}");
                return self
                    .0
                    .used
                    .lock()
                    .expect("not poisoned")
                    .get(agent)
                    .map_or(0, |(used, _)| *used);
            }
        };
        self.0
            .used
            .lock()
            .expect("not poisoned")
            .insert(agent.to_owned(), (used, now));
        used
    }

    /// `events` as `agent`'s message holds them: the data of each too
    /// large for it kept as an artifact `chat`, the chat it talks in, may
    /// read, and named in its place ([`crate::artifacts`]). One that
    /// cannot be kept stays, and the message cuts it.
    async fn keep_large(
        &self,
        agent: &str,
        chat: &str,
        mut events: Vec<Event>,
    ) -> Vec<Event> {
        let chat = chat.to_owned();
        let repo = self.0.root.join(agent);
        for event in &mut events {
            if !crate::artifacts::too_large(&event.data) {
                continue;
            }
            let env = self.0.env.clone();
            let kept =
                crate::artifacts::keep(&repo, &chat, &event.data, |record| {
                    let chat = chat.clone();
                    async move { env.grant(&chat, record).await }
                })
                .await;
            match kept {
                Ok(reference) => event.data = reference,
                Err(error) => {
                    eprintln!(
                        "{NAME}: {agent}'s {} event: {error}",
                        event.trigger
                    );
                }
            }
        }
        events
    }

    /// Starts a turn of `agent` on the events that waited long enough,
    /// if it may take one now. Whether anything changed.
    async fn deliver(&self, agent: &str, now: i64) -> bool {
        let queued = self
            .read_kept(agent, |kept| {
                (!kept.queue.is_empty()).then(|| {
                    (
                        kept.paused,
                        kept.retry_at,
                        kept.queue.iter().map(|event| event.at).min(),
                        kept.queue.len(),
                    )
                })
            })
            .await;
        let Some((paused, retry_at, queue_oldest, queue_len)) = queued else {
            return false;
        };
        let Some(conversations) = self.0.env.conversations() else {
            return false;
        };
        let chat = self.read_kept(agent, |kept| kept.chat.clone()).await;
        let running = chat
            .as_deref()
            .is_some_and(|chat| conversations.running(chat));
        let used = self.count_used(agent, now).await;
        let settings = self.0.env.settings(agent);
        let day = clock::day(self.0.clock.as_ref(), now);
        let policy = match self.policy() {
            Ok(policy) => policy,
            Err(error) => {
                eprintln!("{NAME}: {agent}: cannot deliver: {error}");
                return false;
            }
        };
        let decision = match policy
            .decide_delivery(DeliveryInput {
                now,
                day,
                paused,
                running,
                retry_at,
                queue_oldest,
                queue_len,
                used_today: used,
                daily_cap: settings.daily_cap,
                extra_today: settings.extra_today,
                extra_day: settings.extra_day.clone(),
                window_secs: settings.window_secs,
            })
            .await
        {
            Ok(decision) => decision,
            Err(error) => {
                eprintln!(
                    "{NAME}: {agent}: agent_policy.decide_delivery: {error}"
                );
                return false;
            }
        };
        if !decision.deliver {
            return false;
        }
        let batch = self.read_kept(agent, |kept| kept.queue.clone()).await;
        // The chat it talks in, made for its first turn: the artifacts
        // of the batch are kept for it.
        let chat = match conversations.chat(agent, chat.as_deref()).await {
            Ok(chat) => chat,
            Err(error) => {
                eprintln!("{NAME}: {agent}'s chat is not there: {error:#}");
                self.with_kept(agent, |kept| {
                    kept.retry_at = Some(now + decision.retry_secs);
                })
                .await;
                return true;
            }
        };
        self.with_kept(agent, |kept| kept.chat = Some(chat.clone()))
            .await;
        let events = self.keep_large(agent, &chat, batch.clone()).await;
        let formatted = match policy
            .format_batch(BatchInput {
                events: events
                    .iter()
                    .map(|event| BatchEvent {
                        trigger: event.trigger.clone(),
                        kind: event.kind.as_str().to_owned(),
                        id: event.id.clone(),
                        at: event.at,
                        data: event.data.clone(),
                    })
                    .collect(),
                utc_offset: self.0.clock.offset(now),
            })
            .await
        {
            Ok(formatted) => formatted,
            Err(error) => {
                eprintln!(
                    "{NAME}: {agent}: agent_policy.format_batch: {error}"
                );
                return false;
            }
        };
        let live_models = self.live_models();
        let started = conversations
            .turn(Turn {
                run: chat,
                text: formatted.message,
                by: By::Heiko,
                model: settings.model_in(&live_models),
                effort: settings.effort().to_owned(),
            })
            .await;
        self.with_kept(agent, |kept| match started {
            Ok(()) => {
                kept.queue.retain(|event| {
                    !batch.iter().any(|heard| {
                        heard.trigger == event.trigger && heard.id == event.id
                    })
                });
                kept.retry_at = None;
                kept.last = Some(Last {
                    at: now,
                    line: formatted.heard,
                });
            }
            Err(error) => {
                eprintln!("{NAME}: {agent}'s turn did not start: {error:#}");
                kept.retry_at = Some(now + decision.retry_secs);
            }
        })
        .await;
        true
    }

    /// What the person set for `agent`: its model, effort and cap.
    pub fn settings_of(&self, agent: &str) -> Settings {
        self.0.env.settings(agent)
    }

    /// The agents as every interface shows them.
    pub async fn overview(&self) -> Overview {
        let now = self.0.clock.now();
        let day = clock::day(self.0.clock.as_ref(), now);
        let conversations = self.0.env.conversations();
        let open = self.0.streams.open().await;
        let watching = self.0.resources.open().await;
        let policy = self.policy();
        let live_models = self.live_models();
        let mut agents = Vec::new();
        for (name, read) in self.0.registry.agents().await {
            let settings = self.0.env.settings(&name);
            let kept = self.read_kept(&name, |kept| kept.clone()).await;
            // Names only: the values stay in its store.
            let stored =
                self.0.env.secrets(&name).names().await.unwrap_or_else(
                    |error| {
                        eprintln!(
                            "{NAME}: cannot read {name}'s secret store: {error}"
                        );
                        Vec::new()
                    },
                );
            let used = self
                .0
                .used
                .lock()
                .expect("not poisoned")
                .get(&name)
                .map_or(0, |(used, _)| *used);
            let running = conversations.as_ref().is_some_and(|conversations| {
                kept.chat
                    .as_deref()
                    .is_some_and(|chat| conversations.running(chat))
            });
            let policy_decision = match &policy {
                Ok(policy) => {
                    policy
                        .decide_delivery(DeliveryInput {
                            now,
                            day: day.clone(),
                            paused: kept.paused,
                            running,
                            retry_at: kept.retry_at,
                            queue_oldest: kept
                                .queue
                                .iter()
                                .map(|event| event.at)
                                .min(),
                            queue_len: kept.queue.len(),
                            used_today: used,
                            daily_cap: settings.daily_cap,
                            extra_today: settings.extra_today,
                            extra_day: settings.extra_day.clone(),
                            window_secs: settings.window_secs,
                        })
                        .await
                }
                Err(error) => Err(error.clone()),
            };
            let (cap, status) = match (&read.live, &read.error, policy_decision)
            {
                (None, Some(error), Ok(decision)) => (
                    decision.cap_today,
                    Status::Broken {
                        error: error.clone(),
                    },
                ),
                (None, Some(error), Err(_)) => (
                    settings.cap_on(&day),
                    Status::Broken {
                        error: error.clone(),
                    },
                ),
                (_, _, Err(error)) => {
                    (settings.cap_on(&day), Status::Broken { error })
                }
                (_, _, Ok(decision)) => {
                    let status = match decision.status.as_str() {
                        "paused" => Status::Paused,
                        "working" => Status::Working,
                        "at_cap" => Status::AtCap,
                        _ => Status::Waiting,
                    };
                    (decision.cap_today, status)
                }
            };
            let triggers = read
                .live
                .iter()
                .flat_map(|live| &live.declared.triggers)
                .map(|declared| Trigger {
                    name: declared.name.clone(),
                    kind: declared.kind.clone(),
                    last: kept.fired.get(&declared.name).copied(),
                    next: kept
                        .schedules
                        .get(&declared.name)
                        .map(|due| due.next)
                        .or_else(|| {
                            kept.polls
                                .get(&declared.name)
                                .map(|polled| polled.next)
                        }),
                    error: kept
                        .polls
                        .get(&declared.name)
                        .and_then(|polled| polled.error.clone())
                        .or_else(|| {
                            kept.streams
                                .get(&declared.name)
                                .and_then(|streamed| streamed.error.clone())
                        })
                        .or_else(|| {
                            kept.resources
                                .get(&declared.name)
                                .and_then(|watched| watched.error.clone())
                        }),
                    live: match declared.kind {
                        TriggerKind::Stream { .. } => Some(&open),
                        TriggerKind::Mcp { .. } => Some(&watching),
                        _ => None,
                    }
                    .map(|open| {
                        open.contains(&(name.clone(), declared.name.clone()))
                    }),
                })
                .collect();
            let mut scheduled: Vec<_> =
                kept.scheduled.values().cloned().collect();
            scheduled.sort_by(|a, b| (a.next, &a.name).cmp(&(b.next, &b.name)));
            let secrets = read
                .live
                .iter()
                .flat_map(|live| &live.declared.secrets)
                .map(|secret| SecretState {
                    name: secret.clone(),
                    set: stored.contains(secret),
                })
                .collect();
            agents.push(Agent {
                chat: kept.chat.clone(),
                secrets,
                sandbox: self.sandbox_problem(),
                notices: kept.notices.clone(),
                scheduled,
                name,
                purpose: read.purpose.clone(),
                status,
                triggers,
                versions: read.versions.clone(),
                used_today: used,
                cap_today: cap,
                queued: kept.queue.len(),
                last: kept.last.clone(),
                model: settings.model_in(&live_models),
                effort: settings.effort().to_owned(),
            });
        }
        let models: Vec<String> =
            live_models.iter().map(|m| m.id.clone()).collect();
        let default_model = (!live_models.is_empty())
            .then(|| crate::default_model_in(&live_models));
        Overview {
            agents,
            models,
            default_model,
        }
    }

    /// Carries out what the interface asked.
    pub async fn act(&self, act: Act) -> anyhow::Result<Option<Value>> {
        let now = self.0.clock.now();
        match act {
            Act::Create {
                name,
                purpose,
                model,
                daily_cap,
                window_secs,
                servers,
            } => {
                self.create(
                    &name,
                    &purpose,
                    model,
                    daily_cap,
                    window_secs,
                    &servers,
                )
                .await?;
                return Ok(Some(json!({ "repo": name })));
            }
            Act::AllowMore { agent } => {
                let day = clock::day(self.0.clock.as_ref(), now);
                let mut settings = self.0.env.settings(&agent);
                let more = settings.daily_cap;
                if settings.extra_day.as_deref() == Some(day.as_str()) {
                    settings.extra_today =
                        settings.extra_today.saturating_add(more);
                } else {
                    settings.extra_day = Some(day);
                    settings.extra_today = more;
                }
                self.0.env.save_settings(&agent, settings).await?;
            }
            Act::SetSecret { agent, name, value } => {
                anyhow::ensure!(
                    crate::valid_name(&agent),
                    "`{agent}` cannot name an agent"
                );
                anyhow::ensure!(
                    heiko_net::secrets::valid_name(&name),
                    "`{name}` cannot name a secret: letters, digits, `_`, `-` and `.`"
                );
                self.0.env.secrets(&agent).set(&name, &value).await?;
            }
            Act::RemoveSecret { agent, name } => {
                anyhow::ensure!(
                    crate::valid_name(&agent),
                    "`{agent}` cannot name an agent"
                );
                self.0.env.secrets(&agent).remove(&name).await?;
            }
            Act::Answer {
                agent,
                notice,
                answer,
            } => self.answer(&agent, &notice, &answer).await?,
            Act::Dismiss { agent, notice } => {
                self.dismiss(&agent, &notice).await?;
            }
            Act::Unschedule { agent, name } => {
                anyhow::ensure!(
                    self.unschedule(&agent, &name).await,
                    "{agent} has nothing scheduled as {name}"
                );
            }
            Act::Pause { agent } => {
                self.with_kept(&agent, |kept| kept.paused = true).await;
            }
            Act::Resume { agent } => {
                self.with_kept(&agent, |kept| {
                    kept.paused = false;
                    kept.retry_at = None;
                })
                .await;
            }
            Act::Command {
                agent,
                command,
                args,
                from,
            } => {
                let live =
                    self.0.registry.live(&agent).await.ok_or_else(|| {
                        anyhow::anyhow!("{agent} has no version that loads yet")
                    })?;
                let trigger = live
                    .declared
                    .triggers
                    .iter()
                    .find(|trigger| {
                        matches!(
                            &trigger.kind,
                            TriggerKind::Command { command: named, .. }
                                if *named == command
                        )
                    })
                    .ok_or_else(|| {
                        anyhow::anyhow!("{agent} has no command /{command}")
                    })?;
                let trigger_name = trigger.name.clone();
                self.enqueue_seq(&agent, |seq| Event {
                    trigger: trigger_name,
                    kind: Kind::Command,
                    id: format!("cmd:{now:x}-{seq:x}"),
                    at: now,
                    data: json!({ "args": args, "from": from }),
                })
                .await;
            }
        }
        self.0.env.refresh();
        Ok(None)
    }

    /// Makes the agent `name`, keeps what the person set for it, and
    /// starts its conversation with their words, as theirs.
    async fn create(
        &self,
        name: &str,
        purpose: &str,
        model: Option<String>,
        daily_cap: Option<u64>,
        window_secs: Option<u64>,
        servers: &[String],
    ) -> anyhow::Result<()> {
        let (settings, text) =
            create_plan(name, purpose, model, daily_cap, window_secs, servers)?;
        let conversations = self
            .0
            .env
            .conversations()
            .ok_or_else(|| anyhow::anyhow!("This host makes no agents"))?;
        conversations.make_repo(crate::KIND, name).await?;
        self.0.env.save_settings(name, settings.clone()).await?;
        let live_models = self.live_models();
        let chat = conversations.chat(name, None).await?;
        self.with_kept(name, |kept| kept.chat = Some(chat.clone()))
            .await;
        conversations
            .turn(Turn {
                run: chat,
                text,
                by: By::Person,
                model: settings.model_in(&live_models),
                effort: settings.effort().to_owned(),
            })
            .await
    }

    pub(crate) fn validate_creation(
        &self,
        request: &Frozen,
    ) -> anyhow::Result<()> {
        let input = CreationArguments::decode(request)?;
        let _ = input.plan()?;
        anyhow::ensure!(
            self.0.env.conversations().is_some(),
            "This host makes no agents"
        );
        Ok(())
    }

    /// Runs an approved creation once and records each confirmed native identity.
    pub async fn create_tracked(
        &self,
        origin: &Origin,
        request: &Frozen,
        authorized: impl Fn() -> bool + Send + Sync,
    ) -> anyhow::Result<Created> {
        check_creation_access(&authorized)?;
        let input = CreationArguments::decode(request)?;
        let (settings, text) = input.plan()?;
        let conversations = self
            .0
            .env
            .conversations()
            .ok_or_else(|| anyhow::anyhow!("This host makes no agents"))?;
        let journal =
            Journal::enter(&self.0.creations, origin, request).await?;
        check_creation_access(&authorized)?;
        journal.save(Stage::MakingRepository).await?;
        check_creation_access(&authorized)?;
        let repository = conversations
            .make_repo_with_identity(crate::KIND, &input.name)
            .await?;
        journal
            .save(Stage::SavingSettings(repository.clone()))
            .await?;
        check_creation_access(&authorized)?;
        self.0
            .env
            .save_created_settings(&repository, settings.clone())
            .await?;
        journal.save(Stage::OpeningChat(repository.clone())).await?;
        check_creation_access(&authorized)?;
        let chat = conversations.chat_in(&repository.id).await?;
        let created = Created { repository, chat };
        journal.save(Stage::StartingTurn(created.clone())).await?;
        self.with_kept(&input.name, |kept| {
            kept.chat = Some(created.chat.clone());
        })
        .await;
        check_creation_access(&authorized)?;
        conversations
            .turn(Turn {
                run: created.chat.clone(),
                text,
                by: By::Person,
                model: settings.model_in(&self.live_models()),
                effort: settings.effort().to_owned(),
            })
            .await?;
        journal.save(Stage::Complete(created.clone())).await?;
        check_creation_access(&authorized)?;
        self.0.env.refresh();
        Ok(created)
    }

    /// Looks up only the native evidence recorded for this admitted request.
    pub async fn reconcile_creation(
        &self,
        origin: &Origin,
        request: &Frozen,
        authorized: impl Fn() -> bool + Send + Sync,
    ) -> anyhow::Result<Recovery> {
        check_creation_access(&authorized)?;
        let state = Journal::recover(&self.0.creations, origin, request).await;
        check_creation_access(&authorized)?;
        state
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CreationArguments {
    name: String,
    purpose: String,
    model: Option<String>,
    daily_cap: Option<String>,
    window_secs: Option<String>,
    #[serde(default)]
    servers: Vec<String>,
}

impl CreationArguments {
    fn plan(&self) -> anyhow::Result<(Settings, String)> {
        create_plan(
            &self.name,
            &self.purpose,
            self.model.clone(),
            parse_creation_limit(self.daily_cap.as_deref())?,
            parse_creation_limit(self.window_secs.as_deref())?,
            &self.servers,
        )
    }

    fn decode(request: &Frozen) -> anyhow::Result<Self> {
        anyhow::ensure!(
            request.request().method == "create",
            "Invalid agent creation method"
        );
        let arguments = serde_json::to_value(&request.request().arguments)?;
        serde_json::from_value(arguments)
            .map_err(|_| anyhow::anyhow!("Invalid agent creation arguments"))
    }
}

fn parse_creation_limit(value: Option<&str>) -> anyhow::Result<Option<u64>> {
    value
        .map(str::parse)
        .transpose()
        .map_err(|_| anyhow::anyhow!("Invalid agent creation limit"))
}

fn check_creation_access(authorized: &impl Fn() -> bool) -> anyhow::Result<()> {
    anyhow::ensure!(authorized(), "Agent creation is unavailable");
    Ok(())
}

fn create_plan(
    name: &str,
    purpose: &str,
    model: Option<String>,
    daily_cap: Option<u64>,
    window_secs: Option<u64>,
    servers: &[String],
) -> anyhow::Result<(Settings, String)> {
    anyhow::ensure!(
        crate::valid_name(name),
        "An agent's name is lower-case letters, digits and dashes, \
         starting with a letter: {name} is not"
    );
    anyhow::ensure!(!purpose.trim().is_empty(), "Say what it is for");
    let defaults = Settings::default();
    let settings = Settings {
        model: model.filter(|model| !model.trim().is_empty()),
        daily_cap: daily_cap.unwrap_or(defaults.daily_cap),
        window_secs: window_secs.unwrap_or(defaults.window_secs),
        ..defaults
    };
    let mut text = format!("/{SKILL} {}", purpose.trim());
    if !servers.is_empty() {
        text.push_str(&format!(
            "\n\nOf their MCP servers, the person chose these for you to \
             start with: {}.",
            servers.join(", ")
        ));
    }
    Ok((settings, text))
}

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

use heiko_ui_plugin::{
    By,
    PluginHost,
    ScopedHostCx,
    Turn,
    agent_policy::{AgentPolicy, BatchEvent, BatchInput, DeliveryInput},
    luau::long_string,
};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinSet,
};
use tokio_util::sync::{CancellationToken, DropGuard};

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
    env::{Env, HostEnv},
    event::{Event, Kind},
    poll::{self, Polled},
    registry::{Read, Registry},
    state::{Kept, Store},
};

pub(crate) mod scheduled;
pub(crate) mod talk;

mod jobs;
mod resources;
mod streams;
mod watchers;
use jobs::Jobs;

/// How often schedules and queues are looked at.
const TICK: Duration = Duration::from_secs(1);

/// How long a day's use, as counted, is good for.
const USE_FOR: i64 = 30;

/// How long reading a poll's items in its agent's Luau may take.
const ITEMS_LIMIT: Duration = Duration::from_secs(2);

/// Owning handles cancel all background work when the last one drops.
/// Workers borrow the same state without keeping the host alive.
#[derive(Clone)]
pub struct Agents(Arc<Inner>, Option<Arc<DropGuard>>);

/// Services do not own their host.
#[derive(Clone)]
pub struct WeakAgents(std::sync::Weak<Inner>, std::sync::Weak<DropGuard>);

impl WeakAgents {
    pub(crate) fn upgrade(&self) -> Option<Agents> {
        Some(Agents(self.0.upgrade()?, Some(self.1.upgrade()?)))
    }
}

struct Inner {
    /// Application data shared by the host and its plugins.
    data: PathBuf,
    /// Where agent definitions are stored.
    root: PathBuf,
    registry: Registry,
    env: Arc<dyn Env>,
    clock: Arc<dyn Clock>,
    store: Store,
    /// The tokens each agent used today, as last counted, and when.
    used: std::sync::Mutex<BTreeMap<String, (u64, i64)>>,
    /// What the registry tells agents: their versions that failed.
    told: std::sync::Mutex<mpsc::UnboundedReceiver<(String, Event)>>,
    /// The polls going now, by agent and trigger.
    polling: Jobs<(String, String)>,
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
    streams: watchers::WatcherPool<crate::Stream>,
    /// The MCP resources watched, by agent and trigger.
    resources: watchers::WatcherPool<crate::Resource>,
    shutdown: CancellationToken,
    ticking: Jobs<String>,
}

/// How long a stream's changes to what is kept of its agent may wait
/// before they are written.
pub const SAVE_SOON: Duration = Duration::from_secs(1);

impl PluginHost for Agents {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        // Probe `bwrap` availability asynchronously via `tokio::process::Command`.
        let bwrap = crate::sandbox::usable_bwrap_async().await;
        let agents = Self::at_with_bwrap(
            cx.dir.clone(),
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
        let cancel = agents.0.shutdown.clone();
        cx.runtime.spawn(async move {
            cancel.run_until_cancelled(watcher.watch()).await;
        });
        let ticker = agents.worker();
        cx.runtime.spawn(async move {
            ticker.0.shutdown.run_until_cancelled(ticker.drive()).await;
        });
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
        WeakAgents(
            Arc::downgrade(&self.0),
            self.1.as_ref().map(Arc::downgrade).unwrap_or_default(),
        )
    }

    fn worker(&self) -> Self {
        Self(self.0.clone(), None)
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
    /// The agents under `data/agents`, keeping what it must in `dir`, reaching
    /// the host through `env`. Nothing runs until [`Self::tick`] and
    /// the registry's scans are called.
    pub fn at(
        data: PathBuf,
        dir: PathBuf,
        env: Arc<dyn Env>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self::at_with_bwrap(
            data,
            dir,
            env,
            clock,
            crate::sandbox::usable_bwrap(),
        )
    }

    fn at_with_bwrap(
        data: PathBuf,
        dir: PathBuf,
        env: Arc<dyn Env>,
        clock: Arc<dyn Clock>,
        bwrap: Result<PathBuf, String>,
    ) -> Self {
        let root = data.join(ROOT);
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
        let shutdown = CancellationToken::new();
        Self(
            Arc::new(Inner {
                data,
                root,
                registry,
                env,
                clock,
                store: Store::at(dir.join("agents")),
                used: std::sync::Mutex::default(),
                told: std::sync::Mutex::new(told),
                polling: Jobs::default(),
                polled: std::sync::Mutex::default(),
                tasks: Mutex::default(),
                homes: dir.join("homes"),
                bwrap,
                streams: watchers::WatcherPool::default(),
                resources: watchers::WatcherPool::default(),
                shutdown: shutdown.clone(),
                ticking: Jobs::default(),
            }),
            Some(Arc::new(shutdown.drop_guard())),
        )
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

    async fn drive(&self) {
        let mut ticks = JoinSet::new();
        let mut interval = tokio::time::interval(TICK);
        interval
            .set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            while let Some(done) = ticks.try_join_next() {
                if let Err(error) = done {
                    eprintln!("{NAME}: {error}");
                }
            }
            self.dispatch(&mut ticks).await;
        }
    }

    /// Run one pass to completion. The continuous clock can dispatch
    /// another pass while a slow host call is still pending.
    pub async fn tick(&self) {
        let mut ticks = JoinSet::new();
        self.dispatch(&mut ticks).await;
        ticks.join_all().await;
    }

    async fn dispatch(&self, ticks: &mut JoinSet<()>) {
        let now = self.0.clock.now();
        let mut changed = false;
        let told: Vec<(String, Event)> = {
            let mut told = self.0.told.lock().expect("not poisoned");
            std::iter::from_fn(|| told.try_recv().ok()).collect()
        };
        for (agent, event) in told {
            if let Err(e) = self
                .0
                .store
                .update(&agent, |kept| kept.enqueue(event))
                .await
            {
                eprintln!("{NAME}: {e:#}");
            } else {
                changed = true;
            }
        }
        // Let go of the polls that ended.
        {
            let mut tasks = self.0.tasks.lock().await;
            while tasks.try_join_next().is_some() {}
        }
        let roster = self.0.registry.agents().await;
        self.0.streams.retain_agents(&roster);
        self.0.resources.retain_agents(&roster);
        for (name, read) in roster {
            let agents = self.worker();
            self.0.ticking.start(ticks, name, move |name| async move {
                match agents.tick_agent(&name, &read, now).await {
                    Ok(true) => agents.0.env.refresh(),
                    Ok(false) => {}
                    Err(e) => eprintln!("{NAME}: {name}: {e:#}"),
                }
            });
        }
        if changed {
            self.0.env.refresh();
        }
    }

    async fn tick_agent(
        &self,
        name: &str,
        read: &Read,
        now: i64,
    ) -> anyhow::Result<bool> {
        let mut changed = self.fire_schedules(name, read, now).await?;
        changed |= self.start_polls(name, read, now).await?;
        let mut streams = BTreeMap::new();
        let mut resources = BTreeMap::new();
        for trigger in read.live.iter().flat_map(|live| &live.declared.triggers)
        {
            match &trigger.kind {
                TriggerKind::Stream(stream) => {
                    streams.insert(trigger.name.clone(), stream.clone());
                }
                TriggerKind::Mcp(resource) => {
                    resources.insert(trigger.name.clone(), resource.clone());
                }
                _ => {}
            }
        }
        self.0
            .store
            .update(name, |kept| {
                watchers::sync(
                    &mut kept.streams,
                    &streams,
                    |s| &s.kind,
                    crate::stream::Streamed::new,
                );
                watchers::sync(
                    &mut kept.resources,
                    &resources,
                    |w| &w.kind,
                    crate::resource::Watched::new,
                );
            })
            .await?;
        changed |=
            self.0
                .streams
                .reconcile(self, name, streams, Self::run_stream);
        changed |=
            self.0
                .resources
                .reconcile(self, name, resources, Self::run_watch);
        let counted =
            self.0.used.lock().expect("not poisoned").get(name).copied();
        if counted.is_none_or(|(_, at)| now.saturating_sub(at) >= USE_FOR) {
            let before = counted.map(|(used, _)| used);
            changed |= Some(self.count_used(name, now).await) != before;
        }
        changed |= self.deliver(name, now).await?;
        Ok(changed)
    }

    pub async fn flush(&self) -> anyhow::Result<()> {
        self.0.store.flush().await
    }

    pub fn kept_writes(&self) -> u64 {
        self.0.store.writes()
    }

    /// The event and its sequence number must reach disk together.
    async fn enqueue_seq(
        &self,
        agent: &str,
        make: impl FnOnce(u64) -> Event,
    ) -> anyhow::Result<()> {
        self.0
            .store
            .transact(agent, |kept| {
                kept.event_seq =
                    kept.event_seq.checked_add(1).ok_or_else(|| {
                        anyhow::anyhow!("Event sequence exhausted")
                    })?;
                kept.enqueue(make(kept.event_seq));
                Ok(())
            })
            .await
    }

    /// Waits for in-flight polls to finish.
    pub async fn polls_settled(&self) {
        let mut tasks = self.0.tasks.lock().await;
        while tasks.join_next().await.is_some() {}
    }

    /// Keeps `agent`'s polls as its live version declares them, and
    /// starts those that are due and not going. Whether anything
    /// changed.
    async fn start_polls(
        &self,
        agent: &str,
        read: &Read,
        now: i64,
    ) -> anyhow::Result<bool> {
        let declared: std::collections::BTreeMap<_, _> = read
            .live
            .iter()
            .flat_map(|live| &live.declared.triggers)
            .filter_map(|trigger| match &trigger.kind {
                TriggerKind::Poll(poll) => Some((trigger.name.as_str(), poll)),
                _ => None,
            })
            .collect();
        let (changed, due) = self
            .0
            .store
            .update(agent, |kept| {
                let mut polled = self.0.polled.lock().expect("not poisoned");
                let before = kept.polls.len();
                kept.polls.retain(|name, state| {
                    declared.get(name.as_str()) == Some(&&state.kind)
                });
                let mut changed = before != kept.polls.len();
                let mut due = Vec::new();
                for (name, poll) in declared {
                    let state = kept
                        .polls
                        .entry(name.to_owned())
                        .or_insert_with(|| {
                            changed = true;
                            Polled::new(poll.clone(), now)
                        });
                    // Every poll runs at once when heiko starts.
                    if polled.insert((agent.to_owned(), name.to_owned()))
                        && state.next > now
                    {
                        state.next = now;
                        changed = true;
                    }
                    if state.next <= now {
                        due.push((name.to_owned(), poll.clone()));
                    }
                }
                (changed, due)
            })
            .await?;
        if !due.is_empty() {
            let mut tasks = self.0.tasks.lock().await;
            for (trigger, kind) in due {
                let key = (agent.to_owned(), trigger);
                let agents = self.worker();
                self.0.polling.start(
                    &mut tasks,
                    key,
                    move |(agent, trigger)| async move {
                        agents
                            .0
                            .shutdown
                            .run_until_cancelled(
                                agents.run_poll(&agent, &trigger, &kind),
                            )
                            .await;
                    },
                );
            }
        }
        Ok(changed)
    }

    /// Polls `agent`'s `trigger` once: queues what it found that is new,
    /// or keeps why it failed.
    async fn run_poll(&self, agent: &str, trigger: &str, kind: &crate::Poll) {
        let result = match &kind.poll {
            crate::PollSource::Tool { name: tool, args } => {
                let args = args.clone().unwrap_or_else(|| json!({}));
                let checkout = self.0.root.join(agent);
                self.0.env.call_tool(&checkout, tool, args).await
            }
            crate::PollSource::Http(spec) => {
                self.0.env.fetch(agent, spec.clone()).await
            }
        };
        let items = match result {
            Ok(result) => self.poll_items(agent, trigger, &result).await,
            Err(error) => Err(error),
        };
        let now = self.0.clock.now();
        self.0
            .store
            .update(agent, |kept| {
                let Some(polled) = kept.polls.get_mut(trigger) else {
                    return;
                };
                // It changed while it polled: the new one polls afresh.
                if polled.kind != *kind {
                    return;
                }
                match items {
                    Ok(items) => {
                        for event in polled.found(trigger, items, now) {
                            kept.enqueue(event);
                        }
                    }
                    Err(error) => {
                        eprintln!("{NAME}: {agent}'s poll {trigger}: {error}");
                        polled.failed(error, now);
                    }
                }
            })
            .await
            .unwrap_or_else(|e| eprintln!("{NAME}: {agent}: {e:#}"));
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
        let dir = heiko_agent::tool::RunId(chat.as_str().into())
            .artifact_dir(&self.0.data);
        for event in &mut events {
            if !crate::artifacts::too_large(&event.data) {
                continue;
            }
            let env = self.0.env.clone();
            let kept =
                crate::artifacts::keep(&dir, &chat, &event.data, |record| {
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
    async fn deliver(&self, agent: &str, now: i64) -> anyhow::Result<bool> {
        let queued = self
            .0
            .store
            .read(agent, |kept| {
                (!kept.queue.is_empty()).then(|| {
                    (
                        kept.paused,
                        kept.retry_at,
                        kept.queue.iter().map(|event| event.at).min(),
                        kept.queue.len(),
                        kept.chat.clone(),
                    )
                })
            })
            .await?;
        let Some((paused, retry_at, queue_oldest, queue_len, chat)) = queued
        else {
            return Ok(false);
        };
        let Some(conversations) = self.0.env.conversations() else {
            return Ok(false);
        };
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
                return Ok(false);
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
                return Ok(false);
            }
        };
        if !decision.deliver {
            return Ok(false);
        }
        let batch = self.0.store.read(agent, |kept| kept.queue.clone()).await?;
        // The chat it talks in, made for its first turn: the artifacts
        // of the batch are kept for it.
        let chat = match conversations.chat(agent, chat.as_deref()).await {
            Ok(chat) => chat,
            Err(error) => {
                eprintln!("{NAME}: {agent}'s chat is not there: {error:#}");
                self.0
                    .store
                    .update(agent, |kept| {
                        kept.retry_at = Some(now + decision.retry_secs);
                    })
                    .await?;
                return Ok(true);
            }
        };
        self.0
            .store
            .update(agent, |kept| kept.chat = Some(chat.clone()))
            .await?;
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
                return Ok(false);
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
        self.0
            .store
            .update(agent, |kept| match started {
                Ok(()) => {
                    kept.queue.retain(|event| {
                        !batch.iter().any(|heard| {
                            heard.trigger == event.trigger
                                && heard.id == event.id
                        })
                    });
                    kept.retry_at = None;
                    kept.last = Some(Last {
                        at: now,
                        line: formatted.heard,
                    });
                }
                Err(error) => {
                    eprintln!(
                        "{NAME}: {agent}'s turn did not start: {error:#}"
                    );
                    kept.retry_at = Some(now + decision.retry_secs);
                }
            })
            .await?;
        Ok(true)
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
        let open = self.0.streams.open();
        let watching = self.0.resources.open();
        let policy = self.policy();
        let live_models = self.live_models();
        let mut agents = Vec::new();
        for (name, read) in self.0.registry.agents().await {
            let settings = self.0.env.settings(&name);
            let (kept, inbox_error) =
                match self.0.store.read(&name, Clone::clone).await {
                    Ok(kept) => (kept, None),
                    Err(e) => (Kept::default(), Some(format!("{e:#}"))),
                };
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
            let policy_decision = match (&policy, inbox_error) {
                (_, Some(error)) => Err(error),
                (Ok(policy), None) => {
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
                (Err(error), None) => Err(error.clone()),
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
                        TriggerKind::Stream(_) => Some(&open),
                        TriggerKind::Mcp(_) => Some(&watching),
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
                    self.unschedule(&agent, &name).await?,
                    "{agent} has nothing scheduled as {name}"
                );
            }
            Act::Pause { agent } => {
                self.0
                    .store
                    .update(&agent, |kept| kept.paused = true)
                    .await?;
            }
            Act::Resume { agent } => {
                self.0
                    .store
                    .update(&agent, |kept| {
                        kept.paused = false;
                        kept.retry_at = None;
                    })
                    .await?;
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
                .await?;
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
        self.0
            .store
            .update(name, |kept| kept.chat = Some(chat.clone()))
            .await?;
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

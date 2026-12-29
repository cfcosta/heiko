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

use anyhow::Context;
use heiko_ui_plugin::{
    AgentName,
    Conversations,
    PluginHost,
    ScopedHostCx,
    Turn,
    Waking,
    agents::{AgentId, Directory, Identity},
};
use serde_json::{Value, json};
use tokio::{sync::Mutex, task::JoinSet};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    Act,
    Agent,
    NAME,
    Overview,
    Settings,
    Status,
    Trigger,
    TriggerKind,
    clock::{self, Clock, SystemClock},
    env::{Env, HostEnv},
    event::{Batch, Event, Kind},
    poll::{self, Polled},
    registry::{Read, Registry},
    roster::Roster,
    state::{Delivery, Kept, Offer, Ready, Store},
};

pub(crate) mod scheduled;
pub(crate) mod talk;

mod jobs;
pub(crate) mod outbox;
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

#[derive(Clone)]
struct Usage {
    since: i64,
    measured: i64,
    count: Result<u64, String>,
}

struct Inner {
    /// Application data shared by the host and its plugins.
    data: PathBuf,
    roster: Roster,
    registry: Registry,
    env: Arc<dyn Env>,
    clock: Arc<dyn Clock>,
    store: Arc<Store>,
    /// The tokens each agent used today, as last counted, and when.
    used: std::sync::Mutex<BTreeMap<AgentId, Usage>>,
    /// The polls going now, by agent and trigger.
    polling: Jobs<(AgentId, String)>,
    /// The polls' tasks.
    tasks: Mutex<JoinSet<()>>,
    /// Where each agent's home is kept, one directory each.
    homes: PathBuf,
    /// The `bwrap` its commands run in; without one that can make a
    /// sandbox here, why, and they have no command tools.
    sandbox: Result<Arc<crate::sandbox::Sandbox>, String>,
    /// The streams kept open, by agent and trigger.
    streams: watchers::WatcherPool<crate::Stream>,
    /// The MCP resources watched, by agent and trigger.
    resources: watchers::WatcherPool<crate::Resource>,
    shutdown: CancellationToken,
    ticking: Jobs<AgentId>,
}

/// How long a stream's changes to what is kept of its agent may wait
/// before they are written.
pub const SAVE_SOON: Duration = Duration::from_secs(1);

impl PluginHost for Agents {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        // Probe `bwrap` availability asynchronously via `tokio::process::Command`.
        let bwrap = crate::sandbox::usable_bwrap_async().await;
        Self::at_with_bwrap(
            cx.dir.clone(),
            cx.plugin_dir(NAME),
            Arc::new(HostEnv::new(cx.clone())),
            Arc::new(SystemClock),
            bwrap,
        )
        .await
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

    /// Resolve grants by identity each time an agent opens a session
    /// or begins a background request. A path never grants access.
    pub fn server_access(
        &self,
        agent: AgentId,
    ) -> Option<heiko_ui_plugin::agents::ServerAccess> {
        let profile = self.0.roster.lookup(agent)?;
        let sandbox = self.0.sandbox.clone().map(|launcher| {
            heiko_ui_plugin::RepoLauncher {
                dir: self.0.homes.join(agent.to_string()),
                launcher,
            }
        });
        Some(heiko_ui_plugin::agents::ServerAccess {
            agent,
            servers: profile.servers,
            sandbox,
        })
    }

    /// Binds services provided by other plugins once `HostHalf::provide`
    /// has run (`HostHalf::resume`).
    pub(crate) async fn bind(&self, cx: &ScopedHostCx) {
        self.0.env.bind(cx);
        if let Some(luau) = self.0.env.luau_packages() {
            self.0.registry.bind_luau(luau);
        }
        self.0.registry.restore().await;
        let ticker = self.worker();
        cx.runtime.spawn(async move {
            ticker.0.shutdown.run_until_cancelled(ticker.drive()).await;
        });
    }

    /// Live models offered by signed-in providers.
    pub(crate) fn live_models(
        &self,
    ) -> Vec<heiko_ui_plugin::provider::ModelOption> {
        self.0.env.models()
    }

    /// Restore the roster and tested packages from the plugin directory.
    /// Ticks and subscriptions start separately.
    pub async fn at(
        data: PathBuf,
        dir: PathBuf,
        env: Arc<dyn Env>,
        clock: Arc<dyn Clock>,
    ) -> anyhow::Result<Self> {
        let agents = Self::at_with_bwrap(
            data,
            dir,
            env,
            clock,
            crate::sandbox::usable_bwrap_async().await,
        )
        .await?;
        agents.0.registry.restore().await;
        Ok(agents)
    }

    async fn at_with_bwrap(
        data: PathBuf,
        dir: PathBuf,
        env: Arc<dyn Env>,
        clock: Arc<dyn Clock>,
        bwrap: Result<PathBuf, String>,
    ) -> anyhow::Result<Self> {
        let roster = Roster::open(dir.join("roster.json")).await?;
        let store = Arc::new(Store::at(dir.join("agents")));
        let refresher = env.clone();
        let registry = Registry::at(
            dir.join("packages"),
            roster.clone(),
            store.clone(),
            env.luau_packages(),
            clock.clone(),
            move || refresher.refresh(),
        );
        let shutdown = CancellationToken::new();
        Ok(Self(
            Arc::new(Inner {
                roster,
                data,
                registry,
                env,
                clock,
                store,
                used: std::sync::Mutex::default(),
                polling: Jobs::default(),
                tasks: Mutex::default(),
                homes: dir.join("homes"),
                sandbox: bwrap
                    .map(|bwrap| Arc::new(crate::sandbox::Sandbox { bwrap })),
                streams: watchers::WatcherPool::default(),
                resources: watchers::WatcherPool::default(),
                shutdown: shutdown.clone(),
                ticking: Jobs::default(),
            }),
            Some(Arc::new(shutdown.drop_guard())),
        ))
    }

    /// The same agents, their commands run in `bwrap`, or with no
    /// command tools when there is none, for the reason given. Before it
    /// is shared.
    pub fn with_bwrap(mut self, bwrap: Result<PathBuf, String>) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("set before the agents are shared")
            .sandbox =
            bwrap.map(|bwrap| Arc::new(crate::sandbox::Sandbox { bwrap }));
        self
    }

    /// Why stdio servers cannot be started on this host.
    pub fn sandbox_problem(&self) -> Option<String> {
        self.0
            .sandbox
            .as_ref()
            .err()
            .map(|why| format!("Local MCP servers are disabled because {why}"))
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
        // Let go of the polls that ended.
        {
            let mut tasks = self.0.tasks.lock().await;
            while tasks.try_join_next().is_some() {}
        }
        let roster = self.0.registry.agents();
        self.0.streams.retain_agents(&roster);
        self.0.resources.retain_agents(&roster);
        if self.0.registry.new_app_day(now) {
            let registry = self.0.registry.clone();
            let owners: Vec<_> = roster.keys().copied().collect();
            ticks.spawn(async move {
                for owner in owners {
                    if let Err(error) = registry.refresh_daily(owner).await {
                        eprintln!(
                            "{NAME}: {owner}: cannot refresh apps: {error:#}"
                        );
                    }
                }
            });
        }
        for (name, read) in roster {
            let agents = self.worker();
            self.0.ticking.start(ticks, name, move |name| async move {
                match agents.tick_agent(name, read, now).await {
                    Ok(true) => agents.0.env.refresh(),
                    Ok(false) => {}
                    Err(e) => eprintln!("{NAME}: {name}: {e:#}"),
                }
            });
        }
    }

    async fn tick_agent(
        &self,
        name: AgentId,
        read: Read,
        now: i64,
    ) -> anyhow::Result<bool> {
        let read = self.0.registry.ready(name, read).await?;
        let mut streams = BTreeMap::new();
        let mut resources = BTreeMap::new();
        let mut schedules = BTreeMap::new();
        let mut polls = BTreeMap::new();
        for trigger in read
            .live()
            .into_iter()
            .flat_map(|live| live.declared.triggers.iter().cloned())
        {
            match trigger.kind {
                TriggerKind::Stream(stream) => {
                    streams.insert(trigger.name, stream);
                }
                TriggerKind::Mcp(resource) => {
                    resources.insert(trigger.name, resource);
                }
                TriggerKind::Poll(poll) => {
                    polls.insert(trigger.name, poll);
                }
                TriggerKind::Schedule(cadence) => {
                    schedules.insert(trigger.name, cadence);
                }
                TriggerKind::Command { .. } | TriggerKind::Message => {}
            }
        }
        let (due, mut changed) = self
            .0
            .store
            .commit(name, |kept| {
                kept.fire_due(name, self.0.clock.as_ref(), now, schedules);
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
                watchers::sync(
                    &mut kept.polls,
                    &polls,
                    |p| &p.kind,
                    Polled::new,
                );
                Ok(polls
                    .into_iter()
                    .filter(|(name, _)| {
                        kept.polls[name].next.is_none_or(|next| next <= now)
                    })
                    .collect::<Vec<_>>())
            })
            .await?;

        self.start_polls(name, due).await;
        changed |=
            self.0
                .streams
                .reconcile(self, name, streams, Self::run_stream);
        changed |=
            self.0
                .resources
                .reconcile(self, name, resources, Self::run_watch);
        changed |= self.dispatch_work(name, now).await?;
        let queued = self.0.store.read(name, |kept| kept.queued() != 0).await?;
        let since = clock::midnight(self.0.clock.as_ref(), now);
        let old = self.usage(name, since);
        if queued
            || old.as_ref().is_none_or(|usage| {
                now.saturating_sub(usage.measured) >= USE_FOR
            })
        {
            let sample = self.measure_usage(name, now, since).await;
            changed |=
                old.as_ref().map(|usage| &usage.count) != Some(&sample.count);
            if queued {
                changed |= self.deliver(name, sample).await?;
            }
        }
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
        agent: AgentId,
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

    async fn start_polls(
        &self,
        agent: AgentId,
        due: Vec<(String, crate::Poll)>,
    ) {
        if !due.is_empty() {
            let mut tasks = self.0.tasks.lock().await;
            for (trigger, kind) in due {
                let key = (agent, trigger);
                let agents = self.worker();
                self.0.polling.start(
                    &mut tasks,
                    key,
                    move |(agent, trigger)| async move {
                        agents
                            .0
                            .shutdown
                            .run_until_cancelled(
                                agents.run_poll(agent, &trigger, &kind),
                            )
                            .await;
                    },
                );
            }
        }
    }

    /// Polls `agent`'s `trigger` once: queues what it found that is new,
    /// or keeps why it failed.
    async fn run_poll(
        &self,
        agent: AgentId,
        trigger: &str,
        kind: &crate::Poll,
    ) {
        let result = match &kind.poll {
            crate::PollSource::Tool { name: tool, args } => {
                let args = args.clone().unwrap_or_else(|| json!({}));
                let Some(access) = self.server_access(agent) else {
                    return;
                };
                self.0.env.call_tool(&access, tool, args).await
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
        agent: AgentId,
        trigger: &str,
        result: &Value,
    ) -> Result<Vec<(String, Value)>, String> {
        let live = self
            .0
            .registry
            .live(agent)
            .ok_or("no version of it is live")?;
        if result.to_string().len() > heiko_net::http::MAX_JSON_BYTES {
            return Err("the answer is longer than a poll reads".into());
        }
        let script = r#"return require("heiko")._poll_items(require("agent"), input.trigger, input.result)"#;
        let found = live
            .package
            .evaluate(
                &agent.to_string(),
                script,
                json!({"trigger": trigger, "result": result}),
                ITEMS_LIMIT,
                CancellationToken::new(),
            )
            .await?;
        poll::items(found)
    }

    fn usage(&self, id: AgentId, since: i64) -> Option<Usage> {
        self.0
            .used
            .lock()
            .expect("not poisoned")
            .get(&id)
            .filter(|usage| usage.since == since)
            .cloned()
    }

    /// Cached totals are for display. Dispatch needs a fresh count.
    async fn measure_usage(&self, id: AgentId, now: i64, since: i64) -> Usage {
        let count = self.0.env.used_since(id, since).await.map_err(|error| {
            format!("Cannot read today's token use: {error:#}")
        });
        let sample = Usage {
            since,
            measured: now,
            count,
        };
        self.0
            .used
            .lock()
            .expect("not poisoned")
            .insert(id, sample.clone());
        sample
    }

    /// `events` as `agent`'s message holds them: the data of each too
    /// large for it kept as an artifact `chat`, the chat it talks in, may
    /// read, and named in its place ([`crate::artifacts`]). One that
    /// cannot be kept stays, and the message cuts it.
    async fn keep_large(&self, agent: AgentId, chat: &str, batch: &mut Batch) {
        let chat = chat.to_owned();
        let dir = heiko_agent::tool::RunId(chat.as_str().into())
            .artifact_dir(&self.0.data);
        for event in batch.events_mut() {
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
    }

    /// The UI and a timer can ask to open the agent at the same time.
    /// Only opening a session waits, so incoming events still get through.
    pub async fn chat(&self, agent: AgentId) -> anyhow::Result<String> {
        self.open_chat(agent).await.map(|(_, id)| id)
    }

    async fn open_chat(
        &self,
        agent: AgentId,
    ) -> anyhow::Result<(Arc<dyn Conversations>, String)> {
        anyhow::ensure!(
            self.0.roster.lookup(agent).is_some(),
            "unknown agent {agent}"
        );
        let conversations = self
            .0
            .env
            .conversations()
            .context("this host makes no chats")?;
        let slot = self.0.store.slot(agent);
        let _opening = slot.opening.lock().await;
        let known = self.0.store.read(agent, |kept| kept.chat.clone()).await?;
        let run = conversations.chat(agent, known.as_deref()).await?;
        if known.as_ref() != Some(&run) {
            self.0
                .store
                .update(agent, |kept| kept.chat = Some(run.clone()))
                .await?;
            self.0.env.refresh();
        }
        Ok((conversations, run))
    }

    async fn record_delivery(
        &self,
        id: AgentId,
        outcome: Delivery,
    ) -> anyhow::Result<bool> {
        self.0
            .store
            .commit(id, |kept| {
                kept.record(outcome);
                Ok(())
            })
            .await
            .map(|(_, changed)| changed)
    }

    /// Starts a turn of `agent` on the events that waited long enough,
    /// if it may take one now. Whether anything changed.
    async fn finish_delivery(
        &self,
        agent: AgentId,
        outcome: Waking,
        now: i64,
    ) -> anyhow::Result<bool> {
        self.0
            .store
            .commit(agent, |kept| {
                kept.finish_delivery(outcome, now);
                Ok(())
            })
            .await
            .map(|(_, changed)| changed)
    }

    async fn deliver(
        &self,
        agent: AgentId,
        sample: Usage,
    ) -> anyhow::Result<bool> {
        let Usage {
            since,
            measured: now,
            count,
        } = sample;
        let Some(conversations) = self.0.env.conversations() else {
            return Ok(false);
        };
        let settings =
            self.0.roster.settings(agent).context("unknown agent")?;
        let (ready, can_start) = self
            .0
            .store
            .read(agent, |kept| {
                let running = kept
                    .chat
                    .as_deref()
                    .is_some_and(|run| conversations.running(run));
                let cap = kept.allowance(since, settings.daily_cap).limit();
                let can_start = count.is_ok_and(|used| {
                    kept.status(running, used, cap) == Status::Waiting
                });
                (kept.ready(now, settings.window_secs), can_start)
            })
            .await?;
        let Some(ready) = ready else { return Ok(false) };
        // An accepted input may itself have exhausted the cap. A receipt
        // only retires that batch and never needs permission for a new turn.
        if let Ready::Retry(offer) = &ready
            && conversations
                .received(agent, &offer.run, offer.request)
                .await?
        {
            return self.finish_delivery(agent, Waking::Started, now).await;
        }
        if !can_start {
            return Ok(false);
        }
        let retry = Delivery::RetryAt(now.saturating_add(30));
        let offer = match ready {
            Ready::Retry(offer) => offer,
            Ready::Open => {
                let run = match self.chat(agent).await {
                    Ok(chat) => chat,
                    Err(error) => {
                        eprintln!(
                            "{NAME}: {agent}'s chat is not there: {error:#}"
                        );
                        return self.record_delivery(agent, retry).await;
                    }
                };
                let offset = self.0.clock.offset(now);
                let Some(offer) = self
                    .0
                    .store
                    .update(agent, |kept| kept.offer(run, offset))
                    .await?
                else {
                    return Ok(false);
                };
                offer
            }
        };
        let Offer {
            request,
            run,
            offset,
            mut batch,
        } = *offer;
        self.keep_large(agent, &run, &mut batch).await;
        if self.0.store.read(agent, Kept::paused).await? {
            return Ok(false);
        }
        let result = conversations
            .turn(Turn {
                request,
                run,
                input: batch.input(offset),
                actor: batch.actor(agent),
                model: settings.model_in(&self.live_models()),
                effort: settings.effort,
            })
            .await;
        match result {
            Ok(outcome) => self.finish_delivery(agent, outcome, now).await,
            Err(error) => {
                eprintln!(
                    "{NAME}: {agent}'s delivery was not acknowledged: {error:#}"
                );
                self.record_delivery(agent, retry).await
            }
        }
    }

    /// What the person set for `agent`: its model, effort and cap.
    pub fn roster(&self) -> &Roster {
        &self.0.roster
    }
    pub fn identity(&self, name: &str) -> anyhow::Result<Identity> {
        let name =
            AgentName::try_from(name.to_owned()).map_err(anyhow::Error::msg)?;
        self.0
            .roster
            .named(&name)
            .with_context(|| format!("No agent {} is live", name.as_str()))
    }

    /// The agents as every interface shows them.
    pub async fn overview(&self) -> Overview {
        let now = self.0.clock.now();
        let since = clock::midnight(self.0.clock.as_ref(), now);
        let conversations = self.0.env.conversations();
        let open = self.0.streams.open();
        let watching = self.0.resources.open();
        let live_models = self.live_models();
        let mut agents = Vec::new();
        for (name, read) in self.0.registry.agents() {
            let profile = self
                .0
                .roster
                .lookup(name)
                .expect("agents belong to the roster");
            let settings = self.0.roster.settings(name).expect("registered");
            let (kept, inbox_error) =
                match self.0.store.read(name, Clone::clone).await {
                    Ok(kept) => (kept, None),
                    Err(e) => (
                        Kept::default(),
                        Some(format!("Cannot load inbox: {e:#}")),
                    ),
                };
            // Names only: the values stay in its store.
            let stored = self.0.env.secrets(name).names().await.unwrap_or_else(
                |error| {
                    eprintln!(
                        "{NAME}: cannot read {name}'s secret store: {error}"
                    );
                    Vec::new()
                },
            );
            let (used, usage_error) =
                match self.usage(name, since).map(|u| u.count) {
                    None => (0, None),
                    Some(Ok(used)) => (used, None),
                    Some(Err(error)) => (0, Some(error)),
                };
            let running = conversations.as_ref().is_some_and(|conversations| {
                kept.chat
                    .as_deref()
                    .is_some_and(|chat| conversations.running(chat))
            });
            let allowance = kept.allowance(since, settings.daily_cap);
            let (apps, apps_error) = match self.0.registry.apps(name).await {
                Ok(apps) => (apps, None),
                Err(error) => {
                    (Vec::new(), Some(format!("Cannot load apps: {error}")))
                }
            };
            let error = inbox_error
                .or(apps_error)
                .or(usage_error)
                .or_else(|| read.error().map(str::to_owned));
            let status = match error {
                Some(error) => Status::Broken {
                    error,
                    paused: kept.paused(),
                },
                None => kept.status(running, used, allowance.limit()),
            };
            let triggers = read
                .live()
                .into_iter()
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
                                .and_then(|polled| polled.next)
                        }),
                    error: kept
                        .polls
                        .get(&declared.name)
                        .and_then(Polled::error)
                        .map(str::to_owned)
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
                    .map(|open| open.contains(&(name, declared.name.clone()))),
                })
                .collect();
            let mut scheduled: Vec<_> =
                kept.scheduled.values().cloned().collect();
            scheduled.sort_by(|a, b| (a.next, &a.name).cmp(&(b.next, &b.name)));
            let mut secrets: BTreeMap<_, _> = read
                .live()
                .into_iter()
                .flat_map(|live| &live.declared.secrets)
                .map(|name| (name.clone(), false))
                .collect();
            secrets.extend(stored.into_iter().map(|name| (name, true)));
            agents.push(Agent {
                apps,
                chat: kept.chat.clone(),
                secrets,
                sandbox: self.sandbox_problem(),
                notices: kept.notices.clone(),
                scheduled,
                id: name,
                name: profile.name.as_str().to_owned(),
                purpose: profile.purpose.as_str().to_owned(),
                status,
                triggers,
                versions: read.versions.clone(),
                used_today: used,
                grant: allowance.grant,
                queued: kept.queued(),
                last: kept.last.clone(),
                settings: Settings {
                    model: Some(settings.model_in(&live_models)),
                    ..settings
                },
            });
        }
        agents.sort_by(|a, b| a.name.cmp(&b.name));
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

    pub async fn edit_key(
        &self,
        agent: crate::AgentId,
        name: crate::SecretName,
        edit: heiko_ui_plugin::agents::KeyEdit,
    ) -> anyhow::Result<()> {
        use heiko_net::secrets::WriteMode;
        use heiko_ui_plugin::agents::KeyEdit;

        anyhow::ensure!(
            self.0.roster.lookup(agent).is_some(),
            "unknown agent {agent}"
        );
        let store = self.0.env.secrets(agent);
        match edit {
            KeyEdit::Add { value } => {
                store.put(&name, value.expose(), WriteMode::Add).await?
            }
            KeyEdit::Replace { value } => {
                store.put(&name, value.expose(), WriteMode::Replace).await?
            }
            KeyEdit::Remove => {
                anyhow::ensure!(
                    store.remove(name.as_str()).await?,
                    "key is already absent"
                );
            }
        }
        self.0.env.refresh();
        Ok(())
    }

    /// Carries out what the interface asked.
    pub async fn act(&self, act: Act) -> anyhow::Result<Option<Value>> {
        let now = self.0.clock.now();
        if let Some(id) = act.target() {
            anyhow::ensure!(
                self.0.roster.lookup(id).is_some(),
                "unknown agent {id}"
            );
        }
        match act {
            Act::Create {
                name,
                purpose,
                settings,
                servers,
            } => {
                let settings =
                    settings.unwrap_or_else(|| self.0.env.defaults());
                let profile = self
                    .0
                    .roster
                    .create(name, purpose, servers, settings)
                    .await?;
                self.0.env.refresh();
                return Ok(Some(json!({"agent":profile.name,"id":profile.id})));
            }
            Act::Chat { agent } => {
                return Ok(Some(json!({"run":self.chat(agent).await?})));
            }
            Act::Say { agent, text } => {
                let (conversations, chat) = self.open_chat(agent).await?;
                conversations
                    .steer(
                        agent.scope(),
                        heiko_agent::tool::RunId(chat.into()),
                        text.0,
                    )
                    .await?;
                return Ok(None);
            }
            Act::Configure { agent, change } => {
                self.0
                    .roster
                    .update_settings(agent, move |settings| {
                        change.apply(settings)
                    })
                    .await?;
            }
            Act::Rename { agent, name } => {
                self.0.roster.rename(agent, name).await?
            }
            Act::SubmitApp { agent, submit } => {
                self.0.registry.submit_app(agent, submit).await?;
                return Ok(None);
            }
            Act::RevertApp { agent, target } => {
                self.0.registry.revert_app(agent, target).await?;
                return Ok(None);
            }
            Act::Install { agent, files } => {
                let version = self.0.registry.install(agent, files).await?;
                return Ok(Some(serde_json::to_value(version)?));
            }
            Act::AllowMore { agent, expected } => {
                self.0
                    .store
                    .transact(agent, |kept| {
                        let clock = self.0.clock.as_ref();
                        let since = clock::midnight(clock, clock.now());
                        let settings = self
                            .0
                            .roster
                            .settings(agent)
                            .context("unknown agent")?;
                        kept.allow_more(since, settings.daily_cap, expected)
                    })
                    .await?;
            }
            Act::Answer {
                agent,
                notice,
                answer,
            } => self.answer(agent, notice, &answer).await?,
            Act::Dismiss { agent, notice } => {
                self.dismiss(agent, notice).await?;
            }
            Act::Unschedule { agent, schedule } => {
                self.0
                    .store
                    .transact(agent, |kept| {
                        let removed = kept
                            .scheduled
                            .extract_if(.., |_, item| item.id == schedule)
                            .next();
                        anyhow::ensure!(
                            removed.is_some(),
                            "That schedule changed or already ended. Check the current list."
                        );
                        Ok(())
                    })
                    .await?;
            }
            Act::Pause { agent } => {
                self.0
                    .store
                    .update(agent, |kept| kept.delivery = Delivery::Paused)
                    .await?
            }
            Act::Resume { agent } => {
                self.0
                    .store
                    .update(agent, |kept| kept.delivery = Delivery::Open)
                    .await?
            }
            Act::Command {
                agent,
                command,
                args,
                from,
            } => {
                let live = self.0.registry.live(agent).ok_or_else(|| {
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
                self.enqueue_seq(agent, |seq| Event {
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
}

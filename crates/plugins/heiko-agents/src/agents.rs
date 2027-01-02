//! The agents on this host (ADR 0037): what wakes each one, the events
//! that wait for its next turn, and the turns that hear them.
//!
//! Every second each agent's schedules that came due fire, those its
//! `agent.luau` declares and those it scheduled itself (`scheduled`),
//! and its queue is looked at. Its events wait a coalescing window from the
//! oldest, then go to its conversation as one message from heiko, unless
//! a turn of it is going (they wait for the next), the person paused it,
//! or it used its day's cap. An event leaves the queue once the turn
//! that hears it started: heiko closed before then delivers it again.
//!
//! Polls run beside the ticks, each in a task of its own, so a slow one
//! holds up nothing else; what one finds joins the queue when it ends.
//! Each declared MCP resource has a watch task of its own.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

use anyhow::Context;
use heiko_ui_plugin::{
    AgentName,
    Conversations,
    PluginHost,
    ScopedHostCx,
    Turn,
    Waking,
    agents::{AgentId, Directory, Identity, authored::Edition},
    host::RequestId,
};
use serde_json::{Value, json};
use tokio::{sync::Mutex, task::JoinSet};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    Act,
    Agent,
    AgentAction,
    AgentsUi,
    DeliveryControl,
    NAME,
    Overview,
    Settings,
    Status,
    clock::{self, Clock, SystemClock},
    env::{Env, HostEnv},
    event::{Batch, Event, Kind},
    poll,
    registry::{Live, Program, Registry, Rule},
    roster::Roster,
    state::{Delivery, Kept, Offer, Ready, Store},
};

pub(crate) mod scheduled;
pub(crate) mod talk;

mod app_harness;
mod apps;
mod chat;
mod jobs;
mod polling;
mod resources;
mod watchers;
mod work;
mod worked;
use jobs::Jobs;
use watchers::Watch;
#[cfg(feature = "testing")]
pub use work::adopt_change;

/// How often schedules and queues are looked at.
const TICK: Duration = Duration::from_secs(1);

/// How long a day's use, as counted, is good for.
const USE_FOR: i64 = 30;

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
    work: work::WorkStore,
    /// The tokens each agent used today, as last counted, and when.
    used: std::sync::Mutex<BTreeMap<AgentId, Usage>>,
    /// At most one negative receipt per agent, never persisted across restart.
    missed: std::sync::Mutex<BTreeMap<AgentId, (RequestId, i64)>>,
    /// The polls going now, by agent and trigger.
    polling: Jobs<(AgentId, Edition, String)>,
    /// The polls' tasks.
    tasks: Mutex<JoinSet<()>>,
    /// Where each agent's home is kept, one directory each.
    /// The `bwrap` its commands run in; without one that can make a
    /// sandbox here, why, and they have no command tools.
    sandbox: Result<Arc<crate::sandbox::Sandbox>, String>,
    /// The MCP resources watched, by agent and trigger.
    resources: watchers::WatcherPool,
    shutdown: CancellationToken,
    ticking: Jobs<AgentId>,
    deciding: Jobs<(AgentId, crate::NoticeId)>,
    calendar: std::sync::Mutex<Option<apps::Calendar>>,
    live_views: app_harness::LiveViewCache,
    /// Where the MCP servers of each app run.
    app_homes: PathBuf,
    /// The chats of apps where a turn is going on.
    chatting: Jobs<heiko_ui_plugin::agents::apps::AppId>,
    chores: Jobs<()>,
}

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
        )
        .await?;
        agents.ensure_default_lead().await?;
        Ok(agents)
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
        let dir = self.0.roster.home(agent)?;
        let sandbox =
            self.0.sandbox.clone().map(|launcher| {
                heiko_ui_plugin::RepoLauncher { dir, launcher }
            });
        Some(heiko_ui_plugin::agents::ServerAccess {
            holder: agent.into(),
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
        // heiko works without its first page.
        if let Err(error) = self.ensure_company().await {
            eprintln!(
                "{}: cannot install the Company app: {error:#}",
                crate::NAME
            );
        }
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

    /// Enabled MCP servers reported by the host, when available.
    pub(crate) async fn mcp_servers(
        &self,
    ) -> Option<std::collections::BTreeSet<String>> {
        self.0.env.mcp_servers().await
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
        let work = work::WorkStore::open(&dir.join("work")).await?;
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
                work,
                used: std::sync::Mutex::default(),
                missed: Default::default(),
                polling: Jobs::default(),
                tasks: Mutex::default(),
                sandbox: bwrap
                    .map(|bwrap| Arc::new(crate::sandbox::Sandbox { bwrap })),
                resources: watchers::WatcherPool::default(),
                shutdown: shutdown.clone(),
                ticking: Jobs::default(),
                deciding: Jobs::default(),
                calendar: Default::default(),
                live_views: Default::default(),
                app_homes: dir.join("app-homes"),
                chatting: Jobs::default(),
                chores: Jobs::default(),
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

    /// Each agent's active program and apps.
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
        self.0.resources.retain_agents(&roster);
        self.refresh_apps(now, ticks);
        self.dispatch_chats(now, ticks).await;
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
        read: Arc<Program>,
        now: i64,
    ) -> anyhow::Result<bool> {
        let read = self.0.registry.ready(name, read).await?;
        let active = |kept: &Kept| {
            read.live()
                .filter(|live| Some(live.edition) == kept.definition.active())
        };
        // An idle second must not copy an inbox or thousands
        // of remembered poll keys. Only a due timer needs a transaction.
        let (timed, due, mut changed) = self
            .0
            .store
            .read(name, |kept| {
                let Some(live) = active(kept) else {
                    return (kept.due(false, now), Vec::new(), false);
                };
                let plan = &kept.cursors;
                let changed = self.0.resources.reconcile(
                    self,
                    name,
                    live,
                    plan.resources.iter().map(|(n, r)| (n, &r.kind)),
                    Self::run_watch,
                );
                let due = plan
                    .polls
                    .iter()
                    .filter(|(_, p)| p.due(now, kept))
                    .map(|(n, p)| (n.clone(), p.kind.clone()))
                    .collect();
                (kept.due(true, now), due, changed)
            })
            .await?;
        if timed {
            let clock = self.0.clock.as_ref();
            changed |= self
                .0
                .store
                .commit(name, |kept| {
                    if active(kept).is_some() {
                        kept.fire_due(name, clock, now);
                    }
                    kept.fire_scheduled(name, clock, now);
                    Ok(())
                })
                .await?
                .1;
        }
        if let Some(live) = read.live() {
            self.start_polls(name, live, due).await;
        }
        changed |= self.dispatch_work(&name.into(), now).await?;
        self.collect_changes(name).await?;
        changed |= self.deliver_work(name).await?;
        let since = clock::midnight(self.0.clock.as_ref(), now);
        let old = self.usage(name, since);
        let current = old.as_ref().filter(|sample| {
            (0..USE_FOR).contains(&now.saturating_sub(sample.measured))
        });
        let settings = self.roster().settings(name).context("unknown agent")?;
        let kept = self.0.store.snapshot(name).await?;
        let ready = kept.ready(now, settings.window_secs).and_then(|ready| {
            let chats = self.0.env.conversations()?;
            let running =
                kept.chat.as_deref().is_some_and(|run| chats.running(run));
            let cap = kept.allowance(since, settings.daily_cap).limit();
            let capped = current
                .is_some_and(|s| !matches!(s.count, Ok(used) if used < cap));
            Some((ready, chats, kept.paused() || running || capped))
        });
        // A receipt retires an accepted batch even when another turn
        // would be blocked by the cap, a running chat, or a pause.
        let start = match ready {
            Some((Ready::Retry(offer), ref chats, blocked))
                if self
                    .acknowledged(name, offer, chats.as_ref(), blocked, now)
                    .await? =>
            {
                changed |=
                    self.finish_delivery(name, Waking::Started, now).await?;
                None
            }
            Some((ready, chats, false)) => Some((ready, chats)),
            _ => None,
        };
        if let Some((ready, chats)) = start {
            changed |= self.deliver(name, now, ready, chats, settings).await?;
            changed |= old.map(|sample| sample.count)
                != self.usage(name, since).map(|sample| sample.count);
        } else if current.is_none() {
            let sample = self.measure_usage(name, now, since).await;
            changed |= old.map(|old| old.count) != Some(sample.count);
        }
        Ok(changed)
    }

    /// Check immediately after a restart, an attempted submission or a
    /// resume. A late acceptance can still arrive while delivery is blocked.
    async fn acknowledged(
        &self,
        agent: AgentId,
        offer: &Offer,
        chats: &dyn Conversations,
        blocked: bool,
        now: i64,
    ) -> anyhow::Result<bool> {
        let missed = || self.0.missed.lock().expect("not poisoned");
        if blocked
            && missed().get(&agent).is_some_and(|(request, at)| {
                *request == offer.request
                    && (0..5).contains(&now.saturating_sub(*at))
            })
        {
            return Ok(false);
        }
        missed().remove(&agent);
        let received = chats.received(agent, &offer.run, offer.request).await?;
        if blocked && !received {
            missed().insert(agent, (offer.request, now));
        }
        Ok(received)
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

    pub(crate) async fn saved_chat(
        &self,
        agent: AgentId,
    ) -> anyhow::Result<Option<String>> {
        self.0.store.read(agent, |kept| kept.chat.clone()).await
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
        let known = self.saved_chat(agent).await?;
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

    pub(crate) async fn admit(
        &self,
        actor: heiko_ui_plugin::agents::Actor,
        run: &str,
        request: RequestId,
    ) -> anyhow::Result<bool> {
        match self.admit_chat(actor, run, request).await? {
            Some(admitted) => Ok(admitted),
            None => self.admit_inbox(actor, run, request).await,
        }
    }

    /// The host has claimed the run and finished preparing it. A prior display
    /// count can defer an attempt but never grants permission for a new turn.
    async fn admit_inbox(
        &self,
        actor: heiko_ui_plugin::agents::Actor,
        run: &str,
        request: RequestId,
    ) -> anyhow::Result<bool> {
        let clock = self.0.clock.as_ref();
        let now = clock.now();
        let since = clock::midnight(clock, now);
        let sample = self.measure_usage(actor.id, now, since).await;
        self.0
            .store
            .read(actor.id, |kept| {
                anyhow::ensure!(
                    kept.pending(actor, run, request),
                    "Inbox delivery is no longer pending"
                );
                let settings = self
                    .roster()
                    .settings(actor.id)
                    .context("Unknown agent")?;
                let cap = kept.allowance(since, settings.daily_cap).limit();
                Ok(!kept.paused()
                    && clock::midnight(clock, clock.now()) == since
                    && sample.count.is_ok_and(|used| used < cap))
            })
            .await?
    }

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
        now: i64,
        ready: Ready<'_>,
        conversations: Arc<dyn Conversations>,
        settings: Settings,
    ) -> anyhow::Result<bool> {
        let retry = Delivery::RetryAt(now.saturating_add(30));
        let offer = match ready {
            Ready::Retry(offer) => Box::new(offer.clone()),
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
            Ok(Waking::Busy) => Ok(false),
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

    /// The agents as every interface shows them, including live-subscribed
    /// apps hydrated against current harness state.
    pub async fn overview(&self) -> Overview {
        let mut overview = self.overview_raw().await;
        self.hydrate_live_apps(&mut overview).await;
        overview
    }

    pub(super) async fn overview_raw(&self) -> Overview {
        let now = self.0.clock.now();
        let since = clock::midnight(self.0.clock.as_ref(), now);
        let conversations = self.0.env.conversations();
        let live_models = self.live_models();
        let mut agents = Vec::new();
        let mut handoffs = Vec::new();
        let answering = self.0.work.answering().await.unwrap_or_else(|error| {
            eprintln!("{NAME}: cannot read the chats of apps: {error:#}");
            Vec::new()
        });
        for (profile, settings, read) in self.0.registry.profiles() {
            let name = profile.id;
            let (kept, inbox_error) = match self.0.store.snapshot(name).await {
                Ok(kept) => (kept, None),
                Err(e) => {
                    (Arc::default(), Some(format!("Cannot load inbox: {e:#}")))
                }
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
                    || answering.iter().any(|(agent, run)| {
                        *agent == name && conversations.running(run)
                    })
            });
            let allowance = kept.allowance(since, settings.daily_cap);
            let work_error = match self.0.work.handoffs(&name.into()).await {
                Ok(orders) => {
                    handoffs.extend(orders);
                    None
                }
                Err(error) => Some(format!("Cannot load handoffs: {error:#}")),
            };
            let error = inbox_error
                .or(work_error)
                .or(usage_error)
                .or_else(|| read.error().map(str::to_owned));
            let status = match error {
                Some(error) => Status::Broken {
                    error,
                    paused: kept.paused(),
                },
                None => kept.status(running, used, allowance.limit()),
            };
            let triggers = read.live().map_or_else(Vec::new, |live| {
                live.declared
                    .triggers
                    .iter()
                    .map(|rule| self.present(name, live.edition, &kept, rule))
                    .collect()
            });
            let scheduled = kept.timers();
            agents.push(Agent {
                chat: kept.chat.clone(),
                secrets: stored.into_iter().collect(),
                sandbox: self.sandbox_problem(),
                notices: kept.notices.clone(),
                scheduled,
                id: name,
                name: profile.name.as_str().to_owned(),
                purpose: profile.purpose.as_str().to_owned(),
                status,
                triggers,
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
        let apps = self.0.registry.apps().await.unwrap_or_else(|error| {
            eprintln!("{NAME}: cannot list the apps: {error:#}");
            Vec::new()
        });
        let mut chats = Vec::new();
        for app in &apps {
            let id = &app.target.app;
            match self.shown_chat(id, app.made_by).await {
                Ok(chat) => chats.push(chat),
                Err(error) => {
                    eprintln!(
                        "{NAME}: cannot read the chat of {id}: {error:#}"
                    );
                }
            }
            let sender = heiko_ui_plugin::agents::work::Sender::App(id.clone());
            match self.0.work.handoffs(&sender).await {
                Ok(orders) => handoffs.extend(orders),
                Err(error) => {
                    eprintln!(
                        "{NAME}: cannot read the work of {id}: {error:#}"
                    );
                }
            }
        }
        Overview {
            agents,
            apps,
            chats,
            handoffs,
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

    /// Provision the default lead (`ceo`) agent if the roster is empty.
    /// Returns `Ok(Some(identity))` when created, or `Ok(None)` if at least
    /// one agent already exists.
    pub async fn ensure_default_lead(
        &self,
    ) -> anyhow::Result<Option<Identity>> {
        if !self.0.roster.list().is_empty() {
            return Ok(None);
        }
        let name = AgentName::try_from(crate::DEFAULT_LEAD_NAME.to_owned())
            .expect("valid default lead name");
        let purpose =
            crate::Purpose::try_from(crate::DEFAULT_LEAD_PURPOSE.to_owned())
                .expect("valid default lead purpose");
        let settings = match self.0.env.saved_settings() {
            Some(saved) => saved.defaults(&AgentsUi).unwrap_or_default(),
            None => Settings::default(),
        };
        let profile = self
            .0
            .roster
            .create(name, purpose, std::collections::BTreeSet::new(), settings)
            .await?;
        Ok(Some(profile))
    }

    /// Every team starts with the Company app, by the agent that leads. An
    /// agent can change it from then on, so it is installed only once.
    async fn ensure_company(&self) -> anyhow::Result<()> {
        let Some(luau) = self.0.env.luau_packages() else {
            return Ok(());
        };
        let team = self.0.roster.list();
        let lead = team
            .iter()
            .find(|agent| agent.name.as_str() == crate::DEFAULT_LEAD_NAME)
            .or(team.first());
        let Some(lead) = lead.map(|agent| agent.id) else {
            return Ok(());
        };
        let app = crate::COMPANY_APP
            .to_owned()
            .try_into()
            .map_err(anyhow::Error::msg)?;
        let files = luau
            .shipped_app(crate::COMPANY_APP)
            .await
            .map_err(anyhow::Error::msg)?;
        let installed = self
            .0
            .registry
            .install_app(lead, app, files, Default::default())
            .await?;
        if installed {
            self.0.env.refresh();
        }
        Ok(())
    }

    pub(crate) async fn create_agent(
        &self,
        name: AgentName,
        purpose: crate::Purpose,
        servers: std::collections::BTreeSet<String>,
        settings: Option<Settings>,
    ) -> anyhow::Result<Identity> {
        let settings = match (settings, self.0.env.saved_settings()) {
            (Some(explicit), _) => explicit,
            (None, Some(saved)) => saved.defaults(&AgentsUi)?,
            (None, None) => Settings::default(),
        };
        let profile = self
            .0
            .roster
            .create(name, purpose, servers, settings)
            .await?;
        self.0.env.refresh();
        Ok(profile)
    }

    /// Carries out what the interface asked.
    pub async fn act(&self, act: Act) -> anyhow::Result<Option<Value>> {
        let (agent, action) = match act {
            Act::For { agent, operation } => (agent, operation),
            Act::App(action) => return self.app_action(action).await,
            Act::Defaults { change } => {
                self.0
                    .env
                    .saved_settings()
                    .context("This host saves no settings")?
                    .update_defaults(&AgentsUi, move |settings| {
                        change.apply(settings)
                    })
                    .await?;
                self.0.env.refresh();
                return Ok(None);
            }
            Act::Create {
                name,
                purpose,
                settings,
                servers,
            } => {
                let profile =
                    self.create_agent(name, purpose, servers, settings).await?;
                return Ok(Some(json!({"agent":profile.name,"id":profile.id})));
            }
        };
        anyhow::ensure!(
            self.0.roster.lookup(agent).is_some(),
            "unknown agent {agent}"
        );
        match action {
            AgentAction::Chat => {
                return Ok(Some(json!({"run":self.chat(agent).await?})));
            }
            AgentAction::Say(text) => {
                let (conversations, chat) = self.open_chat(agent).await?;
                conversations
                    .steer(
                        agent.scope(),
                        heiko_agent::tool::RunId(chat.into()),
                        heiko_agent::agent::Prompt::new(text.0),
                    )
                    .await?;
                return Ok(None);
            }
            AgentAction::Configure(change) => {
                self.0
                    .roster
                    .update_settings(agent, move |settings| {
                        change.apply(settings)
                    })
                    .await?;
            }
            AgentAction::Rename(name) => {
                self.0.roster.rename(agent, name).await?
            }
            AgentAction::AllowMore(expected) => {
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
            AgentAction::Repository { notice, decision } => {
                self.decide_repository(agent, notice, decision).await?;
            }
            AgentAction::Answer { notice, answer } => {
                self.answer(agent, notice, answer).await?
            }
            AgentAction::Dismiss(notice) => {
                self.dismiss(agent, notice).await?;
            }
            AgentAction::Unschedule(schedule) => {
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
            AgentAction::Delivery(control) => {
                let delivery = match control {
                    DeliveryControl::Pause => Delivery::Paused,
                    DeliveryControl::Resume => {
                        // An explicit retry can probe the meter immediately.
                        let mut used =
                            self.0.used.lock().expect("not poisoned");
                        if used
                            .get(&agent)
                            .is_some_and(|sample| sample.count.is_err())
                        {
                            used.remove(&agent);
                        }
                        Delivery::Open
                    }
                };
                self.0
                    .store
                    .update(agent, |kept| kept.delivery = delivery)
                    .await?
            }
            AgentAction::Command {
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
                            Rule::Command { command: named, .. }
                                if *named == command
                        )
                    })
                    .ok_or_else(|| {
                        anyhow::anyhow!("{agent} has no command /{command}")
                    })?;
                let trigger_name = trigger.name.clone();
                let now = self.0.clock.now();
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

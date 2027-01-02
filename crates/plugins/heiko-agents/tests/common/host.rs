//! A recording host for the agents integration suite.
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use heiko_agents::{AgentId, env::Env};
use heiko_net::secrets::SecretStore;
use heiko_ui_plugin::{
    Completion,
    Conversations,
    Ended,
    ResourceWatch,
    SavedSettings,
    Turn,
    WatchError,
    agents::{
        apps::AppId,
        github,
        work::{Checkout, CheckoutStatus, Sender},
    },
    forge::RepositoryName,
    registry::HostFuture,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// Inject faults at real work transaction boundaries. Open an existing
/// host store so a typo cannot create an unrelated test database.
pub async fn work_database(home: &Path) -> sqlx::SqlitePool {
    sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(home.join("state/work/work.sqlite")),
        )
        .await
        .unwrap()
}

pub async fn pending_work(db: &sqlx::SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM pending")
        .fetch_one(db)
        .await
        .unwrap()
}

#[derive(Default)]
pub struct Delay {
    pub entered: tokio::sync::Notify,
    pub peer_started: tokio::sync::Notify,
    pub resume: tokio::sync::Notify,
    pub attempts: AtomicUsize,
}

#[derive(Default)]
pub struct Github {
    pub grants: Vec<RepositoryName>,
    pub checks: usize,
    pub reads: Vec<github::Read>,
    pub answer: Value,
}

/// An agent's session in the chat of an app.
pub struct Seat {
    pub agent: AgentId,
    pub app: AppId,
    pub turns: u32,
    /// None while it works.
    pub ended: Option<Completion>,
    pub closed: bool,
}

#[derive(Default)]
pub struct Seats {
    pub by_run: BTreeMap<String, Seat>,
}

impl Seats {
    /// The session that works now, if any.
    pub fn working(&self) -> Option<(&String, &Seat)> {
        self.by_run.iter().find(|(_, seat)| seat.ended.is_none())
    }

    pub fn end(&mut self, run: &str, completion: Completion) {
        let seat = self.by_run.get_mut(run).expect("a session");
        seat.turns += 1;
        seat.ended = Some(completion);
    }
}

#[derive(Default)]
pub struct Conversation {
    pub seats: Mutex<Seats>,
    control: Mutex<Option<Arc<dyn heiko_ui_plugin::agents::AgentsControl>>>,
    pub github: Mutex<Github>,
    pub delay: std::sync::OnceLock<Delay>,
    pub running: AtomicBool,
    pub lookups: AtomicUsize,
    pub refuse: AtomicBool,
    pub lose_reply: AtomicBool,
    pub attempts: AtomicUsize,
    /// The host cannot open this agent’s chat.
    pub no_chat: AtomicBool,
    pub primary: std::sync::OnceLock<AgentId>,
    pub checkouts: Mutex<VecDeque<(Checkout, anyhow::Result<CheckoutStatus>)>>,
    pub turns: Mutex<Vec<Turn>>,
    pub messages: Mutex<
        Vec<(heiko_ui_plugin::OwnerId, heiko_agent::tool::RunId, String)>,
    >,
}

impl Conversations for Conversation {
    fn github_access(
        &self,
        agent: AgentId,
    ) -> HostFuture<'_, anyhow::Result<Vec<RepositoryName>>> {
        assert_eq!(self.primary.get(), Some(&agent));
        let mut forge = self.github.lock().unwrap();
        forge.checks += 1;
        let grants = forge.grants.clone();
        Box::pin(async move { Ok(grants) })
    }

    fn github(
        &self,
        caller: github::Caller,
        read: github::Read,
    ) -> HostFuture<'_, anyhow::Result<Value>> {
        assert_eq!(
            caller,
            github::Caller::Program(*self.primary.get().unwrap())
        );
        let mut forge = self.github.lock().unwrap();
        let allowed = forge.grants.contains(&read.repo);
        forge.reads.push(read);
        let answer = forge.answer.clone();
        Box::pin(async move {
            anyhow::ensure!(allowed, "GitHub read revoked");
            Ok(answer)
        })
    }

    fn checkout_status<'a>(
        &'a self,
        agent: AgentId,
        work: &'a Checkout,
    ) -> HostFuture<'a, anyhow::Result<CheckoutStatus>> {
        assert_eq!(self.primary.get(), Some(&agent));
        let (expected, status) = self
            .checkouts
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected checkout watch");
        assert_eq!(work, &expected);
        Box::pin(async move { status })
    }

    fn steer(
        &self,
        owner: heiko_ui_plugin::OwnerId,
        run: heiko_agent::tool::RunId,
        prompt: heiko_agent::agent::Prompt,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        assert!(matches!(
            prompt.source(),
            heiko_ai::message::InputSource::Person
        ));
        let text = prompt.text;
        self.messages.lock().unwrap().push((owner, run, text));
        Box::pin(async { Ok(()) })
    }

    fn chat(
        &self,
        agent: AgentId,
        _run: Option<&str>,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        let chat = format!("chat-of-{agent}");
        let gone = self.no_chat.load(Ordering::SeqCst);
        Box::pin(async move {
            if gone {
                anyhow::bail!("no chat for {chat}");
            }
            Ok(chat)
        })
    }

    fn app_chat<'a>(
        &'a self,
        agent: AgentId,
        app: &'a AppId,
        run: Option<&'a str>,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        Box::pin(async move {
            anyhow::ensure!(
                !self.no_chat.load(Ordering::SeqCst),
                "no chat for {app}"
            );
            let mut seats = self.seats.lock().unwrap();
            if let Some(run) = run
                && let Some(seat) = seats.by_run.get(run)
                && !seat.closed
            {
                assert_eq!((&seat.agent, &seat.app), (&agent, app));
                return Ok(run.to_owned());
            }
            let run = format!("seat-{}", seats.by_run.len());
            seats.by_run.insert(
                run.clone(),
                Seat {
                    agent,
                    app: app.clone(),
                    turns: 0,
                    ended: Some(Completion::Done {
                        text: String::new(),
                    }),
                    closed: false,
                },
            );
            Ok(run)
        })
    }

    fn ended<'a>(
        &'a self,
        agent: AgentId,
        run: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Option<Ended>>> {
        Box::pin(async move {
            let seats = self.seats.lock().unwrap();
            let seat = seats.by_run.get(run).expect("a session");
            assert_eq!(seat.agent, agent);
            Ok(seat.ended.clone().map(|completion| Ended {
                turns: seat.turns,
                completion,
            }))
        })
    }

    fn running(&self, run: &str) -> bool {
        if let Some(seat) = self.seats.lock().unwrap().by_run.get(run) {
            return seat.ended.is_none();
        }
        self.running.load(Ordering::SeqCst)
            && self
                .primary
                .get()
                .is_some_and(|id| run == format!("chat-of-{id}"))
    }

    fn received<'a>(
        &'a self,
        agent: AgentId,
        run: &'a str,
        request: heiko_ui_plugin::host::RequestId,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        let received = self.turns.lock().unwrap().iter().any(|t| {
            t.actor.id == agent && t.run == run && t.request == request
        });
        Box::pin(async move { Ok(received) })
    }

    fn turn(
        &self,
        turn: Turn,
    ) -> HostFuture<'_, anyhow::Result<heiko_ui_plugin::Waking>> {
        let seated = self.seats.lock().unwrap().by_run.contains_key(&turn.run);
        if !seated {
            assert_eq!(turn.run, format!("chat-of-{}", turn.actor.id));
        }
        Box::pin(async move {
            if let Some(delay) = self.delay.get() {
                if self.primary.get() == Some(&turn.actor.id) {
                    if delay.attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                        delay.entered.notify_one();
                        delay.resume.notified().await;
                    }
                } else {
                    delay.peer_started.notify_one();
                }
            }
            use heiko_ui_plugin::Waking;
            if self.no_chat.load(Ordering::SeqCst)
                || self.refuse.load(Ordering::SeqCst)
            {
                anyhow::bail!("the run is unavailable");
            }
            let control = self
                .control
                .lock()
                .unwrap()
                .clone()
                .expect("bind test host");
            if seated {
                let seats = self.seats.lock().unwrap();
                let seat = &seats.by_run[&turn.run];
                assert_eq!(seat.agent, turn.actor.id);
                if seat.closed {
                    return Ok(Waking::Gone);
                }
                if seat.ended.is_none() {
                    return Ok(Waking::Busy);
                }
            }
            if !control.admit(turn.actor, &turn.run, turn.request).await? {
                return Ok(Waking::Busy);
            }
            self.attempts.fetch_add(1, Ordering::SeqCst);
            let mut turns = self.turns.lock().unwrap();
            if let Some(accepted) = turns
                .iter()
                .find(|t| t.run == turn.run && t.request == turn.request)
            {
                assert_eq!(
                    accepted.input, turn.input,
                    "a retry changed its batch"
                );
                return Ok(Waking::Started);
            }
            if seated {
                let mut seats = self.seats.lock().unwrap();
                seats.by_run.get_mut(&turn.run).unwrap().ended = None;
            }
            turns.push(turn);
            if self.lose_reply.swap(false, Ordering::SeqCst) {
                anyhow::bail!("host closed after accepting the input");
            }
            Ok(Waking::Started)
        })
    }
}

/// The server `ci`: what its resource holds, and its watches.
pub struct Server {
    /// It says when its resources change.
    pub subscribes: AtomicBool,
    /// Its connection changed: a watch it refused may be tried again.
    pub reconnected: tokio::sync::Notify,
    build: Mutex<String>,
    watchers: Mutex<Vec<mpsc::UnboundedSender<()>>>,
    /// Watches held now.
    pub watching: Arc<AtomicUsize>,
    /// Where it was asked from, each watch.
    pub asked: Mutex<Vec<(AgentId, String, String)>>,
}

impl Server {
    pub fn new(subscribes: bool) -> Arc<Self> {
        Arc::new(Self {
            subscribes: AtomicBool::new(subscribes),
            reconnected: tokio::sync::Notify::new(),
            build: Mutex::new("green".into()),
            watchers: Mutex::default(),
            watching: Arc::default(),
            asked: Mutex::default(),
        })
    }

    /// Sets what the resource holds, and says it changed, though it
    /// may be what it held.
    pub fn set(&self, build: &str) {
        build.clone_into(&mut self.build.lock().unwrap());
        self.watchers
            .lock()
            .unwrap()
            .retain(|watcher| watcher.send(()).is_ok());
    }

    /// Ends every watch, as a connection that drops does.
    pub fn drop_connection(&self) {
        self.watchers.lock().unwrap().clear();
    }
}

/// Counts a watch held until it drops.
struct Held(Arc<AtomicUsize>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct Host {
    settings: SavedSettings,
    pub conversation: Arc<Conversation>,
    config: PathBuf,
    server: Arc<Server>,
    charges: Mutex<Vec<(AgentId, i64, u64)>>,
    pub usage_unavailable: AtomicBool,
    pub counts: AtomicUsize,
    /// What each tool answers next, in turn; none is a failure.
    answers: Mutex<BTreeMap<String, VecDeque<Result<Value, String>>>>,
    pub delay_next_call: Mutex<Option<Arc<Delay>>>,
    pub tracker:
        std::sync::OnceLock<Arc<dyn heiko_ui_plugin::agents::work::Tracker>>,
    /// The tools called outside a run: where, which, with what.
    pub called: Mutex<Vec<(Sender, String, Value)>>,
    /// The artifact grants stored, by run.
    pub grants: Mutex<Vec<(String, Value)>>,
    /// Enabled MCP servers reported by the host when wired.
    pub mcp_servers: Mutex<Option<std::collections::BTreeSet<String>>>,
}

impl Host {
    pub fn bind(&self, agents: heiko_agents::Agents) -> heiko_agents::Agents {
        *self.conversation.control.lock().unwrap() =
            Some(Arc::new(agents.downgrade()));
        agents
    }

    pub async fn open(
        self: &Arc<Self>,
        home: &Path,
        clock: Arc<heiko_agents::clock::FakeClock>,
    ) -> heiko_agents::Agents {
        self.bind(
            heiko_agents::Agents::at(
                home.to_owned(),
                home.join("state"),
                self.clone(),
                clock,
            )
            .await
            .unwrap(),
        )
    }

    pub fn new(config: &Path) -> Arc<Self> {
        Self::with_server(config, Server::new(false))
    }
    pub fn with_server(config: &Path, server: Arc<Server>) -> Arc<Self> {
        Arc::new(Self {
            config: config.to_owned(),
            server,
            settings: SavedSettings::in_memory(),
            conversation: Default::default(),
            charges: Default::default(),
            usage_unavailable: Default::default(),
            counts: Default::default(),
            answers: Default::default(),
            delay_next_call: Default::default(),
            tracker: Default::default(),
            called: Default::default(),
            grants: Default::default(),
            mcp_servers: Default::default(),
        })
    }
    pub fn charge(&self, agent: AgentId, at: i64, tokens: u64) {
        self.charges.lock().unwrap().push((agent, at, tokens));
    }
    pub fn answer(&self, tool: &str, answer: Result<Value, String>) {
        self.answers
            .lock()
            .unwrap()
            .entry(tool.to_owned())
            .or_default()
            .push_back(answer);
    }
}

impl Env for Host {
    fn tracker(&self) -> Option<&dyn heiko_ui_plugin::agents::work::Tracker> {
        self.tracker.get().map(AsRef::as_ref)
    }

    fn saved_settings(&self) -> Option<&SavedSettings> {
        Some(&self.settings)
    }

    fn mcp_servers(
        &self,
    ) -> HostFuture<'_, Option<std::collections::BTreeSet<String>>> {
        let servers = self.mcp_servers.lock().unwrap().clone();
        Box::pin(async move { servers })
    }
    fn refresh(&self) {}

    fn used_since(
        &self,
        agent: AgentId,
        since: i64,
    ) -> HostFuture<'_, anyhow::Result<u64>> {
        self.counts.fetch_add(1, Ordering::SeqCst);
        if self.usage_unavailable.load(Ordering::SeqCst) {
            return Box::pin(async { anyhow::bail!("meter offline") });
        }
        let used = self
            .charges
            .lock()
            .unwrap()
            .iter()
            .filter(|(owner, at, _)| *owner == agent && *at >= since)
            .map(|(_, _, tokens)| tokens)
            .sum();
        Box::pin(async move { Ok(used) })
    }

    fn conversations(&self) -> Option<Arc<dyn Conversations>> {
        Some(self.conversation.clone())
    }

    fn luau_packages(
        &self,
    ) -> Option<Arc<dyn heiko_ui_plugin::luau::LuauPackages>> {
        Some(Arc::new(heiko_luau_plugins::LuauPackageRuntime))
    }

    fn grant<'a>(
        &'a self,
        run: &'a str,
        grant: heiko_tools::artifact_grant::ArtifactGrant,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        let record = serde_json::to_value(
            heiko_tools::artifact_grant::ArtifactRecord::ArtifactGrant(grant),
        )
        .expect("artifact grant serializes");
        self.grants.lock().unwrap().push((run.to_owned(), record));
        Box::pin(async { Ok(()) })
    }

    fn secrets(&self, agent: heiko_ui_plugin::agents::AgentId) -> SecretStore {
        SecretStore::of_agent(&self.config, agent)
    }

    fn call_tool<'a>(
        &'a self,
        access: &'a heiko_ui_plugin::agents::ServerAccess,
        name: &'a str,
        args: Value,
    ) -> HostFuture<'a, Result<Value, String>> {
        self.called.lock().unwrap().push((
            access.holder.clone(),
            name.to_owned(),
            args,
        ));
        let answer = self
            .answers
            .lock()
            .unwrap()
            .get_mut(name)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| Err(format!("{name} has no answer")));
        let pause = self.delay_next_call.lock().unwrap().take();
        Box::pin(async move {
            if let Some(pause) = pause {
                pause.entered.notify_one();
                pause.resume.notified().await;
            }
            answer
        })
    }
    fn watch_resource<'a>(
        &'a self,
        access: &'a heiko_ui_plugin::agents::ServerAccess,
        server: &'a str,
        uri: &'a str,
    ) -> HostFuture<'a, Result<ResourceWatch, WatchError>> {
        Box::pin(async move {
            self.server.asked.lock().unwrap().push((
                access.holder.agent().expect("an agent watches"),
                server.to_owned(),
                uri.to_owned(),
            ));
            if !self.server.subscribes.load(Ordering::SeqCst) {
                return Err(WatchError::Unsupported(
                    "MCP server ci does not say when a resource changes: a \
                     poll can read it instead"
                        .into(),
                ));
            }
            let (sender, updates) = mpsc::unbounded_channel();
            self.server.watchers.lock().unwrap().push(sender);
            self.server.watching.fetch_add(1, Ordering::SeqCst);
            Ok(ResourceWatch::new(
                updates,
                Held(self.server.watching.clone()),
            ))
        })
    }

    fn server_changed<'a>(
        &'a self,
        _access: &'a heiko_ui_plugin::agents::ServerAccess,
        _server: &'a str,
    ) -> HostFuture<'a, ()> {
        Box::pin(self.server.reconnected.notified())
    }

    fn read_resource<'a>(
        &'a self,
        _access: &'a heiko_ui_plugin::agents::ServerAccess,
        _server: &'a str,
        uri: &'a str,
    ) -> HostFuture<'a, Result<Value, String>> {
        let build = self.server.build.lock().unwrap().clone();
        Box::pin(async move {
            Ok(json!({ "contents": [{
                "uri": uri,
                "mimeType": "application/json",
                "text": json!({ "build": build }).to_string(),
            }] }))
        })
    }
}

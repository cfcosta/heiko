//! An agent's events, from what wakes it to the turn that hears them
//! (ADR 0037): schedules that come due and catch up, commands, the
//! coalescing window, a turn that is going, the daily cap, making an
//! agent, and polls.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use heiko_agents::{
    Act,
    Agents,
    Settings,
    Status,
    clock::FakeClock,
    env::Env,
    event::Message,
};
use heiko_net::secrets::SecretStore;
use heiko_testing::block_on_io;
use heiko_ui_plugin::{
    By,
    Conversations,
    CreatedRepo,
    RepoId,
    Turn,
    registry::HostFuture,
};
use heiko_vcs::{CheckoutRepo, Identity};
use serde_json::{Value, json};

/// 2026-10-12T08:00:00Z, a Monday, in UTC.
const MONDAY_EIGHT: i64 = 1_791_792_000;

const AGENT: &str = r#"
local heiko = require("heiko")
return heiko.agent { triggers = {
    hourly = { every = "1h" },
    morning = { at = "09:00" },
    hello = { command = "hello", hint = "<who>" },
    releases = {
      poll = { http = { url = "https://example.com/releases",
                        headers = { authorization = "Bearer " .. heiko.secret("github") } } },
      every = "1h",
      key = "id",
    },
    pulls = {
      poll = { tool = "mcp__github__list_pull_requests", args = { state = "open" } },
      every = "10m",
      key = "number",
    },
  },
}
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CreationBoundary {
    Before,
    After,
}

struct CreationCut {
    step: usize,
    boundary: CreationBoundary,
    reached: tokio::sync::Notify,
}

#[derive(Default)]
struct TrackedCreation {
    cut: Mutex<Option<Arc<CreationCut>>>,
    calls: [AtomicUsize; 4],
}

impl TrackedCreation {
    async fn pause(&self, step: usize, boundary: CreationBoundary) {
        let cut = self.cut.lock().unwrap().clone();
        if let Some(cut) = cut
            && cut.step == step
            && cut.boundary == boundary
        {
            cut.reached.notify_one();
            std::future::pending::<()>().await;
        }
    }

    fn counts(&self) -> [usize; 4] {
        std::array::from_fn(|i| self.calls[i].load(Ordering::SeqCst))
    }
}

#[derive(Default)]
struct Conversation {
    running: AtomicBool,
    refuse: AtomicBool,
    /// The agent's chat cannot be had, as when its repository is gone.
    no_chat: AtomicBool,
    listed: Mutex<Vec<String>>,
    turns: Mutex<Vec<Turn>>,
    creation: TrackedCreation,
}

impl Conversations for Conversation {
    fn make_repo(
        &self,
        _kind: &str,
        name: &str,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        self.listed.lock().unwrap().push(name.to_owned());
        Box::pin(async { Ok(()) })
    }

    fn make_repo_with_identity(
        &self,
        _kind: &str,
        name: &str,
    ) -> HostFuture<'_, anyhow::Result<CreatedRepo>> {
        let name = name.to_owned();
        Box::pin(async move {
            self.creation.pause(0, CreationBoundary::Before).await;
            {
                let mut listed = self.listed.lock().unwrap();
                anyhow::ensure!(
                    !listed.contains(&name),
                    "Name is already in use"
                );
                listed.push(name.clone());
            }
            self.creation.calls[0].fetch_add(1, Ordering::SeqCst);
            self.creation.pause(0, CreationBoundary::After).await;
            Ok(CreatedRepo {
                id: RepoId(format!("native-id-{name}")),
                project: format!("native-project-{name}").as_str().into(),
                name,
            })
        })
    }

    fn chat_in(&self, repo: &RepoId) -> HostFuture<'_, anyhow::Result<String>> {
        let repo = repo.clone();
        Box::pin(async move {
            self.creation.pause(2, CreationBoundary::Before).await;
            self.creation.calls[2].fetch_add(1, Ordering::SeqCst);
            self.creation.pause(2, CreationBoundary::After).await;
            Ok(format!("created-chat-{repo}"))
        })
    }

    fn chat(
        &self,
        repo: &str,
        _run: Option<&str>,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        let chat = format!("chat-of-{repo}");
        let gone = self.no_chat.load(Ordering::SeqCst);
        Box::pin(async move {
            if gone {
                anyhow::bail!("no chat for {chat}");
            }
            Ok(chat)
        })
    }

    fn running(&self, _run: &str) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    fn turn(&self, turn: Turn) -> HostFuture<'_, anyhow::Result<()>> {
        if turn.run.starts_with("created-chat-") {
            return Box::pin(async move {
                self.creation.pause(3, CreationBoundary::Before).await;
                self.creation.calls[3].fetch_add(1, Ordering::SeqCst);
                self.turns.lock().unwrap().push(turn);
                self.creation.pause(3, CreationBoundary::After).await;
                Ok(())
            });
        }
        let refused = self.refuse.load(Ordering::SeqCst);
        if !refused {
            self.turns.lock().unwrap().push(turn);
        }
        Box::pin(async move {
            if refused {
                anyhow::bail!("the run is still going");
            }
            Ok(())
        })
    }
}

#[derive(Default)]
struct Host {
    conversation: Arc<Conversation>,
    secrets: std::sync::OnceLock<SecretStore>,
    settings: Mutex<BTreeMap<String, Settings>>,
    /// What the agent's repository was charged, and when.
    charges: Mutex<Vec<(i64, u64)>>,
    /// What each tool answers next, in turn; none is a failure.
    answers: Mutex<BTreeMap<String, VecDeque<Result<Value, String>>>>,
    /// The tools called outside a run: where, which, with what.
    called: Mutex<Vec<(PathBuf, String, Value)>>,
    /// The artifact grants stored, by run.
    grants: Mutex<Vec<(String, Value)>>,
    /// Whether requests go out; else they fail, offline.
    online: AtomicBool,
    /// Optional override for `heiko.agent-policy`: `None` uses the built-in
    /// plugin, `Some(None)` disables it (fail-closed), `Some(Some(p))` injects
    /// a custom or failing policy.
    policy_override: Mutex<
        Option<Option<Arc<dyn heiko_ui_plugin::agent_policy::AgentPolicy>>>,
    >,
}

impl Host {
    fn answer(&self, tool: &str, answer: Result<Value, String>) {
        self.answers
            .lock()
            .unwrap()
            .entry(tool.to_owned())
            .or_default()
            .push_back(answer);
    }
}

impl Env for Host {
    fn refresh(&self) {}

    fn settings(&self, agent: &str) -> Settings {
        self.settings
            .lock()
            .unwrap()
            .get(agent)
            .cloned()
            .unwrap_or_default()
    }

    fn save_settings(
        &self,
        agent: &str,
        settings: Settings,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        self.settings
            .lock()
            .unwrap()
            .insert(agent.to_owned(), settings);
        Box::pin(async { Ok(()) })
    }

    fn save_created_settings(
        &self,
        repo: &CreatedRepo,
        settings: Settings,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        let name = repo.name.clone();
        Box::pin(async move {
            let creation = &self.conversation.creation;
            creation.pause(1, CreationBoundary::Before).await;
            self.save_settings(&name, settings).await?;
            creation.calls[1].fetch_add(1, Ordering::SeqCst);
            creation.pause(1, CreationBoundary::After).await;
            Ok(())
        })
    }

    fn used_since(
        &self,
        _agent: &str,
        since: i64,
    ) -> HostFuture<'_, anyhow::Result<u64>> {
        let used = self
            .charges
            .lock()
            .unwrap()
            .iter()
            .filter(|(at, _)| *at >= since)
            .map(|(_, tokens)| tokens)
            .sum();
        Box::pin(async move { Ok(used) })
    }

    fn conversations(&self) -> Option<Arc<dyn Conversations>> {
        Some(self.conversation.clone())
    }

    fn vcs(&self) -> Option<Arc<dyn heiko_ui_plugin::vcs::Vcs>> {
        Some(Arc::new(heiko_vcs::JjVcs {
            identity: Identity::default(),
        }))
    }

    fn luau_packages(
        &self,
    ) -> Option<Arc<dyn heiko_ui_plugin::luau::LuauPackages>> {
        Some(Arc::new(heiko_luau_plugins_host::LuauPackageRuntime))
    }

    fn agent_policy(
        &self,
    ) -> Option<Arc<dyn heiko_ui_plugin::agent_policy::AgentPolicy>> {
        match self.policy_override.lock().unwrap().clone() {
            Some(overridden) => overridden,
            None => Some(crate::built_in_policy()),
        }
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

    fn secrets(&self, agent: &str) -> SecretStore {
        let store = self.secrets.get().expect("the fixture sets it").clone();
        SecretStore::of_agent(
            store.path().parent().expect("a directory"),
            agent,
        )
    }

    fn call_tool<'a>(
        &'a self,
        checkout: &'a Path,
        name: &'a str,
        args: Value,
    ) -> HostFuture<'a, Result<Value, String>> {
        self.called.lock().unwrap().push((
            checkout.to_owned(),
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
        Box::pin(async move { answer })
    }

    fn fetch<'a>(
        &'a self,
        agent: &'a str,
        spec: Value,
    ) -> HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            if !self.online.load(Ordering::SeqCst) {
                return Err("offline".into());
            }
            heiko_agents::poll::fetch(&self.secrets(agent), &spec).await
        })
    }
}

struct Fixture {
    _home: tempfile::TempDir,
    clock: Arc<FakeClock>,
    host: Arc<Host>,
    agents: Agents,
}

impl Fixture {
    /// The agent `greet` with [`AGENT`], over a fresh host.
    fn new() -> Self {
        Self::with(AGENT)
    }

    /// The agent `greet` with `source` as its `src/agent.luau`.
    fn with(source: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        CheckoutRepo::init(
            home.path().join("agents").join("greet"),
            Identity::default(),
            &heiko_agents::package("greet", source),
        )
        .unwrap();
        // Made as `Agents::create` makes one: with the chat it talks in.
        let kept = home.path().join("state").join("agents");
        std::fs::create_dir_all(&kept).unwrap();
        block_on_io(heiko_agents::state::Store::at(kept).save(
            "greet",
            &heiko_agents::state::Kept {
                chat: Some("chat-of-greet".into()),
                ..Default::default()
            },
        ))
        .unwrap();
        let clock = Arc::new(FakeClock::new(MONDAY_EIGHT, 0));
        let host = Arc::new(Host::default());
        host.secrets
            .set(SecretStore::in_dir(&home.path().join("config")))
            .unwrap();
        let agents = open(home.path(), &clock, &host);
        block_on_io(agents.registry().scan());
        Self {
            _home: home,
            clock,
            host,
            agents,
        }
    }

    /// The same agents as heiko opened again.
    fn restarted(&self) -> Agents {
        let agents = open(self._home.path(), &self.clock, &self.host);
        block_on_io(agents.registry().scan());
        agents
    }

    /// A tick, and the polls it started, to their end.
    fn tick(&self) {
        block_on_io(async {
            self.agents.tick().await;
            self.agents.polls_settled().await;
        });
    }

    /// The trigger `name` as the agent's page shows it.
    fn trigger(&self, name: &str) -> heiko_agents::Trigger {
        self.agent()
            .triggers
            .into_iter()
            .find(|trigger| trigger.name == name)
            .unwrap()
    }

    fn turns(&self) -> Vec<Turn> {
        self.host.conversation.turns.lock().unwrap().clone()
    }

    fn agent(&self) -> heiko_agents::Agent {
        block_on_io(self.agents.overview()).agents[0].clone()
    }

    fn command(&self, who: &str) {
        block_on_io(self.agents.act(Act::Command {
            agent: "greet".into(),
            command: "hello".into(),
            args: who.into(),
            from: Some("run-1".into()),
        }))
        .unwrap();
    }
}

fn open(home: &Path, clock: &Arc<FakeClock>, host: &Arc<Host>) -> Agents {
    Agents::at(
        home.join("agents"),
        home.join("state"),
        host.clone(),
        clock.clone(),
    )
}

/// What a turn's message says, read back as the card reads it.
fn heard(turn: &Turn) -> Vec<(String, String)> {
    Message::parse(&turn.text)
        .expect("an event message")
        .events
        .into_iter()
        .map(|event| (event.trigger, event.data))
        .collect()
}

#[test]
fn a_schedule_fires_and_its_turn_hears_it_after_the_window() {
    let f = Fixture::new();
    f.tick();
    let agent = f.agent();
    assert_eq!(agent.status, Status::Waiting);
    assert_eq!(agent.chat.as_deref(), Some("chat-of-greet"));
    let next = |name: &str| {
        f.agent()
            .triggers
            .iter()
            .find(|trigger| trigger.name == name)
            .unwrap()
            .next
    };
    assert_eq!(next("hourly"), Some(MONDAY_EIGHT + 3600));
    assert_eq!(next("morning"), Some(MONDAY_EIGHT + 3600));
    assert_eq!(next("hello"), None);

    // Both come due at 09:00; they wait the window, then one turn
    // hears both, as heiko's.
    f.clock.set(MONDAY_EIGHT + 3600);
    f.tick();
    assert_eq!(f.agent().queued, 2);
    assert!(f.turns().is_empty());
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].by, By::Heiko);
    assert_eq!(turns[0].run, "chat-of-greet");
    assert_eq!(turns[0].model, heiko_agents::default_model());
    assert_eq!(turns[0].effort, "low");
    let due = (MONDAY_EIGHT + 3600).to_string();
    assert_eq!(
        heard(&turns[0]),
        [
            ("hourly".to_owned(), format!("{{\"due\":{due}}}")),
            ("morning".to_owned(), format!("{{\"due\":{due}}}")),
        ]
    );
    let agent = f.agent();
    assert_eq!(agent.queued, 0);
    assert_eq!(agent.last.unwrap().line, "heard 2 events: hourly, morning");
    assert_eq!(next("hourly"), Some(MONDAY_EIGHT + 2 * 3600));
    assert_eq!(next("morning"), Some(MONDAY_EIGHT + 3600 + 86_400));
}

#[test]
fn a_schedule_missed_while_heiko_was_closed_fires_once() {
    let f = Fixture::new();
    f.tick();
    // heiko closes for five hours and a half.
    f.clock.set(MONDAY_EIGHT + 5 * 3600 + 1800);
    let again = f.restarted();
    block_on_io(again.tick());
    let overview = block_on_io(again.overview());
    assert_eq!(
        overview.agents[0].queued, 2,
        "hourly and morning, once each"
    );
    f.clock.advance(30);
    block_on_io(again.tick());
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    let due = (MONDAY_EIGHT + 3600).to_string();
    assert_eq!(
        heard(&turns[0]),
        [
            ("hourly".to_owned(), format!("{{\"due\":{due}}}")),
            ("morning".to_owned(), format!("{{\"due\":{due}}}")),
        ],
        "each with the first time it missed"
    );
}

#[test]
fn commands_wait_for_the_window_and_a_turn_that_is_going() {
    let f = Fixture::new();
    f.tick();
    f.command("ada");
    f.clock.advance(10);
    f.command("grace");
    f.clock.advance(19);
    f.tick();
    assert!(f.turns().is_empty(), "the oldest waited 29 s");

    // A turn of it is going: they wait for the next.
    f.host.conversation.running.store(true, Ordering::SeqCst);
    f.clock.advance(1);
    f.tick();
    assert!(f.turns().is_empty());
    assert_eq!(f.agent().status, Status::Working);

    f.host.conversation.running.store(false, Ordering::SeqCst);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        heard(&turns[0]),
        [
            (
                "hello".to_owned(),
                json!({ "args": "ada", "from": "run-1" }).to_string()
            ),
            (
                "hello".to_owned(),
                json!({ "args": "grace", "from": "run-1" }).to_string()
            ),
        ]
    );

    // A command it does not have is refused.
    let error = block_on_io(f.agents.act(Act::Command {
        agent: "greet".into(),
        command: "bye".into(),
        args: String::new(),
        from: None,
    }))
    .unwrap_err();
    assert!(error.to_string().contains("no command /bye"), "{error}");
}

#[test]
fn a_turn_that_does_not_start_keeps_its_events_and_tries_again() {
    let f = Fixture::new();
    f.tick();
    f.command("ada");
    f.host.conversation.refuse.store(true, Ordering::SeqCst);
    f.clock.advance(30);
    f.tick();
    assert_eq!(f.agent().queued, 1);
    f.host.conversation.refuse.store(false, Ordering::SeqCst);
    f.clock.advance(10);
    f.tick();
    assert!(f.turns().is_empty(), "it waits before trying again");
    f.clock.advance(20);
    f.tick();
    assert_eq!(f.turns().len(), 1);
    assert_eq!(f.agent().queued, 0);
}

#[test]
fn at_its_cap_it_waits_until_the_person_allows_more() {
    let f = Fixture::new();
    // What it used before the day began does not count.
    f.host
        .charges
        .lock()
        .unwrap()
        .push((MONDAY_EIGHT - 9 * 3600, 4_000_000));
    f.tick();
    assert_eq!(f.agent().used_today, 0);
    f.host
        .charges
        .lock()
        .unwrap()
        .push((MONDAY_EIGHT, 1_250_000));
    f.command("ada");
    f.clock.advance(30);
    f.tick();
    assert!(f.turns().is_empty());
    let agent = f.agent();
    assert_eq!(agent.status, Status::AtCap);
    assert_eq!(agent.used_today, 1_250_000);
    assert_eq!(agent.cap_today, 1_000_000);
    assert_eq!(agent.queued, 1, "events keep waiting");

    block_on_io(f.agents.act(Act::AllowMore {
        agent: "greet".into(),
    }))
    .unwrap();
    // As much again as its cap.
    assert_eq!(f.agent().cap_today, 2_000_000);
    f.tick();
    assert_eq!(f.turns().len(), 1);

    // A new day: its use starts over, and so does its cap.
    f.clock.advance(86_400);
    f.tick();
    let agent = f.agent();
    assert_eq!(agent.used_today, 0);
    assert_eq!(agent.cap_today, 1_000_000);
}

#[test]
fn a_paused_agent_takes_no_turn() {
    let f = Fixture::new();
    f.tick();
    block_on_io(f.agents.act(Act::Pause {
        agent: "greet".into(),
    }))
    .unwrap();
    f.command("ada");
    f.clock.advance(60);
    f.tick();
    assert!(f.turns().is_empty());
    assert_eq!(f.agent().status, Status::Paused);
    block_on_io(f.agents.act(Act::Resume {
        agent: "greet".into(),
    }))
    .unwrap();
    f.tick();
    assert_eq!(f.turns().len(), 1);
}

#[test]
fn making_an_agent_lists_it_and_starts_its_conversation() {
    let f = Fixture::new();
    let answer = block_on_io(f.agents.act(Act::Create {
        name: "pr-triage".into(),
        purpose: "Label new pull requests.".into(),
        model: None,
        daily_cap: Some(2_500_000),
        window_secs: None,
        servers: vec!["github".into()],
    }))
    .unwrap();
    assert_eq!(answer, Some(json!({ "repo": "pr-triage" })));
    assert_eq!(*f.host.conversation.listed.lock().unwrap(), ["pr-triage"]);
    let settings = f.host.settings("pr-triage");
    assert_eq!(settings.daily_cap, 2_500_000);
    assert_eq!(settings.window_secs, 30);
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].by, By::Person);
    assert_eq!(turns[0].run, "chat-of-pr-triage");
    assert!(
        turns[0]
            .text
            .starts_with("/heiko-agents Label new pull requests."),
        "{}",
        turns[0].text
    );
    assert!(turns[0].text.contains("github"), "{}", turns[0].text);

    let refused = block_on_io(f.agents.act(Act::Create {
        name: "Not An Agent".into(),
        purpose: "x".into(),
        model: None,
        daily_cap: None,
        window_secs: None,
        servers: Vec::new(),
    }));
    assert!(refused.is_err());
}

#[test]
fn a_version_that_fails_is_heard_as_an_event() {
    let f = Fixture::new();
    f.tick();
    // The agent commits a version that does not load.
    let home = f._home.path();
    let broken = CheckoutRepo::init(
        home.join("v2"),
        Identity::default(),
        &heiko_agents::package("greet", "return heiko.agent {"),
    )
    .unwrap();
    let trunk = broken.trunk().unwrap();
    let repo = heiko_vcs::JjRepository::new(
        heiko_vcs::Checkout::from(broken),
        Identity::default(),
    );
    block_on_io(f.agents.registry().reload("greet", &repo, &trunk));
    f.tick();
    let agent = f.agent();
    assert_eq!(agent.status, Status::Waiting, "the version before is live");
    assert_eq!(agent.queued, 1);
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    let message = Message::parse(&turns[0].text).unwrap();
    assert_eq!(message.events[0].kind, heiko_agents::event::Kind::Version);
    assert_eq!(message.events[0].trigger, "src/agent.luau");
}

#[test]
fn an_agent_names_its_secrets_and_the_person_fills_them() {
    let f = Fixture::new();
    let names = |f: &Fixture| -> Vec<(String, bool)> {
        f.agent()
            .secrets
            .into_iter()
            .map(|secret| (secret.name, secret.set))
            .collect()
    };
    assert_eq!(names(&f), [("github".to_owned(), false)]);
    // Another agent's key of the same name is not this one's.
    block_on_io(f.agents.act(Act::SetSecret {
        agent: "other".into(),
        name: "github".into(),
        value: "another-agents-value".into(),
    }))
    .unwrap();
    assert_eq!(names(&f), [("github".to_owned(), false)]);
    block_on_io(f.agents.act(Act::SetSecret {
        agent: "greet".into(),
        name: "github".into(),
        value: "a-value-never-shown".into(),
    }))
    .unwrap();
    assert_eq!(names(&f), [("github".to_owned(), true)]);
    // The overview holds names, never values.
    let shown = serde_json::to_string(&f.agent()).unwrap();
    assert!(!shown.contains("a-value-never-shown"));
    block_on_io(f.agents.act(Act::RemoveSecret {
        agent: "greet".into(),
        name: "github".into(),
    }))
    .unwrap();
    assert_eq!(names(&f), [("github".to_owned(), false)]);
    assert!(
        block_on_io(f.agents.act(Act::SetSecret {
            agent: "greet".into(),
            name: "not a name".into(),
            value: "x".into(),
        }))
        .is_err()
    );
    // The other agent's key is still its own.
    let other = block_on_io(f.host.secrets("other").read()).unwrap();
    assert_eq!(
        other.get("github").map(String::as_str),
        Some("another-agents-value")
    );
}

/// A tick of `agents`, and the polls it started, to their end.
fn tick_on(agents: &Agents) {
    block_on_io(async {
        agents.tick().await;
        agents.polls_settled().await;
    });
}

fn pulls(numbers: &[u64]) -> Result<Value, String> {
    Ok(numbers.iter().map(|n| json!({ "number": n })).collect())
}

#[test]
fn a_poll_records_what_is_there_then_fires_what_is_new() {
    let f = Fixture::new();
    let tool = "mcp__github__list_pull_requests";
    f.host.answer(tool, pulls(&[1, 2]));
    f.tick();
    // The first poll ran at once, with its args, in the agent's checkout;
    // it only recorded what is there.
    let called = f.host.called.lock().unwrap().clone();
    assert_eq!(called.len(), 1);
    assert!(called[0].0.ends_with("agents/greet"), "{:?}", called[0].0);
    assert_eq!(called[0].1, tool);
    assert_eq!(called[0].2, json!({ "state": "open" }));
    assert_eq!(f.agent().queued, 0);
    assert_eq!(f.trigger("pulls").next, Some(MONDAY_EIGHT + 600));
    assert_eq!(f.trigger("pulls").error, None);

    // Not due yet: no call.
    f.clock.advance(300);
    f.tick();
    assert_eq!(f.host.called.lock().unwrap().len(), 1);

    // Due: what is new fires, once.
    f.clock.set(MONDAY_EIGHT + 600);
    f.host.answer(tool, pulls(&[1, 2, 3]));
    f.tick();
    assert_eq!(f.agent().queued, 1);
    assert_eq!(f.trigger("pulls").last, Some(MONDAY_EIGHT + 600));
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        heard(&turns[0]),
        [("pulls".to_owned(), "{\"number\":3}".to_owned())]
    );
    assert!(
        turns[0].text.contains("pulls · poll · pulls:3"),
        "{}",
        turns[0].text
    );

    // Seen already: nothing more.
    f.clock.set(MONDAY_EIGHT + 1200);
    f.host.answer(tool, pulls(&[2, 3]));
    f.tick();
    assert_eq!(f.agent().queued, 0);
}

#[test]
fn every_poll_runs_at_once_when_heiko_starts_and_keeps_what_it_saw() {
    let f = Fixture::new();
    let tool = "mcp__github__list_pull_requests";
    f.host.answer(tool, pulls(&[1]));
    f.tick();
    assert_eq!(f.trigger("pulls").next, Some(MONDAY_EIGHT + 600));

    // heiko starts again two minutes on: the poll is not due, but runs.
    f.clock.advance(120);
    let again = f.restarted();
    f.host.answer(tool, pulls(&[1, 2]));
    tick_on(&again);
    assert_eq!(f.host.called.lock().unwrap().len(), 2);
    // What it saw before heiko closed is still seen: only 2 is new.
    let agent = block_on_io(again.overview()).agents[0].clone();
    assert_eq!(agent.queued, 1);
}

#[test]
fn a_poll_that_fails_says_why_and_waits_longer_after_three() {
    let f = Fixture::new();
    let tool = "mcp__github__list_pull_requests";
    f.host.answer(tool, Err("the server is down".into()));
    f.tick();
    let trigger = f.trigger("pulls");
    assert_eq!(trigger.error.as_deref(), Some("the server is down"));
    assert_eq!(trigger.next, Some(MONDAY_EIGHT + 600));
    for n in 1..=2 {
        f.clock.set(MONDAY_EIGHT + 600 * n);
        f.tick();
    }
    // Three failures in a row: four intervals, not one.
    assert_eq!(f.trigger("pulls").next, Some(MONDAY_EIGHT + 1200 + 2400));
    assert_eq!(f.agent().queued, 0);
    // One that works starts over, and only records: what waits is the
    // two schedules due at 09:00 too.
    f.clock.set(MONDAY_EIGHT + 3600);
    f.host.answer(tool, pulls(&[7]));
    f.tick();
    let trigger = f.trigger("pulls");
    assert_eq!(trigger.error, None);
    assert_eq!(trigger.next, Some(MONDAY_EIGHT + 3600 + 600));
    assert_eq!(f.agent().queued, 2);
    assert_eq!(f.trigger("pulls").last, None);
}

/// A poll whose `key` fails on one of its items fires none of them, not
/// even the new ones whose keys it read, and says why; what it saw before
/// is still seen.
#[test]
fn a_poll_whose_key_fails_fires_nothing_and_says_why() {
    let source = r#"
local heiko = require("heiko")
return heiko.agent { triggers = {
    pulls = {
      poll = { tool = "mcp__github__list_pull_requests" },
      every = "10m",
      key = function(pr)
        if pr.number == 2 then error("no key here") end
        return pr.number
      end,
    },
  },
}
"#;
    let f = Fixture::with(source);
    let tool = "mcp__github__list_pull_requests";
    f.host.answer(tool, pulls(&[1]));
    f.tick();
    assert_eq!(f.trigger("pulls").error, None);
    // Due: 3 is new and has a key, but 2's fails.
    f.clock.set(MONDAY_EIGHT + 600);
    f.host.answer(tool, pulls(&[1, 3, 2]));
    f.tick();
    let error = f.trigger("pulls").error.unwrap();
    assert!(error.contains("no key here"), "{error}");
    assert_eq!(f.agent().queued, 0);
    f.clock.advance(30);
    f.tick();
    assert!(f.turns().is_empty());
    // Once every key reads, what is new since fires, and only that.
    f.clock.set(MONDAY_EIGHT + 1200);
    f.host.answer(tool, pulls(&[1, 3]));
    f.tick();
    assert_eq!(f.trigger("pulls").error, None);
    assert_eq!(f.agent().queued, 1);
}

/// A server on 127.0.0.1 that answers each request with `status` and
/// `body`, and keeps what it was sent.
struct Server {
    url: String,
    seen: Arc<Mutex<Vec<String>>>,
}

fn serve(answers: Vec<(u16, String)>) -> Server {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/releases", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    std::thread::spawn(move || {
        for (status, body) in answers {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let Ok(read) = stream.read(&mut buffer) else {
                    return;
                };
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
            }
            kept.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&request).into_owned());
            let answer = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    Server { url, seen }
}

fn http_agent(url: &str) -> String {
    format!(
        r#"
local heiko = require("heiko")
return heiko.agent {{
  triggers = {{
    releases = {{
      poll = {{ http = {{ url = "{url}", headers = {{ authorization = "Bearer " .. heiko.secret("github") }} }} }},
      every = "1h",
      key = "id",
      items = function(result) return result.releases end,
    }},
  }},
}}
"#
    )
}

#[test]
fn an_http_poll_sends_its_secret_and_fires_what_is_new() {
    let server = serve(vec![
        (200, r#"{"releases":[{"id":1}]}"#.to_owned()),
        (200, r#"{"releases":[{"id":1},{"id":2}]}"#.to_owned()),
    ]);
    let f = Fixture::with(&http_agent(&server.url));
    f.host.online.store(true, Ordering::SeqCst);
    block_on_io(f.host.secrets("greet").set("github", "tok-value-1234"))
        .unwrap();
    f.tick();
    assert_eq!(f.trigger("releases").error, None);
    let sent = server.seen.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0]
            .to_ascii_lowercase()
            .contains("authorization: bearer tok-value-1234"),
        "{}",
        sent[0]
    );
    f.clock.advance(3600);
    f.tick();
    assert_eq!(f.agent().queued, 1);
    f.clock.advance(30);
    f.tick();
    assert_eq!(
        heard(&f.turns()[0]),
        [("releases".to_owned(), "{\"id\":2}".to_owned())]
    );
}

#[test]
fn an_http_poll_that_fails_says_why_without_its_secret() {
    let server = serve(vec![(
        500,
        r#"{"error":"bad token tok-value-1234"}"#.to_owned(),
    )]);
    let f = Fixture::with(&http_agent(&server.url));
    f.host.online.store(true, Ordering::SeqCst);
    block_on_io(f.host.secrets("greet").set("github", "tok-value-1234"))
        .unwrap();
    f.tick();
    let error = f.trigger("releases").error.unwrap();
    assert!(error.contains("500"), "{error}");
    assert!(error.contains("[secret:github]"), "{error}");
    assert!(!error.contains("tok-value-1234"), "{error}");
}

/// An agent's commands run in its sandbox, with its home under heiko's
/// data; a repository that is not an agent's gets none. Without a
/// `bwrap` that can make one, an agent has no sandbox, so no command
/// tools, and its page says why.
#[test]
fn an_agents_commands_run_in_its_sandbox() {
    let f = Fixture::new();
    let checkout = f._home.path().join("agents").join("greet");
    let agents = open(f._home.path(), &f.clock, &f.host)
        .with_bwrap(Ok("/bin/bwrap".into()));
    let sandbox = agents.sandbox("greet", &checkout).unwrap();
    assert_eq!(sandbox.bwrap, Path::new("/bin/bwrap"));
    assert_eq!(sandbox.home, f._home.path().join("state/homes/greet"));
    assert!(
        agents
            .sandbox("heiko-agent", Path::new("/src/heiko-agent"))
            .is_none()
    );
    block_on_io(agents.registry().scan());
    assert_eq!(block_on_io(agents.overview()).agents[0].sandbox, None);

    let without = open(f._home.path(), &f.clock, &f.host)
        .with_bwrap(Err("bwrap cannot make a sandbox here".into()));
    assert!(without.sandbox("greet", &checkout).is_none());
    block_on_io(without.registry().scan());
    let problem = block_on_io(without.overview()).agents[0].sandbox.clone();
    let problem = problem.unwrap();
    assert!(
        problem.contains("bwrap cannot make a sandbox here"),
        "{problem}"
    );
}

/// The person's messages to an agent go to the model and effort set for
/// it; another repository's are not the agents' to set.
#[test]
fn the_person_s_messages_go_to_the_agent_s_model() {
    use heiko_ui_plugin::{HostHalf as _, ModelPick, RepoCtx};
    let f = Fixture::new();
    f.host.settings.lock().unwrap().insert(
        "greet".into(),
        Settings {
            model: Some("gpt-6-sol".into()),
            effort: Some("high".into()),
            ..Settings::default()
        },
    );
    let at = |checkout: PathBuf| RepoCtx {
        id: heiko_ui_plugin::RepoId("repo".into()),
        project: heiko_ui_plugin::ProjectId("project".into()),
        remote: None,
        folder: None,
        name: "greet".into(),
        checkout,
        dir: PathBuf::new(),
        workspaces: PathBuf::new(),
    };
    let agents = f._home.path().join("agents");
    assert_eq!(
        block_on_io(
            heiko_agents::AgentsHost
                .conversation_model(&f.agents, &at(agents.join("greet")),)
        ),
        Some(ModelPick {
            model: "gpt-6-sol".into(),
            effort: "high".into(),
        })
    );
    assert_eq!(
        block_on_io(
            heiko_agents::AgentsHost.conversation_model(
                &f.agents,
                &at(f._home.path().join("code")),
            )
        ),
        None
    );
}

/// An agent's repository is one no person attends: its MCP servers start
/// in its sandbox, or, without `bwrap`, not at all, saying why. Another
/// repository is none of its.
#[test]
fn an_agent_s_servers_start_in_its_sandbox_or_not_at_all() {
    let f = Fixture::new();
    let checkout = f._home.path().join("agents").join("greet");
    let with = open(f._home.path(), &f.clock, &f.host)
        .with_bwrap(Ok("/bin/bwrap".into()));
    let sandbox = with.unattended_repo(&checkout).unwrap().sandbox.unwrap();
    assert_eq!(sandbox.dir, checkout);
    assert!(
        with.unattended_repo(Path::new("/src/heiko-agent"))
            .is_none()
    );
    let without = open(f._home.path(), &f.clock, &f.host)
        .with_bwrap(Err("bwrap cannot make a sandbox here".into()));
    let why = without
        .unattended_repo(&checkout)
        .unwrap()
        .sandbox
        .unwrap_err();
    assert!(why.contains("bwrap"), "{why}");
}

/// An event's data too large for its message is kept whole as an
/// artifact of the agent's repository, granted to its main chat, and
/// the message names it with its first bytes (ADR 0037).
#[test]
fn data_too_large_for_a_message_is_kept_as_an_artifact() {
    let f = Fixture::new();
    f.tick();
    let long = "x".repeat(heiko_agents::event::INLINE_DATA + 100);
    f.command(&long);
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert!(
        turns[0].text.len() < heiko_agents::event::INLINE_DATA,
        "{}",
        turns[0].text.len()
    );
    let heard = heard(&turns[0]);
    let reference: Value = serde_json::from_str(&heard[0].1).unwrap();
    let id = reference["artifact"].as_str().unwrap().to_owned();
    assert_eq!(reference["read_with"], "artifact_read");
    assert!(
        reference["head"]
            .as_str()
            .unwrap()
            .starts_with("{\"args\":\"xxx")
    );
    // Granted to its main chat, as heiko-tools' record, which
    // `artifact_read` folds.
    let grants = f.host.grants.lock().unwrap().clone();
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].0, "chat-of-greet");
    let folded =
        heiko_tools::artifact_grant::fold_grants(&[grants[0].1.clone()])
            .unwrap();
    let grant = &folded[&id];
    assert_eq!(grant.owner_run_id, "chat-of-greet");
    // The bytes are the event's data, whole.
    let whole = json!({ "args": long, "from": "run-1" }).to_string();
    assert_eq!(grant.artifact.size_bytes, whole.len() as u64);
    let objects = f._home.path().join("agents/greet/artifacts");
    assert!(objects.exists(), "{}", objects.display());
}

/// An agent that only a command wakes, so what it schedules is all that
/// comes due.
const QUIET: &str = r#"
local heiko = require("heiko")
return heiko.agent { triggers = { hello = { command = "hello" } },
}
"#;

fn plan(name: &str, when: Value) -> heiko_agents::Plan {
    let mut args = json!({ "name": name, "note": format!("{name}, then") });
    args.as_object_mut()
        .unwrap()
        .extend(when.as_object().unwrap().clone());
    serde_json::from_value(args).unwrap()
}

/// What a turn's events carried, as JSON.
fn heard_data(turn: &Turn) -> Vec<(String, Value)> {
    heard(turn)
        .into_iter()
        .map(|(trigger, data)| (trigger, serde_json::from_str(&data).unwrap()))
        .collect()
}

#[test]
fn an_agent_schedules_itself_once_and_hears_its_note() {
    let f = Fixture::with(QUIET);
    let made = block_on_io(
        f.agents
            .schedule("greet", plan("check-pr-412", json!({ "in": "2h" }))),
    )
    .unwrap();
    assert!(!made.replaced);
    assert_eq!(made.scheduled.next, MONDAY_EIGHT + 2 * 3600);
    let shown = f.agent().scheduled;
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].name, "check-pr-412");
    assert_eq!(f.agent().next(), Some(MONDAY_EIGHT + 2 * 3600));

    f.clock.set(MONDAY_EIGHT + 2 * 3600 - 1);
    f.tick();
    assert_eq!(f.agent().queued, 0);
    f.clock.advance(1);
    f.tick();
    assert_eq!(f.agent().queued, 1);
    assert!(f.agent().scheduled.is_empty(), "once, then it goes");
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    let message = Message::parse(&turns[0].text).unwrap();
    assert_eq!(message.events[0].kind, heiko_agents::event::Kind::Scheduled);
    assert_eq!(
        heard_data(&turns[0]),
        [(
            "check-pr-412".to_owned(),
            json!({
                "note": "check-pr-412, then",
                "due": MONDAY_EIGHT + 2 * 3600,
                "repeats": false,
            })
        )]
    );
}

#[test]
fn once_on_a_local_date_and_time() {
    let f = Fixture::with(QUIET);
    let made = block_on_io(f.agents.schedule(
        "greet",
        plan("tomorrow", json!({ "on": "2026-10-13 09:00" })),
    ))
    .unwrap();
    assert_eq!(made.scheduled.next, MONDAY_EIGHT + 86_400 + 3600);
    assert_eq!(f.agents.local_time(made.scheduled.next), "2026-10-13 09:00");
}

#[test]
fn what_it_schedules_again_and_again_moves_on_and_catches_up_once() {
    let f = Fixture::with(QUIET);
    block_on_io(
        f.agents
            .schedule("greet", plan("sweep", json!({ "every": "1h" }))),
    )
    .unwrap();
    block_on_io(f.agents.schedule(
        "greet",
        plan("standup", json!({ "at": "09:30", "days": ["Mon", "Wed"] })),
    ))
    .unwrap();
    let next = |f: &Fixture| -> Vec<(String, i64)> {
        f.agent()
            .scheduled
            .into_iter()
            .map(|scheduled| (scheduled.name, scheduled.next))
            .collect()
    };
    assert_eq!(
        next(&f),
        [
            ("sweep".to_owned(), MONDAY_EIGHT + 3600),
            ("standup".to_owned(), MONDAY_EIGHT + 5400),
        ],
        "soonest first"
    );
    f.clock.set(MONDAY_EIGHT + 3600);
    f.tick();
    assert_eq!(next(&f)[0], ("standup".to_owned(), MONDAY_EIGHT + 5400));
    assert_eq!(next(&f)[1], ("sweep".to_owned(), MONDAY_EIGHT + 7200));

    // heiko closes until Tuesday noon: each fires once, and moves past now.
    f.clock.set(MONDAY_EIGHT + 86_400 + 4 * 3600);
    let again = f.restarted();
    block_on_io(again.tick());
    // The first sweep waited long enough: one turn hears it, and what
    // came due while heiko was closed, once each.
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        heard_data(&turns[0])
            .into_iter()
            .map(|(trigger, data)| (trigger, data["due"].as_i64().unwrap()))
            .collect::<Vec<_>>(),
        [
            ("sweep".to_owned(), MONDAY_EIGHT + 3600),
            ("standup".to_owned(), MONDAY_EIGHT + 5400),
            ("sweep".to_owned(), MONDAY_EIGHT + 7200),
        ]
    );
    let overview = block_on_io(again.overview());
    assert_eq!(
        overview.agents[0]
            .scheduled
            .iter()
            .map(|scheduled| (scheduled.name.as_str(), scheduled.next))
            .collect::<Vec<_>>(),
        [
            ("sweep", MONDAY_EIGHT + 86_400 + 5 * 3600),
            ("standup", MONDAY_EIGHT + 2 * 86_400 + 5400),
        ]
    );
}

/// A one-off comes from a minute to a year ahead (366 days), `in` a
/// duration or `on` a local date and time, and a repeat goes every minute
/// to every year: past either end it is refused, saying which, and
/// nothing is scheduled. Times are drawn at both ends and one either
/// side, and anywhere between.
#[hegel::test(test_cases = 60)]
fn a_schedule_is_kept_from_a_minute_to_a_year_ahead(tc: hegel::TestCase) {
    use hegel::generators as gs;
    const SHORTEST: i64 = 60;
    const LONGEST: i64 = 366 * 86_400;
    let way = tc.draw(gs::sampled_from(vec!["in", "on", "every"]));
    let ahead = if way == "on" {
        // A local time names a minute.
        let (soonest, furthest) = (SHORTEST / 60, LONGEST / 60);
        60 * tc.draw(hegel::one_of!(
            gs::sampled_from(vec![
                -1,
                0,
                soonest - 1,
                soonest,
                soonest + 1,
                furthest - 1,
                furthest,
                furthest + 1,
            ]),
            gs::integers::<i64>()
                .min_value(-10)
                .max_value(furthest + 10),
        ))
    } else {
        tc.draw(hegel::one_of!(
            gs::sampled_from(vec![
                1,
                SHORTEST - 1,
                SHORTEST,
                SHORTEST + 1,
                LONGEST - 1,
                LONGEST,
                LONGEST + 1,
            ]),
            gs::integers::<i64>().min_value(1).max_value(LONGEST + 100),
        ))
    };
    let f = Fixture::with(QUIET);
    let when = match way {
        "on" => json!({ "on": f.agents.local_time(MONDAY_EIGHT + ahead) }),
        "in" => json!({ "in": format!("{ahead}s") }),
        _ => json!({ "every": format!("{ahead}s") }),
    };
    let made = block_on_io(f.agents.schedule("greet", plan("x", when)));
    if ahead < SHORTEST {
        tc.event("too soon");
        let why = made.unwrap_err();
        let says = if way == "every" {
            "shorter than a minute"
        } else {
            "a minute from now is the soonest"
        };
        assert!(why.contains(says), "{way} {ahead}: {why}");
        assert!(f.agent().scheduled.is_empty());
    } else if ahead > LONGEST {
        tc.event("too far");
        let why = made.unwrap_err();
        assert!(why.contains("A year ahead is the furthest"), "{why}");
        assert!(f.agent().scheduled.is_empty());
    } else {
        let made = made.unwrap_or_else(|why| panic!("{way} {ahead}: {why}"));
        assert_eq!(made.scheduled.next, MONDAY_EIGHT + ahead);
        assert_eq!(f.agent().scheduled.len(), 1);
    }
}

/// What else keeps a schedule from being made says why: its name, how
/// it says when, its days and its note.
#[test]
fn a_schedule_it_cannot_keep_is_refused_and_says_why() {
    let f = Fixture::with(QUIET);
    let refused = |name: &str, when: Value| {
        block_on_io(f.agents.schedule("greet", plan(name, when))).unwrap_err()
    };
    assert!(refused("Check", json!({ "in": "1h" })).contains("cannot name"));
    assert!(
        refused("hello", json!({ "in": "1h" })).contains("trigger of yours")
    );
    assert!(refused("x", json!({})).contains("Say when"));
    assert!(
        refused("x", json!({ "in": "1h", "every": "1h" })).contains("Say when")
    );
    assert!(
        refused("x", json!({ "on": "tomorrow" }))
            .contains("like \"2026-10-13 08:00\"")
    );
    assert!(
        refused("x", json!({ "at": "09:00", "days": ["Someday"] }))
            .contains("not a day")
    );
    assert!(
        refused("x", json!({ "in": "9223372036854775807s" }))
            .contains("A year ahead")
    );
    assert!(
        refused("x", json!({ "every": "9223372036854775807s" }))
            .contains("A year ahead")
    );
    let empty: heiko_agents::Plan =
        serde_json::from_value(json!({ "name": "x", "note": " ", "in": "1h" }))
            .unwrap();
    assert!(
        block_on_io(f.agents.schedule("greet", empty))
            .unwrap_err()
            .contains("note")
    );
    assert!(f.agent().scheduled.is_empty());
}

#[test]
fn at_most_a_hundred_and_a_name_again_replaces_it() {
    let f = Fixture::with(QUIET);
    for n in 0..heiko_agents::MAX_SCHEDULED {
        block_on_io(
            f.agents.schedule(
                "greet",
                plan(&format!("s{n}"), json!({ "in": "1h" })),
            ),
        )
        .unwrap();
    }
    let error = block_on_io(
        f.agents
            .schedule("greet", plan("one-more", json!({ "in": "1h" }))),
    )
    .unwrap_err();
    assert!(error.contains("the most you may"), "{error}");
    let again = block_on_io(
        f.agents
            .schedule("greet", plan("s7", json!({ "in": "3h" }))),
    )
    .unwrap();
    assert!(again.replaced);
    assert_eq!(f.agent().scheduled.len(), heiko_agents::MAX_SCHEDULED);
    assert_eq!(
        f.agent()
            .scheduled
            .last()
            .map(|scheduled| (scheduled.name.clone(), scheduled.next)),
        Some(("s7".to_owned(), MONDAY_EIGHT + 3 * 3600))
    );
}

#[test]
fn the_agent_or_the_person_cancels_what_it_scheduled() {
    let f = Fixture::with(QUIET);
    for name in ["one", "two"] {
        block_on_io(
            f.agents
                .schedule("greet", plan(name, json!({ "in": "1h" }))),
        )
        .unwrap();
    }
    assert!(block_on_io(f.agents.unschedule("greet", "one")));
    assert!(!block_on_io(f.agents.unschedule("greet", "one")));
    block_on_io(f.agents.act(Act::Unschedule {
        agent: "greet".into(),
        name: "two".into(),
    }))
    .unwrap();
    assert!(
        block_on_io(f.agents.act(Act::Unschedule {
            agent: "greet".into(),
            name: "two".into(),
        }))
        .is_err()
    );
    f.clock.advance(2 * 3600);
    f.tick();
    assert_eq!(f.agent().queued, 0, "nothing fires once cancelled");
}

/// Calls the agent `greet`'s Luau tool `name` (`plugins/heiko-agents-tools`)
/// against `f.agents` through a real `Agent` loop and the `cmd.agents.*` bridge.
fn call(f: &Fixture, name: &str, args: Value) -> Result<String, String> {
    use futures_util::StreamExt;
    use heiko_agent::{agent::Agent, event::RunEvent};
    use heiko_luau_plugins_host::{
        agent::{Active, Dispatch, LuauPlugins},
        built_in,
        registry::Registry,
        runtime::load,
    };
    use heiko_testing::scripted::ScriptedModel;

    let files =
        built_in::files(heiko_luau_plugins::names::AGENTS_TOOLS).unwrap();
    let loaded =
        block_on_io(load(heiko_luau_plugins::names::AGENTS_TOOLS, files))
            .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        dir.path().to_path_buf(),
        dir.path().join("allowed"),
        || {},
    );
    registry.bind_agents(Arc::new(f.agents.downgrade()));
    let active = Active {
        loaded,
        settings: json!({}),
    };
    let plugin = LuauPlugins::new(
        vec![active],
        json!({
            "kind": "main",
            "project": "project",
            "repos": [{ "id": "greet", "name": "greet", "path": "" }],
            "repo_kind": "agent",
            "model": "test",
        }),
        None,
    )
    .with_dispatch(Dispatch {
        allows: registry.allows(),
        forms: registry.forms(),
        registry,
        chats: None,
    });
    let tool_name = name.to_owned();
    let model = ScriptedModel::new()
        .turn(move |t| t.tool_call(&tool_name, args))
        .turn(|t| t.text("done"));
    let agent = Agent::new(model).plugin(plugin);
    block_on_io(async move {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let mut run = agent.start("run", &store);
        let mut result = None;
        {
            let mut events = run.events();
            while let Some(event) = events.next().await {
                if let RunEvent::ToolEnd {
                    output, is_error, ..
                } = event
                {
                    result = Some(if is_error {
                        Err(output.text_content())
                    } else {
                        Ok(output.text_content())
                    });
                }
            }
        }
        let _ = run.outcome().await;
        result.expect("tool call produced ToolEnd")
    })
}

#[test]
fn the_tools_say_what_was_scheduled_in_local_time() {
    let f = Fixture::with(QUIET);
    assert_eq!(
        call(&f, "scheduled", json!({})).unwrap(),
        "It is 2026-10-12 08:00. Nothing is scheduled."
    );
    assert_eq!(
        call(
            &f,
            "schedule",
            json!({ "name": "recheck", "note": "Did #412 merge?", "in": "90m" })
        )
        .unwrap(),
        "Scheduled `recheck`: once, next 2026-10-12 09:30. It comes as an \
         event `recheck · scheduled`."
    );
    assert_eq!(
        call(
            &f,
            "schedule",
            json!({ "name": "recheck", "note": "Did #412 merge?", "at": "17:00",
                    "days": ["Mon", "Fri"] })
        )
        .unwrap(),
        "Replaced `recheck`: 17:00 Mon Fri, next 2026-10-12 17:00. It comes \
         as an event `recheck · scheduled`."
    );
    assert_eq!(
        call(&f, "scheduled", json!({})).unwrap(),
        "It is 2026-10-12 08:00. 1 of the 100 you may have:\n\
         - recheck · 17:00 Mon Fri · next 2026-10-12 17:00 · Did #412 merge?"
    );
    assert!(
        call(
            &f,
            "schedule",
            json!({ "name": "x", "note": "n", "when": "1h" })
        )
        .is_err(),
        "an argument it does not know"
    );
    assert_eq!(
        call(&f, "unschedule", json!({ "name": "recheck" })).unwrap(),
        "Cancelled `recheck`."
    );
    assert_eq!(
        call(&f, "unschedule", json!({ "name": "recheck" })).unwrap(),
        "Nothing is scheduled as `recheck`."
    );
}

struct FailingPolicy;

impl heiko_ui_plugin::agent_policy::AgentPolicy for FailingPolicy {
    fn next_due<'a>(
        &'a self,
        _input: heiko_ui_plugin::agent_policy::ScheduleEvalInput,
    ) -> HostFuture<'a, Result<i64, String>> {
        Box::pin(async { Err("policy exploded".into()) })
    }

    fn validate_plan<'a>(
        &'a self,
        _input: heiko_ui_plugin::agent_policy::PlanInput,
    ) -> HostFuture<
        'a,
        Result<heiko_ui_plugin::agent_policy::ValidatedPlan, String>,
    > {
        Box::pin(async { Err("policy exploded".into()) })
    }

    fn decide_delivery<'a>(
        &'a self,
        _input: heiko_ui_plugin::agent_policy::DeliveryInput,
    ) -> HostFuture<
        'a,
        Result<heiko_ui_plugin::agent_policy::DeliveryDecision, String>,
    > {
        Box::pin(async { Err("policy exploded".into()) })
    }

    fn format_batch<'a>(
        &'a self,
        _input: heiko_ui_plugin::agent_policy::BatchInput,
    ) -> HostFuture<
        'a,
        Result<heiko_ui_plugin::agent_policy::FormattedBatch, String>,
    > {
        Box::pin(async { Err("policy exploded".into()) })
    }

    fn hops_of<'a>(
        &'a self,
        _input: &'a str,
    ) -> HostFuture<'a, Result<heiko_ui_plugin::agent_policy::HopCheck, String>>
    {
        Box::pin(async { Err("policy exploded".into()) })
    }
}

/// Fail-closed invariant (ADR 0070): if no active plugin fills
/// `heiko.agent-policy`, or the active policy errors, queued events are NEVER
/// delivered (never bypassing caps/coalescing), scheduling is refused, and
/// `overview()` surfaces `Status::Broken`.
#[test]
fn missing_or_failing_agent_policy_fails_closed() {
    let f = Fixture::new();
    // Enqueue a command while the policy is active, then disable the policy
    // before the coalescing window elapses.
    f.command("412");
    assert_eq!(f.agent().queued, 1);

    // 1) Disabled policy (`None`).
    *f.host.policy_override.lock().unwrap() = Some(None);
    f.clock.advance(60);
    block_on_io(f.agents.tick());
    assert!(
        f.turns().is_empty(),
        "disabled agent policy must never deliver queued events"
    );
    let agent = f.agent();
    assert_eq!(agent.queued, 1);
    assert!(
        matches!(&agent.status, Status::Broken { error } if error.contains("heiko.agent-policy")),
        "expected Status::Broken naming heiko.agent-policy, got {:?}",
        agent.status
    );
    let plan_err = block_on_io(f.agents.schedule(
        "greet",
        heiko_agents::Plan {
            name: "ping".into(),
            note: "check".into(),
            after: Some("5m".into()),
            ..Default::default()
        },
    ))
    .unwrap_err();
    assert!(plan_err.contains("heiko.agent-policy"), "{plan_err}");

    // 2) Broken policy (returns Err).
    *f.host.policy_override.lock().unwrap() =
        Some(Some(Arc::new(FailingPolicy)));
    f.clock.advance(60);
    block_on_io(f.agents.tick());
    assert!(
        f.turns().is_empty(),
        "failing agent policy must never deliver queued events"
    );
    let agent = f.agent();
    assert_eq!(agent.queued, 1);
    assert!(
        matches!(&agent.status, Status::Broken { error } if error.contains("policy exploded")),
        "expected Status::Broken with policy error, got {:?}",
        agent.status
    );

    // 3) Restoring the built-in policy delivers the still-queued event cleanly.
    *f.host.policy_override.lock().unwrap() = None;
    block_on_io(f.agents.tick());
    assert_eq!(f.turns().len(), 1);
    assert_eq!(f.agent().queued, 0);
}

/// An agent with only a command trigger, so schedules don't interleave
/// unpredictably with the exact command queue model.
const COMMAND_ONLY: &str = r#"
local heiko = require("heiko")
return heiko.agent { triggers = {
    hello = { command = "hello", hint = "<who>" },
  },
}
"#;

/// The case `AgentsLifecycleMachine` found: tokens charged while an
/// event waits are counted on the very next tick, inside the 30 s a
/// count is otherwise good for, because the agent is counted again
/// before it may take a turn.
#[test]
fn an_agent_with_events_waiting_is_counted_on_every_tick() {
    let f = Fixture::with(COMMAND_ONLY);
    f.host.settings.lock().unwrap().insert(
        "greet".into(),
        Settings {
            daily_cap: 1_000,
            window_secs: 10,
            ..Settings::default()
        },
    );
    f.command("cmd-1");
    f.tick();
    assert_eq!(f.agent().status, Status::Waiting);
    f.host.charges.lock().unwrap().push((MONDAY_EIGHT, 1_000));
    f.tick();
    let agent = f.agent();
    assert_eq!(agent.status, Status::AtCap);
    assert_eq!(agent.used_today, 1_000);
    assert_eq!(agent.queued, 1);
}

/// Real `#[hegel::state_machine]` model for `Agents`: interleaves command
/// arrival, clock advances, ticks, pause/resume, running/refusing turns,
/// token charges, extra-cap grants, and host restarts against a reference
/// model of coalescing, daily caps, and crash-safe at-least-once delivery.
struct AgentsLifecycleMachine {
    fixture: Fixture,
    /// Queued command payloads in arrival order with their enqueue timestamp.
    queue: Vec<(i64, String)>,
    paused: bool,
    running: bool,
    refuse: bool,
    no_chat: bool,
    retry_at: Option<i64>,
    /// Total tokens recorded in host charges today.
    charged_today: u64,
    /// Cached daily usage inside `Agents`, refreshed on `tick()` every
    /// 30s and on every tick while events are queued.
    observed_used: u64,
    counted_at: Option<i64>,
    cap_today: u64,
    daily_cap: u64,
    window_secs: i64,
    next_id: usize,
    /// All delivered command payloads observed in turns so far.
    delivered: Vec<String>,
}

impl AgentsLifecycleMachine {
    fn new() -> Self {
        let fixture = Fixture::with(COMMAND_ONLY);
        let settings = Settings {
            daily_cap: 1_000,
            window_secs: 10,
            ..Settings::default()
        };
        fixture
            .host
            .settings
            .lock()
            .unwrap()
            .insert("greet".into(), settings.clone());
        Self {
            fixture,
            queue: Vec::new(),
            paused: false,
            running: false,
            refuse: false,
            no_chat: false,
            retry_at: None,
            charged_today: 0,
            observed_used: 0,
            counted_at: None,
            cap_today: settings.daily_cap,
            daily_cap: settings.daily_cap,
            window_secs: settings.window_secs as i64,
            next_id: 0,
            delivered: Vec::new(),
        }
    }

    fn now(&self) -> i64 {
        heiko_agents::clock::Clock::now(self.fixture.clock.as_ref())
    }
}

#[hegel::state_machine]
impl AgentsLifecycleMachine {
    #[rule]
    fn enqueue_command(&mut self, _tc: hegel::TestCase) {
        self.next_id += 1;
        let payload = format!("cmd-{}", self.next_id);
        self.fixture.command(&payload);
        self.queue.push((self.now(), payload));
    }

    #[rule]
    fn advance_time(&mut self, tc: hegel::TestCase) {
        use hegel::generators as gs;
        // Stay within the same UTC day so daily-cap accounting is unambiguous.
        let step = tc.draw(gs::sampled_from(vec![1i64, 5, 10, 30, 60]));
        self.fixture.clock.advance(step);
    }

    #[rule]
    fn pause_or_resume(&mut self, tc: hegel::TestCase) {
        if tc.draw(hegel::generators::booleans()) {
            block_on_io(self.fixture.agents.act(Act::Pause {
                agent: "greet".into(),
            }))
            .unwrap();
            self.paused = true;
        } else {
            block_on_io(self.fixture.agents.act(Act::Resume {
                agent: "greet".into(),
            }))
            .unwrap();
            self.paused = false;
        }
    }

    #[rule]
    fn toggle_running_or_refuse(&mut self, tc: hegel::TestCase) {
        self.running = tc.draw(hegel::generators::booleans());
        self.refuse = tc.draw(hegel::generators::booleans());
        self.fixture
            .host
            .conversation
            .running
            .store(self.running, Ordering::SeqCst);
        self.fixture
            .host
            .conversation
            .refuse
            .store(self.refuse, Ordering::SeqCst);
    }

    /// The agent's chat comes and goes: while it is gone, a turn due
    /// waits and is tried again later, nothing taken from the queue.
    #[rule]
    fn chat_comes_or_goes(&mut self, tc: hegel::TestCase) {
        self.no_chat = tc.draw(hegel::generators::booleans());
        self.fixture
            .host
            .conversation
            .no_chat
            .store(self.no_chat, Ordering::SeqCst);
    }

    #[rule]
    fn charge_tokens(&mut self, tc: hegel::TestCase) {
        let tokens =
            tc.draw(hegel::generators::sampled_from(vec![200u64, 500, 1_000]));
        let now = self.now();
        self.fixture
            .host
            .charges
            .lock()
            .unwrap()
            .push((now, tokens));
        self.charged_today += tokens;
    }

    #[rule]
    fn allow_more(&mut self, _tc: hegel::TestCase) {
        block_on_io(self.fixture.agents.act(Act::AllowMore {
            agent: "greet".into(),
        }))
        .unwrap();
        self.cap_today += self.daily_cap;
    }

    #[rule]
    fn tick(&mut self, _tc: hegel::TestCase) {
        let before = self.fixture.turns().len();
        self.fixture.tick();
        let now = self.now();
        // A count is good for 30 s, but an agent with events waiting is
        // counted again before it may take a turn, so its cap holds to
        // the token.
        if self.counted_at.is_none_or(|at| now - at >= 30)
            || !self.queue.is_empty()
        {
            self.observed_used = self.charged_today;
            self.counted_at = Some(now);
        }
        let oldest = self.queue.first().map(|(at, _)| *at);
        let waited = oldest.is_some_and(|at| now >= at + self.window_secs);
        let retry_ok = self.retry_at.is_none_or(|at| now >= at);
        let should_try = !self.queue.is_empty()
            && waited
            && retry_ok
            && !self.paused
            && !self.running
            && self.observed_used < self.cap_today;

        let turns = self.fixture.turns();
        if should_try && !self.refuse && !self.no_chat {
            assert_eq!(
                turns.len(),
                before + 1,
                "expected turn delivery at {now}"
            );
            let events = heard(&turns[before]);
            let expected: Vec<String> =
                self.queue.drain(..).map(|(_, payload)| payload).collect();
            assert_eq!(events.len(), expected.len());
            for ((trig, data), want) in events.into_iter().zip(&expected) {
                assert_eq!(trig, "hello");
                assert!(
                    data.contains(want),
                    "missing payload {want:?} in {data:?}"
                );
            }
            self.delivered.extend(expected);
            self.retry_at = None;
        } else {
            assert_eq!(
                turns.len(),
                before,
                "unexpected turn delivery at {now} (paused={}, running={}, refuse={}, used={}, cap={})",
                self.paused,
                self.running,
                self.refuse,
                self.observed_used,
                self.cap_today
            );
            if should_try && (self.refuse || self.no_chat) {
                self.retry_at = Some(now + 30);
            }
        }
    }

    #[rule]
    fn restart_host(&mut self, _tc: hegel::TestCase) {
        self.fixture.agents = self.fixture.restarted();
        // In-memory usage cache resets until the next tick; persisted queue &
        // retry_at survive on disk.
        self.observed_used = 0;
        self.counted_at = None;
    }

    #[invariant(always_run)]
    fn queue_and_status_match_model(&self, _tc: hegel::TestCase) {
        let agent = self.fixture.agent();
        assert_eq!(agent.queued, self.queue.len(), "queued count mismatch");
        let expected_status = if self.paused {
            Status::Paused
        } else if self.running {
            Status::Working
        } else if self.observed_used >= self.cap_today {
            Status::AtCap
        } else {
            Status::Waiting
        };
        assert_eq!(agent.status, expected_status);
    }
}

#[hegel::test(test_cases = 15)]
fn agents_lifecycle_state_machine(tc: hegel::TestCase) {
    hegel::stateful::machine(AgentsLifecycleMachine::new())
        .steps(12)
        .run(tc);
}

#[hegel::test(profile = "nightly_slow")]
#[ignore = "nightly"]
fn agents_lifecycle_state_machine_nightly(tc: hegel::TestCase) {
    hegel::stateful::machine(AgentsLifecycleMachine::new())
        .steps(24)
        .run(tc);
}

fn agent_creation_request(
    name: &str,
) -> (
    heiko_ui_plugin::client_services::Origin,
    heiko_ui_client::operation::create::Frozen,
) {
    use heiko_ui_client::{
        PackageId,
        contract::ServiceContract,
        imports::ServiceImport,
        operation::{OperationId, create::Frozen},
        resolve::{PublishedService, Resolution, Resolutions, resolve},
    };

    let schema = ServiceContract::parse_json(r#"{
        "manage": {"version": 1, "scope": "host", "row": {}, "commands": {
            "create": {"target": "create", "returns": "repository", "handler": "effect",
                "arguments": {"name": "nonempty_string", "purpose": "nonempty_string"}}
        }}
    }"#).unwrap();
    let schema = &schema.0["manage"];
    let origin = heiko_ui_plugin::client_services::Origin {
        host: "host".into(),
        principal: "paired-phone".into(),
        package: PackageId::new("my-agent-layout"),
    };
    let pins = resolve(
        &origin.package,
        &[],
        &[PublishedService {
            provider: PackageId::new("heiko-agents"),
            name: "heiko-agents.manage".into(),
            schema: schema.clone(),
        }],
        &BTreeMap::new(),
        [(
            "agents".into(),
            ServiceImport {
                service: "heiko-agents.manage".into(),
                version: schema.version,
                queries: Default::default(),
                commands: ["create".into()].into(),
                optional: false,
            },
        )],
        &Resolutions::new(),
    )
    .unwrap();
    let Resolution::Available(pin) = &pins["agents"] else {
        panic!("expected the host creation pin");
    };
    let request = Frozen::submit(
        OperationId::new(),
        &pin.public,
        "create",
        &BTreeMap::from([
            ("name".into(), json!(name)),
            ("purpose".into(), json!("  A private test purpose  ")),
        ]),
        &BTreeMap::new(),
    )
    .unwrap();
    (origin, request)
}

#[test]
fn client_agent_reconcile_records_only_proven_progress_at_every_boundary() {
    use heiko_agents::creation::{Recovery, Step};
    for step in 0..4 {
        for boundary in [CreationBoundary::Before, CreationBoundary::After] {
            let home = tempfile::tempdir().unwrap();
            let clock = Arc::new(FakeClock::new(MONDAY_EIGHT, 0));
            let host = Arc::new(Host::default());
            let creation = &host.conversation.creation;
            let cut = Arc::new(CreationCut {
                step,
                boundary,
                reached: tokio::sync::Notify::new(),
            });
            *creation.cut.lock().unwrap() = Some(cut.clone());
            let started = open(home.path(), &clock, &host);
            let (origin, request) = agent_creation_request("interrupted");
            block_on_io(async {
                assert_eq!(
                    started
                        .reconcile_creation(&origin, &request, || true)
                        .await
                        .unwrap(),
                    Recovery::NotStarted
                );
                let running = tokio::spawn({
                    let origin = origin.clone();
                    let request = request.clone();
                    async move {
                        started.create_tracked(&origin, &request, || true).await
                    }
                });
                tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    cut.reached.notified(),
                )
                .await
                .unwrap();
                running.abort();
                assert!(running.await.unwrap_err().is_cancelled());
                *creation.cut.lock().unwrap() = None;
                let expected_counts: [usize; 4] =
                    std::array::from_fn(|index| {
                        usize::from(
                            index < step
                                || index == step
                                    && boundary == CreationBoundary::After,
                        )
                    });
                assert_eq!(creation.counts(), expected_counts);
                let reopened = open(home.path(), &clock, &host);
                let outcome = reopened
                    .reconcile_creation(&origin, &request, || true)
                    .await
                    .unwrap();
                if step == 0 {
                    assert_eq!(outcome, Recovery::Unknown);
                } else {
                    let Recovery::Partial {
                        repository,
                        chat,
                        step: pending,
                    } = outcome
                    else {
                        panic!("expected proven partial progress");
                    };
                    assert_eq!(repository.id.0, "native-id-interrupted");
                    assert_eq!(
                        repository.project.as_str(),
                        "native-project-interrupted"
                    );
                    assert_eq!(
                        pending,
                        [
                            Step::Settings,
                            Step::Settings,
                            Step::Chat,
                            Step::FirstTurn
                        ][step]
                    );
                    assert_eq!(
                        chat.as_deref(),
                        (step == 3)
                            .then_some("created-chat-native-id-interrupted")
                    );
                }
                assert!(
                    reopened
                        .create_tracked(&origin, &request, || true)
                        .await
                        .is_err()
                );
                assert_eq!(creation.counts(), expected_counts);
                assert_eq!(
                    host.conversation.turns.lock().unwrap().len(),
                    expected_counts[3]
                );
            });
        }
    }
}

#[test]
fn client_agent_reconcile_uses_operation_evidence_and_rechecks_access() {
    use heiko_agents::creation::Recovery;
    let home = tempfile::tempdir().unwrap();
    let clock = Arc::new(FakeClock::new(MONDAY_EIGHT, 0));
    let host = Arc::new(Host::default());
    host.conversation
        .listed
        .lock()
        .unwrap()
        .push("name-taken".into());
    let agents = open(home.path(), &clock, &host);
    let (origin, same_name) = agent_creation_request("name-taken");
    let (_, request) = agent_creation_request("proved");
    block_on_io(async {
        assert_eq!(
            agents
                .reconcile_creation(&origin, &same_name, || true)
                .await
                .unwrap(),
            Recovery::NotStarted
        );
        assert!(
            agents
                .create_tracked(&origin, &same_name, || true)
                .await
                .is_err()
        );
        assert_eq!(
            agents
                .reconcile_creation(&origin, &same_name, || true)
                .await
                .unwrap(),
            Recovery::Unknown
        );
        assert_eq!(host.conversation.creation.counts(), [0; 4]);

        let created = agents
            .create_tracked(&origin, &request, || true)
            .await
            .unwrap();
        assert_eq!(created.repository.id.0, "native-id-proved");
        assert_eq!(created.chat, "created-chat-native-id-proved");
        drop(agents);
        let reopened = open(home.path(), &clock, &host);
        assert_eq!(
            reopened
                .reconcile_creation(&origin, &request, || true)
                .await
                .unwrap(),
            Recovery::Complete(created)
        );
        let mut other = origin.clone();
        other.principal = "a different phone".into();
        assert_eq!(
            reopened
                .reconcile_creation(&other, &request, || true)
                .await
                .unwrap(),
            Recovery::NotStarted
        );
        let denied = reopened
            .reconcile_creation(&origin, &request, || false)
            .await
            .unwrap_err();
        assert_eq!(denied.to_string(), "Agent creation is unavailable");
        assert!(
            reopened
                .create_tracked(&origin, &request, || true)
                .await
                .is_err()
        );
        assert_eq!(host.conversation.creation.counts(), [1; 4]);
        let turns = host.conversation.turns.lock().unwrap();
        assert_eq!(turns.len(), 1);
        assert!(turns[0].text.ends_with("A private test purpose"));
    });
}

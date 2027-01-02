//! Shared single-repository host fixtures and run lifecycle helpers.

#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use heiko_agent::{
    agent::{Agent, Prompt},
    event::RunEvent,
    tool::RunId,
};
use heiko_store::{Append, Completion, NewRun, RequestId, Store, TurnUsage};
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_plugin::{
    Services,
    SessionOrigin,
    agents::{
        AgentId,
        work::{
            Assignment,
            Brief,
            Checkout as Work,
            Delegation,
            Request,
            Tracker,
        },
    },
};
use heiko_ui_state::{
    models::{Effort, ModelChoice},
    view::RunView,
};
use heiko_vcs::{Checkout, Identity};
use serde_json::json;

use super::LuauSettings as _;

/// The repository a host under test lists, made from the clone it
/// is given, as a clone from GitHub would be.
pub const REPO: &str = "repo";

/// A fresh temporary directory kept on disk for a test host's files.
pub fn own_dir() -> PathBuf {
    tempfile::tempdir().unwrap().keep()
}

/// Standard multi-threaded Tokio runtime for synchronous test entry points.
pub fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Standard [`HostConfig`] rooted under `dir`.
pub fn host_config(dir: &Path) -> HostConfig {
    HostConfig {
        credentials: Credentials::new(dir.join("config")),
        model: Some("gpt-6-luna".into()),
        store: dir.join("runs.db"),
        repos: dir.join("repos"),
        settings: HostConfig::settings_in(dir),
        repository_list: dir.join("repositories.json"),
        home: Some(dir.join("home")),
        services: Services::default(),
    }
}

/// Wraps `checkout` in a `JjRepository` with the default test identity.
pub fn jj_repo(checkout: Checkout) -> Arc<heiko_vcs::JjRepository> {
    Arc::new(heiko_vcs::JjRepository::new(checkout, Identity::default()))
}

/// Turns off memory's post-run pass so scripted models only answer the
/// requests their test scripts write.
pub fn disable_memory_after_run(host: Host) -> Host {
    host.with_luau_settings(
        heiko_luau_plugins::names::MEMORY,
        serde_json::json!({ "after_each_run": false }),
    )
}

pub fn host(llm: ScriptedModel) -> (Host, heiko_ui::host::HostWiring) {
    host_on(llm, &own_dir())
}

/// A checkout imported from `clone`, which is made a Git repository
/// with one commit first if it is not one.
pub fn checkout_of(clone: &Path) -> Checkout {
    if !clone.join(".git").exists() {
        git(clone, &["init", "--quiet"]);
        git(
            clone,
            &["commit", "--quiet", "--allow-empty", "-m", "first"],
        );
    }
    heiko_vcs::CheckoutRepo::import(
        clone.to_str().unwrap(),
        own_dir().join("p"),
        Identity::default(),
    )
    .map(Checkout::from)
    .unwrap()
}

/// A checkout imported from a fresh empty-commit Git repository.
pub fn fresh_checkout() -> Checkout {
    checkout_of(&own_dir())
}

/// Initializes a Git repo at `src` with `README.md` (`"hello\n"`) if needed
/// and imports it into `dst`.
pub fn checkout_with_readme(src: &Path, dst: &Path) -> Checkout {
    if !src.join(".git").exists() {
        git(src, &["init", "--quiet"]);
        std::fs::write(src.join("README.md"), "hello\n").unwrap();
        git(src, &["add", "README.md"]);
        git(src, &["commit", "--quiet", "-m", "first"]);
    }
    heiko_vcs::CheckoutRepo::import(
        src.to_str().unwrap(),
        dst.to_path_buf(),
        Identity::default(),
    )
    .map(Checkout::from)
    .unwrap()
}

/// A host keeping all of its files under `dir`, with memory's post-run pass
/// disabled.
pub fn host_in(
    dir: &Path,
    runtime: tokio::runtime::Runtime,
    store: Store,
    agent: Agent,
) -> (Host, heiko_ui::host::HostWiring) {
    crate::install();
    let (host, events) =
        Host::with_agent(runtime, agent, store, host_config(dir)).unwrap();
    (disable_memory_after_run(host), events)
}

/// [`host_in`] backed by an in-memory SQLite store and a `"coder"` agent on
/// `llm`.
pub fn host_in_memory(
    dir: &Path,
    llm: ScriptedModel,
) -> (Host, heiko_ui::host::HostWiring) {
    let rt = runtime();
    let store = rt.block_on(heiko_store_sqlite::memory()).unwrap();
    host_in(dir, rt, store, Agent::new(llm).name("coder"))
}

/// [`host_in_memory`] with `checkout` registered as [`REPO`].
pub fn host_in_dir(
    dir: &Path,
    llm: ScriptedModel,
    checkout: Checkout,
) -> (Host, heiko_ui::host::HostWiring) {
    let (host, events) = host_in_memory(dir, llm);
    (
        host.with_repository(REPO, jj_repo(checkout)).unwrap(),
        events,
    )
}

pub fn host_on(
    llm: ScriptedModel,
    root: &Path,
) -> (Host, heiko_ui::host::HostWiring) {
    let rt = runtime();
    let store = rt.block_on(heiko_store_sqlite::memory()).unwrap();
    host_over(rt, store, llm, root)
}

/// [`host_on`] over a store in the file `db`, which a test can open
/// again to look into.
pub fn host_with_store(
    llm: ScriptedModel,
    root: &Path,
    db: &Path,
) -> (Host, heiko_ui::host::HostWiring) {
    let rt = runtime();
    let store = rt.block_on(heiko_store_sqlite::open(db)).unwrap();
    host_over(rt, store, llm, root)
}

pub fn host_over(
    runtime: tokio::runtime::Runtime,
    store: Store,
    llm: ScriptedModel,
    root: &Path,
) -> (Host, heiko_ui::host::HostWiring) {
    host_of(runtime, store, Agent::new(llm).name("coder"), root)
}

/// A host whose runs start from `agent`.
pub fn host_of(
    runtime: tokio::runtime::Runtime,
    store: Store,
    agent: Agent,
    root: &Path,
) -> (Host, heiko_ui::host::HostWiring) {
    host_given(runtime, store, agent, root, Services::default())
}

/// A host whose runs start from `agent`, which gives its plugins
/// `services`.
fn host_given(
    runtime: tokio::runtime::Runtime,
    store: Store,
    agent: Agent,
    root: &Path,
    services: Services,
) -> (Host, heiko_ui::host::HostWiring) {
    // Plugins keep their files beside the repositories, in the parent of
    // `repos`: a directory of the host's own, not the shared temporary one.
    let own = fresh_repo_list();
    let config = HostConfig {
        credentials: Credentials::new(
            fresh_repo_list().with_extension("config"),
        ),
        model: Some("gpt-6-luna".into()),
        // Unused but for its directory, where the person's images are
        // kept: the test's own.
        store: own.join("runs.db"),
        // Heiko's directory for repositories, where memory lives too: the
        // test's own.
        repos: own.join("repos"),
        // The test's own: a test that saves settings leaves others be.
        settings: fresh_repo_list().with_extension("models"),
        repository_list: fresh_repo_list(),
        home: Some(own.join("home")),
        services,
    };
    crate::install();
    let (host, events) =
        Host::with_agent(runtime, agent, store, config).unwrap();
    let host = disable_memory_after_run(host);
    (
        host.with_repository(REPO, jj_repo(checkout_of(root)))
            .unwrap(),
        events,
    )
}

/// A repository list of the test's own, so tests do not share one.
pub fn fresh_repo_list() -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    // A directory of its own: a host keeps its plugins' files next to
    // its repositories, and tests must not share them.
    let dir = std::env::temp_dir().join(format!(
        "heiko-ui-host-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("repositories.json")
}

/// Receives until `RunEnd`, with a timeout so a hang fails the test.
/// How long a test waits for what a run does. Each wait ends as soon as
/// the thing happens; the bound is generous because a run's turn ends
/// with jj work, and the tests share the machine with every other test.
pub const WAIT: Duration = Duration::from_secs(60);

pub fn try_run_event(
    events: &mut heiko_ui::host::HostWiring,
) -> Result<RunEvent, tokio::sync::mpsc::error::TryRecvError> {
    loop {
        if let heiko_ui::host::SessionEvent::Run(event) = events.try_recv()? {
            return Ok(event);
        }
    }
}

pub fn until_end(events: &mut heiko_ui::host::HostWiring) -> Vec<RunEvent> {
    let deadline = std::time::Instant::now() + WAIT;
    let mut seen = Vec::new();
    while std::time::Instant::now() < deadline {
        match try_run_event(events) {
            Ok(event) => {
                let end = matches!(event, RunEvent::RunEnd { .. });
                seen.push(event);
                if end {
                    return seen;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    panic!("no RunEnd within {WAIT:?}: {seen:?}");
}

/// Starts work as an agent does, without the Inbox turn that hands it out:
/// one agent of the tests' own, `tester`, working on `choice`'s model in a
/// change of the repository.
pub trait StartWork {
    fn start(
        &self,
        prompt: impl Into<Prompt>,
        choice: &ModelChoice,
        repo: &str,
    ) -> impl Future<Output = anyhow::Result<RunView>>;
}

impl StartWork for Host {
    async fn start(
        &self,
        prompt: impl Into<Prompt>,
        choice: &ModelChoice,
        repo: &str,
    ) -> anyhow::Result<RunView> {
        let agent = tester(self, choice).await?;
        let view = open_change(self, agent, repo).await?;
        self.resume(&view.id, prompt).await?;
        Ok(view)
    }
}

/// The agent `tester`, on `choice`'s model, hired the first time.
pub async fn tester(
    host: &Host,
    choice: &ModelChoice,
) -> anyhow::Result<AgentId> {
    let act = |body| host.plugin_act(heiko_agents::NAME, body);
    let hired = host.catalog().await.owners.and_then(|owners| {
        owners
            .iter()
            .find(|(_, info)| info.name == "tester")
            .and_then(|(id, _)| id.agent())
    });
    let agent = match hired {
        Some(agent) => agent,
        None => {
            let created = act(json!({
                "act": "create", "name": "tester", "purpose": "Test heiko",
            }))
            .await?
            .expect("a new agent has an id");
            serde_json::from_value(created["id"].clone())?
        }
    };
    let mut fields = Vec::new();
    if !choice.model.is_empty() {
        fields.push(("model", json!(choice.model)));
    }
    if let Effort::Exact(effort) = choice.effort {
        fields.push(("effort", json!(effort)));
    }
    for (field, value) in fields {
        act(json!({
            "act": "for", "agent": agent,
            "operation": { "configure": { "field": field, "value": value } },
        }))
        .await?;
    }
    Ok(agent)
}

/// A change of `agent`'s in the repository `repo`, on an issue of its own,
/// before its first turn.
pub async fn open_change(
    host: &Host,
    agent: AgentId,
    repo: &str,
) -> anyhow::Result<RunView> {
    let repo = host
        .repo(repo)
        .ok_or_else(|| anyhow::anyhow!("No listed repository {repo}"))?;
    let cx = host.host_cx();
    let id = uuid::Uuid::now_v7().to_string();
    let request = Request {
        sender: agent.into(),
        key: id.clone().try_into().expect("a request key"),
    };
    let brief: Brief = serde_json::from_value(json!({ "title": "Work" }))?;
    let issue = cx
        .services
        .get::<Arc<dyn Tracker>>()
        .ok_or_else(|| anyhow::anyhow!("No tracker"))?
        .file(agent, &request, &brief)
        .await?;
    let origin = SessionOrigin::Checkout {
        agent,
        checkout: repo.id.clone(),
        delegation: Delegation {
            issue: issue.clone(),
            grant: RequestId::fresh().into(),
        },
    };
    cx.store
        .create_run(&NewRun {
            id: &id,
            agent: "coder",
            model: "test",
        })
        .await?;
    cx.store
        .append(
            Append::Open {
                run: &id,
                request: RequestId::fresh(),
                origin: &origin,
            },
            &[],
            TurnUsage::default(),
            &[],
        )
        .await?;
    let done = Completion::Done {
        text: String::new(),
    };
    cx.store.finish_run(&id, "test", &done).await?;
    let work = Assignment {
        checkout: Work {
            via: None,
            run: RunId(id.as_str().into()),
            issue,
            repository: repo.id,
        },
        inbox: RunId("inbox".into()),
        brief,
    };
    let kept = host.plugin_dir(heiko_agents::NAME);
    heiko_agents::adopt_change(&kept, agent, &work).await?;
    host.history()
        .await?
        .into_iter()
        .find(|view| view.id.0.as_ref() == id)
        .ok_or_else(|| anyhow::anyhow!("The new change is not listed"))
}

/// Starts a top-level run in the repository with `prompt`, the run the
/// others nest under (runs nest one level), and returns its id.
pub fn top_level(host: &Host, prompt: &str) -> RunId {
    host.block_on(host.start(prompt, &ModelChoice::default(), REPO))
        .unwrap()
        .id
}

/// Closes `host` and waits until nothing holds it. A host opened on the same
/// data while the old one still works would race it, which heiko itself
/// prevents with its instance lock.
pub fn close(
    host: std::sync::Arc<Host>,
    channels: heiko_ui::host::HostChannels,
) {
    channels.closed.cancel();
    drop(channels);
    host.detach();
    let held = std::sync::Arc::downgrade(&host);
    drop(host);
    let deadline = std::time::Instant::now() + WAIT;
    while held.strong_count() > 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the host is still held after it closed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn wait_until_done(host: &Host, run: &RunId) {
    let deadline = std::time::Instant::now() + WAIT;
    while host.is_running(run) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!host.is_running(run));
}

/// Receives until `RunEnd` and then waits for `run` to stop running.
pub fn finish_run(
    host: &Host,
    events: &mut heiko_ui::host::HostWiring,
    run: &RunId,
) -> Vec<RunEvent> {
    let seen = until_end(events);
    wait_until_done(host, run);
    seen
}

/// Starts a top-level run in [`REPO`] with `prompt` and waits for it to finish.
pub fn start_and_finish(
    host: &Host,
    events: &mut heiko_ui::host::HostWiring,
    prompt: &str,
) -> RunId {
    let id = top_level(host, prompt);
    finish_run(host, events, &id);
    id
}

/// Resumes `run` with `prompt` (default model choice) and waits for it to
/// finish.
pub fn resume_and_finish(
    host: &Host,
    events: &mut heiko_ui::host::HostWiring,
    run: &RunId,
    prompt: &str,
) {
    host.block_on(host.resume(run, prompt)).unwrap();
    finish_run(host, events, run);
}

/// A host keeping its files in `dir` with all built-in Luau plugins enabled,
/// `checkout` registered as [`REPO`], and an optional decider service.
pub fn host_with_luau_plugins(
    dir: &Path,
    llm: ScriptedModel,
    checkout: Checkout,
    decide: Option<Arc<dyn heiko_decide::Decider>>,
) -> (Host, heiko_ui::host::HostWiring) {
    super::enable_all_luau_plugins(dir);
    let (host, events) = host_in_dir(dir, llm, checkout);
    let host = match decide {
        Some(decide) => host.with_service(heiko_decide::Upstream(decide)),
        None => host,
    };
    (host, events)
}

/// A Luau plugin's folded state in `view`, or `Value::Null` when absent.
pub fn luau_plugin_state(
    view: &heiko_ui_state::view::RunView,
    plugin: &str,
) -> serde_json::Value {
    view.plugin_states
        .get(heiko_luau_plugins::NAME)
        .map(|state| state.json()["plugins"][plugin]["state"].clone())
        .unwrap_or_default()
}

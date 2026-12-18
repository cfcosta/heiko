//! Shared single-repository host fixtures and run lifecycle helpers.

#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use heiko_agent::{agent::Agent, event::RunEvent, tool::RunId};
use heiko_cli_agent::process::CliSearchPath;
use heiko_store::Store;
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_plugin::Services;
use heiko_ui_state::models::ModelChoice;
use heiko_vcs::{Checkout, Identity};
use tokio::sync::mpsc::UnboundedReceiver;

use super::LuauSettings as _;

/// The repository a host under test lists, made from the clone it
/// is given, as a clone from GitHub would be.
pub(crate) const REPO: &str = "repo";

/// A fresh temporary directory kept on disk for a test host's files.
pub(crate) fn own_dir() -> PathBuf {
    tempfile::tempdir().unwrap().keep()
}

/// Standard multi-threaded Tokio runtime for synchronous test entry points.
pub(crate) fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// What a test's host gives its plugins: CLIs are looked for nowhere, so
/// the Claude Code and Antigravity providers offer no model, whatever is
/// on the `PATH` of the machine the test runs on.
pub(crate) fn services() -> Services {
    Services::default().with(CliSearchPath::nowhere())
}

/// Standard [`HostConfig`] rooted under `dir`.
pub(crate) fn host_config(dir: &Path) -> HostConfig {
    HostConfig {
        credentials: Credentials::new(dir.join("config")),
        model: Some("gpt-6-luna".into()),
        store: dir.join("runs.db"),
        repos: dir.join("repos"),
        settings: dir.join("models.json"),
        project_list: dir.join("projects.json"),
        home: Some(dir.join("home")),
        services: services(),
    }
}

/// Wraps `checkout` in a `JjRepository` with the default test identity.
pub(crate) fn jj_repo(checkout: Checkout) -> Arc<heiko_vcs::JjRepository> {
    Arc::new(heiko_vcs::JjRepository::new(checkout, Identity::default()))
}

/// Turns off memory's post-run pass so scripted models only answer the
/// requests their test scripts write.
pub(crate) fn disable_memory_after_run(host: Host) -> Host {
    host.with_luau_settings(
        heiko_luau_plugins::names::MEMORY,
        serde_json::json!({ "after_each_run": false }),
    )
}

/// Stamps `"owner/repo"` as the forge on saved repositories in
/// `root/projects.json`, so restarted hosts keep their main chat across starts.
pub(crate) fn stamp_forge_on_project_list(root: &Path) {
    let list = root.join("projects.json");
    if let Ok(text) = std::fs::read_to_string(&list) {
        let mut saved: serde_json::Value = serde_json::from_str(&text).unwrap();
        for repo in saved["repos"].as_array_mut().into_iter().flatten() {
            repo["forge"] = serde_json::json!("owner/repo");
        }
        std::fs::write(&list, saved.to_string()).unwrap();
    }
}

pub(crate) fn host(llm: ScriptedModel) -> (Host, UnboundedReceiver<RunEvent>) {
    host_on(llm, &own_dir())
}

/// A checkout imported from `clone`, which is made a Git repository
/// with one commit first if it is not one.
pub(crate) fn checkout_of(clone: &Path) -> Checkout {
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
pub(crate) fn fresh_checkout() -> Checkout {
    checkout_of(&own_dir())
}

/// Initializes a Git repo at `src` with `README.md` (`"hello\n"`) if needed
/// and imports it into `dst`.
pub(crate) fn checkout_with_readme(src: &Path, dst: &Path) -> Checkout {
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
pub(crate) fn host_in(
    dir: &Path,
    runtime: tokio::runtime::Runtime,
    store: Store,
    agent: Agent,
) -> (Host, UnboundedReceiver<RunEvent>) {
    heiko::install();
    let (host, events) =
        Host::with_agent(runtime, agent, store, host_config(dir));
    (disable_memory_after_run(host), events)
}

/// [`host_in`] backed by an in-memory SQLite store and a `"coder"` agent on
/// `llm`.
pub(crate) fn host_in_memory(
    dir: &Path,
    llm: ScriptedModel,
) -> (Host, UnboundedReceiver<RunEvent>) {
    let rt = runtime();
    let store = rt.block_on(heiko_store_sqlite::memory()).unwrap();
    host_in(dir, rt, store, Agent::new(llm).name("coder"))
}

/// [`host_in_memory`] with `checkout` registered as [`REPO`].
pub(crate) fn host_in_dir(
    dir: &Path,
    llm: ScriptedModel,
    checkout: Checkout,
) -> (Host, UnboundedReceiver<RunEvent>) {
    let (host, events) = host_in_memory(dir, llm);
    (host.with_repository(REPO, jj_repo(checkout)), events)
}

pub(crate) fn host_on(
    llm: ScriptedModel,
    root: &Path,
) -> (Host, UnboundedReceiver<RunEvent>) {
    let rt = runtime();
    let store = rt.block_on(heiko_store_sqlite::memory()).unwrap();
    host_over(rt, store, llm, root)
}

/// [`host_on`] over a store in the file `db`, which a test can open
/// again to look into.
pub(crate) fn host_with_store(
    llm: ScriptedModel,
    root: &Path,
    db: &Path,
) -> (Host, UnboundedReceiver<RunEvent>) {
    let rt = runtime();
    let store = rt.block_on(heiko_store_sqlite::open(db)).unwrap();
    host_over(rt, store, llm, root)
}

pub(crate) fn host_over(
    runtime: tokio::runtime::Runtime,
    store: Store,
    llm: ScriptedModel,
    root: &Path,
) -> (Host, UnboundedReceiver<RunEvent>) {
    host_of(runtime, store, Agent::new(llm).name("coder"), root)
}

/// A host whose runs start from `agent`.
pub(crate) fn host_of(
    runtime: tokio::runtime::Runtime,
    store: Store,
    agent: Agent,
    root: &Path,
) -> (Host, UnboundedReceiver<RunEvent>) {
    host_given(runtime, store, agent, root, services())
}

/// [`host_on`] on a machine whose CLIs are in `search`.
pub(crate) fn host_with_clis(
    llm: ScriptedModel,
    root: &Path,
    search: CliSearchPath,
) -> (Host, UnboundedReceiver<RunEvent>) {
    let rt = runtime();
    let store = rt.block_on(heiko_store_sqlite::memory()).unwrap();
    let agent = Agent::new(llm).name("coder");
    host_given(rt, store, agent, root, Services::default().with(search))
}

/// A host whose runs start from `agent`, which gives its plugins
/// `services`.
fn host_given(
    runtime: tokio::runtime::Runtime,
    store: Store,
    agent: Agent,
    root: &Path,
    services: Services,
) -> (Host, UnboundedReceiver<RunEvent>) {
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
        project_list: fresh_repo_list(),
        home: Some(own.join("home")),
        services,
    };
    heiko::install();
    let (host, events) = Host::with_agent(runtime, agent, store, config);
    let host = disable_memory_after_run(host);
    (
        host.with_repository(REPO, jj_repo(checkout_of(root))),
        events,
    )
}

/// A repository list of the test's own, so tests do not share one.
pub(crate) fn fresh_repo_list() -> PathBuf {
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
    dir.join("projects.json")
}

/// Receives until `RunEnd`, with a timeout so a hang fails the test.
/// How long a test waits for what a run does. Each wait ends as soon as
/// the thing happens; the bound is generous because a run's turn ends
/// with jj work, and the tests share the machine with every other test.
pub(crate) const WAIT: Duration = Duration::from_secs(60);

pub(crate) fn until_end(
    events: &mut UnboundedReceiver<RunEvent>,
) -> Vec<RunEvent> {
    let deadline = std::time::Instant::now() + WAIT;
    let mut seen = Vec::new();
    while std::time::Instant::now() < deadline {
        match events.try_recv() {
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

/// Starts a top-level run in the repository with `prompt`, the run the
/// others nest under (runs nest one level), and returns its id.
pub(crate) fn top_level(host: &Host, prompt: &str) -> RunId {
    host.block_on(host.start(prompt, &ModelChoice::default(), REPO))
        .unwrap()
        .id
}

pub(crate) fn wait_until_done(host: &Host, run: &RunId) {
    let deadline = std::time::Instant::now() + WAIT;
    while host.is_running(run) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!host.is_running(run));
}

/// Receives until `RunEnd` and then waits for `run` to stop running.
pub(crate) fn finish_run(
    host: &Host,
    events: &mut UnboundedReceiver<RunEvent>,
    run: &RunId,
) -> Vec<RunEvent> {
    let seen = until_end(events);
    wait_until_done(host, run);
    seen
}

/// Starts a top-level run in [`REPO`] with `prompt` and waits for it to finish.
pub(crate) fn start_and_finish(
    host: &Host,
    events: &mut UnboundedReceiver<RunEvent>,
    prompt: &str,
) -> RunId {
    let id = top_level(host, prompt);
    finish_run(host, events, &id);
    id
}

/// Resumes `run` with `prompt` (default model choice) and waits for it to
/// finish.
pub(crate) fn resume_and_finish(
    host: &Host,
    events: &mut UnboundedReceiver<RunEvent>,
    run: &RunId,
    prompt: &str,
) {
    host.block_on(host.resume(run, prompt, &ModelChoice::default()))
        .unwrap();
    finish_run(host, events, run);
}

/// Forks `parent` at `turn` with `prompt` (default model choice) and waits for
/// the fork to finish.
pub(crate) fn fork_and_finish(
    host: &Host,
    events: &mut UnboundedReceiver<RunEvent>,
    parent: &RunId,
    turn: Option<u32>,
    prompt: &str,
) -> RunId {
    let id = host
        .block_on(host.fork(parent, turn, prompt, &ModelChoice::default()))
        .unwrap()
        .id;
    finish_run(host, events, &id);
    id
}

/// A host keeping its files in `dir` with all built-in Luau plugins enabled,
/// `checkout` registered as [`REPO`], and an optional decider service.
pub(crate) fn host_with_luau_plugins(
    dir: &Path,
    llm: ScriptedModel,
    checkout: Checkout,
    decide: Option<Arc<dyn heiko_decide::Decider>>,
) -> (Host, UnboundedReceiver<RunEvent>) {
    super::enable_all_luau_plugins(dir);
    let (host, events) = host_in_dir(dir, llm, checkout);
    let host = match decide {
        Some(decide) => host.with_service(heiko_decide::Upstream(decide)),
        None => host,
    };
    (host, events)
}

/// A Luau plugin's folded state in `view`, or `Value::Null` when absent.
pub(crate) fn luau_plugin_state(
    view: &heiko_ui_state::view::RunView,
    plugin: &str,
) -> serde_json::Value {
    view.plugin_states
        .get(heiko_luau_plugins::NAME)
        .map(|state| state.json()["plugins"][plugin]["state"].clone())
        .unwrap_or_default()
}

//! Shared single-repository host fixtures and run lifecycle helpers.

use std::{path::Path, time::Duration};

use heiko_agent::{agent::Agent, event::RunEvent};
use heiko_store::Store;
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_state::models::ModelChoice;
use heiko_vcs::{Checkout, Identity};
use tokio::sync::mpsc::UnboundedReceiver;

use super::LuauSettings as _;

/// The repository a host under test lists, made from the clone it
/// is given, as a clone from GitHub would be.
pub(crate) const REPO: &str = "repo";

pub(crate) fn host(llm: ScriptedModel) -> (Host, UnboundedReceiver<RunEvent>) {
    host_on(llm, &tempfile::tempdir().unwrap().keep())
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
        tempfile::tempdir().unwrap().keep().join("p"),
        Identity::default(),
    )
    .map(Checkout::from)
    .unwrap()
}

pub(crate) fn host_on(
    llm: ScriptedModel,
    root: &Path,
) -> (Host, UnboundedReceiver<RunEvent>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    host_over(runtime, store, llm, root)
}

/// [`host_on`] over a store in the file `db`, which a test can open
/// again to look into.
pub(crate) fn host_with_store(
    llm: ScriptedModel,
    root: &Path,
    db: &Path,
) -> (Host, UnboundedReceiver<RunEvent>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(heiko_store_sqlite::open(db)).unwrap();
    host_over(runtime, store, llm, root)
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
        services: Default::default(),
    };
    heiko::install();
    let (host, events) = Host::with_agent(runtime, agent, store, config);
    // Memory's pass after each run asks the model once more: these
    // scripts answer only the requests they write.
    let host = host.with_luau_settings(
        heiko_luau_plugins::names::MEMORY,
        serde_json::json!({ "after_each_run": false }),
    );
    (
        host.with_repository(
            REPO,
            std::sync::Arc::new(heiko_vcs::JjRepository::new(
                checkout_of(root),
                Identity::default(),
            )),
        ),
        events,
    )
}

/// A repository list of the test's own, so tests do not share one.
pub(crate) fn fresh_repo_list() -> std::path::PathBuf {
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
pub(crate) fn top_level(host: &Host, prompt: &str) -> heiko_agent::tool::RunId {
    host.block_on(host.start(prompt, &ModelChoice::default(), REPO))
        .unwrap()
        .id
}

pub(crate) fn wait_until_done(host: &Host, run: &heiko_agent::tool::RunId) {
    let deadline = std::time::Instant::now() + WAIT;
    while host.is_running(run) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!host.is_running(run));
}

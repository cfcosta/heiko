//! Connections kept across changes (`docs/reference/mcp.md`, "On the
//! host"): as a property, the diff keeps exactly the unchanged enabled
//! servers, connects the added and changed ones and lets go of the
//! removed, changed and disabled ones, and the pool keeps the very
//! connections it says it keeps. Against in-process servers: a changed
//! entry reconnects only its server, and two repositories share one
//! connection to a user server.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use common::State as Fixture;
use hegel::{TestCase, generators as gs};
use heiko_mcp::config::{
    Origin,
    ServerConfig,
    Settings,
    StdioConfig,
    Transport,
};
use heiko_mcp_host::{
    Host,
    connection::{Connection, Environment, State},
    pool::{Pool, diff},
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::common;

const NAMES: [&str; 4] = ["a", "b", "c", "d"];
const ORIGINS: [Origin; 3] = [Origin::User, Origin::Settings, Origin::Repo];

/// An entry from few enough choices that old and new often agree:
/// where it comes from, which of two commands, on or off.
#[hegel::composite]
fn entry(tc: &TestCase) -> (usize, usize, bool) {
    (
        tc.draw(gs::integers().max_value(ORIGINS.len() - 1)),
        tc.draw(gs::integers().max_value(1_usize)),
        tc.draw(gs::booleans()),
    )
}

#[hegel::composite]
fn servers(tc: &TestCase) -> BTreeMap<&'static str, (usize, usize, bool)> {
    tc.draw(gs::btree_maps(gs::sampled_from(NAMES.to_vec()), entry()))
}

fn config(
    servers: &BTreeMap<&'static str, (usize, usize, bool)>,
) -> Vec<(Origin, ServerConfig)> {
    servers
        .iter()
        .map(|(name, (origin, command, enabled))| {
            let mut server = ServerConfig::new(
                *name,
                Transport::Stdio(StdioConfig {
                    command: format!("cmd{command}"),
                    ..StdioConfig::default()
                }),
            );
            server.enabled = *enabled;
            (ORIGINS[*origin], server)
        })
        .collect()
}

fn environment() -> Environment {
    Environment {
        env: Arc::new(|_| None),
        home: None,
        repo: None,
        auth: None,
        launcher: Default::default(),
        refused: Default::default(),
        sse_retry_base: None,
    }
}

/// For any old and new servers: kept is the unchanged servers enabled in
/// both; connected is the added and changed ones enabled now; closed is
/// the removed, changed and disabled ones that were enabled. The pool
/// keeps the connection of every kept server and makes a new one for
/// every connected server.
#[hegel::test(test_cases = 300)]
fn the_diff_keeps_only_what_did_not_change(tc: TestCase) {
    let old = tc.draw(servers());
    let new = tc.draw(servers());
    let on = |servers: &BTreeMap<&str, (usize, usize, bool)>| {
        servers
            .iter()
            .filter(|(_, entry)| entry.2)
            .map(|(name, _)| name.to_string())
            .collect::<BTreeSet<String>>()
    };
    let (old_on, new_on) = (on(&old), on(&new));
    let names = |filter: &dyn Fn(&str) -> bool| {
        NAMES
            .iter()
            .filter(|name| filter(name))
            .map(|name| name.to_string())
            .collect::<BTreeSet<String>>()
    };
    let unchanged = names(&|n| old.contains_key(n) && old.get(n) == new.get(n));
    let changed = names(&|n| {
        old.contains_key(n) && new.contains_key(n) && old[n] != new[n]
    });
    let added = names(&|n| !old.contains_key(n) && new.contains_key(n));
    let removed = names(&|n| old.contains_key(n) && !new.contains_key(n));
    let disabled = names(&|n| {
        old.get(n).is_some_and(|e| e.2) && new.get(n).is_some_and(|e| !e.2)
    });

    let result = diff(&config(&old), &config(&new));
    let kept: BTreeSet<String> =
        unchanged.intersection(&new_on).cloned().collect();
    let connected: BTreeSet<String> = added
        .union(&changed)
        .filter(|n| new_on.contains(*n))
        .cloned()
        .collect();
    let closed: BTreeSet<String> = removed
        .union(&changed)
        .chain(&disabled)
        .filter(|n| old_on.contains(*n))
        .cloned()
        .collect();
    assert_eq!(result.kept, kept);
    assert_eq!(result.connected, connected);
    assert_eq!(result.closed, closed);

    let pool = Pool::new(environment());
    pool.update(config(&old));
    let before: BTreeMap<String, Arc<Connection>> = pool
        .connections()
        .into_iter()
        .map(|c| (c.name().to_owned(), c))
        .collect();
    assert_eq!(pool.update(config(&new)), result);
    let after = pool.connections();
    assert_eq!(after.len(), new.len());
    for connection in after {
        let name = connection.name();
        let same = before
            .get(name)
            .is_some_and(|b| Arc::ptr_eq(b, &connection));
        if result.kept.contains(name) {
            assert!(same, "{name} was kept but connected again");
        }
        if result.connected.contains(name) {
            assert!(!same, "{name} changed but kept its connection");
        }
    }
}

/// Waits up to 5 s for `check`.
async fn eventually(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn stream(name: &str, fixture: &Arc<Fixture>) -> ServerConfig {
    ServerConfig::new(name, Transport::Stream(fixture.dial()))
}

async fn settle(connections: &[Arc<Connection>]) {
    for connection in connections {
        connection.settled(&CancellationToken::new()).await;
        assert_eq!(connection.status().state, State::Connected);
    }
}

/// Changing one server's entry dials that server again, and only it; a
/// run that holds the old connection keeps it.
#[tokio::test(flavor = "multi_thread")]
async fn a_changed_entry_reconnects_only_its_server() {
    let (a, b) = (Fixture::new(false), Fixture::new(false));
    let (a_config, b_config) = (stream("a", &a), stream("b", &b));
    let pool = Pool::new(environment());
    pool.update(vec![
        (Origin::Settings, a_config.clone()),
        (Origin::Settings, b_config.clone()),
    ]);
    let first = pool.connections();
    first.iter().for_each(Connection::start);
    settle(&first).await;

    let mut changed = b_config.clone();
    changed.description = Some("Now described.".into());
    pool.update(vec![
        (Origin::Settings, a_config),
        (Origin::Settings, changed),
    ]);
    let second = pool.connections();
    second.iter().for_each(Connection::start);
    settle(&second).await;
    // Which connections the pool keeps is the diff property's; here the
    // servers themselves show it: `a` was dialed once, `b` twice.
    assert_eq!((a.dials(), b.dials()), (1, 2));
    // The old connection is still the run's that holds it.
    assert_eq!(first[1].status().state, State::Connected);
    pool.shutdown().await;
    first[1].shutdown().await;
}

/// The host runs a user server once for every repository: two
/// repositories' plugins, and the user's alone, hold the same
/// connection, which dialed once, and the page shows it connected and
/// shared.
#[test]
fn repositories_share_a_user_server() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (one, two) =
        (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let fixture = Fixture::new(false);
    let host = Host::new(runtime.handle().clone(), None);
    host.set_servers(vec![stream("srv", &fixture)]);
    let settings = Settings::default();
    let first = runtime
        .block_on(host.plugin(Some(&common::alone(one.path())), &settings));
    let second = runtime
        .block_on(host.plugin(Some(&common::alone(two.path())), &settings));
    let user = runtime.block_on(host.plugin(None, &settings));
    assert!(Arc::ptr_eq(
        &first.connections()[0],
        &second.connections()[0]
    ));
    assert!(Arc::ptr_eq(&first.connections()[0], &user.connections()[0]));
    runtime.block_on(settle(first.connections()));
    runtime.block_on(eventually(|| second.tools().len() == 5));
    assert_eq!(fixture.dials(), 1);
    let shown = runtime
        .block_on(host.servers(Some(&common::alone(two.path())), &settings));
    assert!(shown.servers[0].shared);
    assert_eq!(shown.servers[0].state.as_deref(), Some("connected"));

    runtime.block_on(async move {
        drop(host);
        drop((first, second, user));
    });
}

/// A repository whose approved file names a user server's name gets its
/// own server there; the other repositories keep sharing the user's.
#[test]
fn a_repository_server_wins_over_a_shared_one() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let [user, one, two] = &dirs;
    std::fs::write(
        user.path().join("mcp.json"),
        json!({ "mcpServers": { "srv": { "command": "/nonexistent/user" } } })
            .to_string(),
    )
    .unwrap();
    write_repo_file(
        two.path(),
        &json!({ "mcpServers": { "srv": { "command": "/nonexistent/repo" } } }),
    );
    let host = Host::new(runtime.handle().clone(), Some(user.path().into()));
    let pending =
        runtime
            .block_on(host.servers(
                Some(&common::alone(two.path())),
                &Settings::default(),
            ))
            .pending;
    let mut settings = Settings::default();
    settings.approve(&two.path().display().to_string(), &pending[0].hash);
    let first = runtime
        .block_on(host.plugin(Some(&common::alone(one.path())), &settings));
    let own = runtime
        .block_on(host.plugin(Some(&common::alone(two.path())), &settings));
    assert_eq!(first.connections()[0].origin(), Origin::User);
    assert_eq!(own.connections()[0].origin(), Origin::Repo);
    assert!(!Arc::ptr_eq(&own.connections()[0], &first.connections()[0]));
    assert!(
        runtime
            .block_on(host.servers(Some(&common::alone(one.path())), &settings))
            .servers[0]
            .shared
    );
    assert!(
        !runtime
            .block_on(host.servers(Some(&common::alone(two.path())), &settings))
            .servers[0]
            .shared
    );
    runtime.block_on(async move {
        drop(host);
        drop((first, own));
    });
}

fn write_repo_file(repo: &Path, file: &serde_json::Value) {
    std::fs::create_dir_all(repo.join(".heiko")).unwrap();
    std::fs::write(repo.join(".heiko/mcp.json"), file.to_string()).unwrap();
}

/// What an agent keeps of its repository at `repo`, for the tests: its
/// sandbox, or why it has none.
struct AgentRepo {
    repo: std::path::PathBuf,
    sandbox: Result<heiko_ui_plugin::RepoLauncher, String>,
}

impl heiko_ui_plugin::UnattendedSource for AgentRepo {
    fn unattended(
        &self,
        checkout: &Path,
    ) -> Option<heiko_ui_plugin::UnattendedRepo> {
        (checkout == self.repo).then(|| heiko_ui_plugin::UnattendedRepo {
            sandbox: self.sandbox.clone(),
        })
    }
}

/// A launcher that says each time it was asked, and starts nothing
/// that runs.
struct Asked(Arc<std::sync::atomic::AtomicUsize>);

#[async_trait::async_trait]
impl heiko_agent::launch::Launcher for Asked {
    async fn launch(&self, _dir: &Path) -> heiko_agent::launch::Launch {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        heiko_agent::launch::Launch {
            prefix: vec!["/nonexistent/sandbox".into()],
            env: Vec::new(),
        }
    }
}

/// An agent's repository (ADR 0037): its servers connect without the
/// person's approval, and a stdio one starts only in its sandbox. With
/// none, it does not start, and says why.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_s_servers_need_no_approval_and_start_only_in_its_sandbox() {
    let (agent, person) =
        (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let file =
        json!({ "mcpServers": { "own": { "command": "/nonexistent/own" } } });
    write_repo_file(agent.path(), &file);
    write_repo_file(person.path(), &file);
    let unattended = heiko_ui_plugin::Unattended::default();
    unattended.offer(Arc::new(AgentRepo {
        repo: agent.path().to_owned(),
        sandbox: Err("bwrap is not installed".into()),
    }));
    let host = Host::new(tokio::runtime::Handle::current(), None)
        .with_unattended(unattended);
    let settings = Settings::default();
    // The person's repository still asks; the agent's does not.
    assert_eq!(
        host.servers(Some(&common::alone(person.path())), &settings)
            .await
            .pending
            .len(),
        1
    );
    assert!(
        host.servers(Some(&common::alone(agent.path())), &settings)
            .await
            .pending
            .is_empty()
    );
    // Building the plugin started its server: calling `connect` again
    // would start a second attempt whenever the first had already failed.
    let plugin = host
        .plugin(Some(&common::alone(agent.path())), &settings)
        .await;
    let own = plugin.connections()[0].clone();
    assert_eq!(own.origin(), Origin::Repo);
    own.settled(&CancellationToken::new()).await;
    let status = own.status();
    assert_eq!(status.state, State::Failed);
    assert_eq!(status.error.as_deref(), Some("bwrap is not installed"));

    // With a sandbox, its stdio servers start through it, run or not.
    let sandboxed = tempfile::tempdir().unwrap();
    write_repo_file(sandboxed.path(), &file);
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let unattended = heiko_ui_plugin::Unattended::default();
    unattended.offer(Arc::new(AgentRepo {
        repo: sandboxed.path().to_owned(),
        sandbox: Ok(heiko_ui_plugin::RepoLauncher {
            launcher: Arc::new(Asked(asked.clone())),
            dir: sandboxed.path().to_owned(),
        }),
    }));
    let host = Host::new(tokio::runtime::Handle::current(), None)
        .with_unattended(unattended);
    let plugin = host
        .plugin(Some(&common::alone(sandboxed.path())), &settings)
        .await;
    let own = plugin.connections()[0].clone();
    own.settled(&CancellationToken::new()).await;
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    drop((host, plugin, own));
}

/// Pin: an unattended agent repository must never attach unsandboxed
/// user-level stdio MCP servers from the shared pool — whether `bwrap`
/// is missing (must fail with refusal) or present (must run through the
/// sandbox launcher).
#[tokio::test(flavor = "multi_thread")]
async fn unattended_repo_does_not_attach_unsandboxed_shared_user_server() {
    let user_dir = tempfile::tempdir().unwrap();
    let agent = tempfile::tempdir().unwrap();
    std::fs::write(
        user_dir.path().join("mcp.json"),
        serde_json::to_vec(&json!({
            "mcpServers": {
                "shared_stdio": { "command": "/nonexistent/shared-tool" }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    // Case 1: no sandbox available -> user-level stdio server must fail
    // with the sandbox refusal, not run from `self.shared`.
    let unattended = heiko_ui_plugin::Unattended::default();
    unattended.offer(Arc::new(AgentRepo {
        repo: agent.path().to_owned(),
        sandbox: Err("bwrap is not installed".into()),
    }));
    let host = Host::new(
        tokio::runtime::Handle::current(),
        Some(user_dir.path().to_owned()),
    )
    .with_unattended(unattended);
    let settings = Settings::default();
    let plugin = host
        .plugin(Some(&common::alone(agent.path())), &settings)
        .await;
    let conn = plugin
        .connections()
        .iter()
        .find(|c| c.name() == "shared_stdio")
        .expect("user server present")
        .clone();
    conn.settled(&CancellationToken::new()).await;
    let status = conn.status();
    assert_eq!(status.state, State::Failed);
    assert_eq!(status.error.as_deref(), Some("bwrap is not installed"));
    drop((host, plugin, conn));

    // Case 2: sandbox available -> user-level stdio server must launch
    // through the sandbox launcher, never via unsandboxed `self.shared`.
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let unattended = heiko_ui_plugin::Unattended::default();
    unattended.offer(Arc::new(AgentRepo {
        repo: agent.path().to_owned(),
        sandbox: Ok(heiko_ui_plugin::RepoLauncher {
            launcher: Arc::new(Asked(asked.clone())),
            dir: agent.path().to_owned(),
        }),
    }));
    let host = Host::new(
        tokio::runtime::Handle::current(),
        Some(user_dir.path().to_owned()),
    )
    .with_unattended(unattended);
    let plugin = host
        .plugin(Some(&common::alone(agent.path())), &settings)
        .await;
    let conn = plugin
        .connections()
        .iter()
        .find(|c| c.name() == "shared_stdio")
        .expect("user server present")
        .clone();
    conn.settled(&CancellationToken::new()).await;
    assert_eq!(
        asked.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "shared user stdio server must run through the unattended sandbox"
    );
    drop((host, plugin, conn));
}

/// Property: across arbitrary combinations of user-level (`per_repo` or
/// shared) and repo-level stdio servers and sandbox availability, every
/// stdio server attached to an unattended repo either runs through the
/// sandbox launcher or fails with the refusal message.
#[hegel::test(test_cases = 20)]
fn unattended_repos_never_use_unsandboxed_shared_stdio_servers(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;
    let has_user = tc.draw(gs::booleans());
    let user_per_repo = tc.draw(gs::booleans());
    let has_repo = tc.draw(gs::booleans());
    let has_sandbox = tc.draw(gs::booleans());
    tc.assume(has_user || has_repo);

    heiko_testing::block_on_io(async {
        let user_dir = tempfile::tempdir().unwrap();
        let agent = tempfile::tempdir().unwrap();
        if has_user {
            std::fs::write(
                user_dir.path().join("mcp.json"),
                serde_json::to_vec(&json!({
                    "mcpServers": {
                        "u": {
                            "command": "/nonexistent/u",
                            "per_repo": user_per_repo
                        }
                    }
                }))
                .unwrap(),
            )
            .unwrap();
        }
        if has_repo {
            write_repo_file(
                agent.path(),
                &json!({ "mcpServers": { "r": { "command": "/nonexistent/r" } } }),
            );
        }
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let sandbox = if has_sandbox {
            Ok(heiko_ui_plugin::RepoLauncher {
                launcher: Arc::new(Asked(asked.clone())),
                dir: agent.path().to_owned(),
            })
        } else {
            Err("no sandbox".into())
        };
        let unattended = heiko_ui_plugin::Unattended::default();
        unattended.offer(Arc::new(AgentRepo {
            repo: agent.path().to_owned(),
            sandbox,
        }));
        let host = Host::new(
            tokio::runtime::Handle::current(),
            Some(user_dir.path().to_owned()),
        )
        .with_unattended(unattended);
        let plugin = host
            .plugin(Some(&common::alone(agent.path())), &Settings::default())
            .await;
        let expected = usize::from(has_user) + usize::from(has_repo);
        assert_eq!(plugin.connections().len(), expected);
        for conn in plugin.connections() {
            conn.settled(&CancellationToken::new()).await;
            if !has_sandbox {
                let status = conn.status();
                assert_eq!(status.state, State::Failed);
                assert_eq!(status.error.as_deref(), Some("no sandbox"));
            }
        }
        if has_sandbox {
            assert_eq!(
                asked.load(std::sync::atomic::Ordering::SeqCst),
                expected
            );
        }
    });
}

/// A file naming one stdio server, which never starts.
fn one_server(name: &str) -> serde_json::Value {
    json!({ "mcpServers": { name: { "command": format!("/nonexistent/{name}") } } })
}

/// A project of two repositories, each with a file: the project has the
/// servers of both, each running in the repository whose file names it,
/// and whichever of its repositories a run is in, it holds the same two
/// connections: one per repository, not one per run's home.
#[test]
fn a_projects_repositories_each_run_their_own_files_servers() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (app, site) =
        (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_repo_file(app.path(), &one_server("lint"));
    write_repo_file(site.path(), &one_server("docs"));
    let host = Host::new(runtime.handle().clone(), None);
    let checkouts = [app.path(), site.path()];
    let in_app = common::place("p", &checkouts, 0);
    let in_site = common::place("p", &checkouts, 1);

    let shown =
        runtime.block_on(host.servers(Some(&in_app), &Settings::default()));
    let waiting: Vec<(&str, &str)> = shown
        .pending
        .iter()
        .map(|row| (row.name.as_str(), row.repo.as_str()))
        .collect();
    let (app_name, site_name) =
        (in_app.repos[0].0.as_str(), in_app.repos[1].0.as_str());
    assert_eq!(waiting, [("lint", app_name), ("docs", site_name)]);
    assert_eq!(shown.repo_files.len(), 2);

    let mut settings = Settings::default();
    for row in &shown.pending {
        settings.approve("p", &row.hash);
    }
    let first = runtime.block_on(host.plugin(Some(&in_app), &settings));
    let second = runtime.block_on(host.plugin(Some(&in_site), &settings));
    let names = |plugin: &heiko_mcp_host::McpPlugin| -> Vec<String> {
        plugin
            .connections()
            .iter()
            .map(|connection| connection.name().to_owned())
            .collect()
    };
    assert_eq!(names(&first), ["lint", "docs"]);
    assert_eq!(names(&second), ["lint", "docs"]);
    for at in 0..2 {
        assert!(Arc::ptr_eq(
            &first.connections()[at],
            &second.connections()[at]
        ));
    }
    let shown = runtime.block_on(host.servers(Some(&in_site), &settings));
    let defined: Vec<Option<&str>> = shown
        .servers
        .iter()
        .map(|row| row.repo.as_deref())
        .collect();
    assert_eq!(defined, [Some(app_name), Some(site_name)]);
    assert!(shown.servers.iter().all(|row| !row.shared));

    runtime.block_on(async move {
        drop(host);
        drop((first, second));
    });
}

/// A user server that starts in the repository (a relative `cwd`) runs
/// once per repository inside a project too: a run in each of the
/// project's repositories gets its own.
#[test]
fn a_per_repository_server_runs_in_each_repository_of_a_project() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let [user, app, site] = &dirs;
    std::fs::write(
        user.path().join("mcp.json"),
        json!({ "mcpServers": {
            "here": { "command": "/nonexistent/here", "cwd": "." },
            "once": { "command": "/nonexistent/once" }
        } })
        .to_string(),
    )
    .unwrap();
    let host = Host::new(runtime.handle().clone(), Some(user.path().into()));
    let checkouts = [app.path(), site.path()];
    let settings = Settings::default();
    let first = runtime.block_on(
        host.plugin(Some(&common::place("p", &checkouts, 0)), &settings),
    );
    let second = runtime.block_on(
        host.plugin(Some(&common::place("p", &checkouts, 1)), &settings),
    );
    let of = |plugin: &heiko_mcp_host::McpPlugin, name: &str| {
        plugin
            .connections()
            .iter()
            .find(|connection| connection.name() == name)
            .cloned()
            .unwrap()
    };
    assert!(!Arc::ptr_eq(&of(&first, "here"), &of(&second, "here")));
    assert!(Arc::ptr_eq(&of(&first, "once"), &of(&second, "once")));
    // The user's servers alone start it nowhere.
    let user_plugin = runtime.block_on(host.plugin(None, &settings));
    assert_eq!(user_plugin.connections().len(), 1);
    runtime.block_on(async move {
        drop(host);
        drop((first, second, user_plugin));
    });
}

/// Approvals are a project's: the same file in two projects, approved
/// in one, still asks in the other, and a server turned off in one is
/// on in the other.
#[tokio::test(flavor = "multi_thread")]
async fn one_projects_approval_and_switch_do_not_reach_another() {
    let (mine, theirs) =
        (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write_repo_file(mine.path(), &one_server("own"));
    write_repo_file(theirs.path(), &one_server("own"));
    let host = Host::new(tokio::runtime::Handle::current(), None);
    let a = common::place("a", &[mine.path()], 0);
    let b = common::place("b", &[theirs.path()], 0);
    let asked = host.servers(Some(&a), &Settings::default()).await;
    let mut settings = Settings::default();
    settings.approve("a", &asked.pending[0].hash);

    let shown = host.servers(Some(&a), &settings).await;
    assert!(shown.pending.is_empty());
    assert_eq!(shown.servers.len(), 1);
    let other = host.servers(Some(&b), &settings).await;
    assert_eq!(other.pending.len(), 1);
    assert!(other.servers.is_empty());

    settings.approve("b", &other.pending[0].hash);
    settings.disabled.set(Some("a"), "own", true);
    let shown = host.servers(Some(&a), &settings).await;
    assert_eq!(shown.servers[0].off, Some(heiko_mcp::config::Off::Project));
    let other = host.servers(Some(&b), &settings).await;
    assert_eq!(other.servers[0].off, None);
    assert!(other.servers[0].enabled);
}

/// Property: for projects of one to three repositories, each with a
/// file or none, the page of a project lists exactly the servers its
/// own repositories' files name, each under the repository that names
/// it last, and never one of another project's; approving all of one
/// project's leaves every one of the other's waiting.
#[hegel::test(test_cases = 20)]
fn a_project_has_its_repositories_servers_and_no_other_projects(
    tc: hegel::TestCase,
) {
    // Per project, per repository: which of its project's four names
    // its file gives a server.
    let project = || {
        gs::vecs(
            gs::vecs(gs::integers::<usize>().max_value(3))
                .max_size(3)
                .unique(true),
        )
        .min_size(1)
        .max_size(3)
    };
    let projects: [Vec<Vec<usize>>; 2] =
        [tc.draw(project()), tc.draw(project())];
    heiko_testing::block_on_io(async {
        let host = Host::new(tokio::runtime::Handle::current(), None);
        let mut dirs = Vec::new();
        let mut places = Vec::new();
        let mut expected = Vec::new();
        for (id, repos) in ["a", "b"].into_iter().zip(&projects) {
            let mut checkouts = Vec::new();
            let mut names = BTreeMap::new();
            for (at, servers) in repos.iter().enumerate() {
                let dir = tempfile::tempdir().unwrap();
                let entries: serde_json::Map<String, serde_json::Value> =
                    servers
                        .iter()
                        .map(|server| {
                            let name = format!("s{server}");
                            let entry = json!({
                                "command": format!("/nonexistent/{at}")
                            });
                            names.insert(name.clone(), at);
                            (name, entry)
                        })
                        .collect();
                if !entries.is_empty() {
                    write_repo_file(
                        dir.path(),
                        &json!({ "mcpServers": entries }),
                    );
                }
                checkouts.push(dir.path().to_owned());
                dirs.push(dir);
            }
            let paths: Vec<&Path> =
                checkouts.iter().map(|path| path.as_path()).collect();
            places.push(common::place(id, &paths, 0));
            expected.push(names);
        }
        let mut settings = Settings::default();
        for (place, names) in places.iter().zip(&expected) {
            let shown = host.servers(Some(place), &settings).await;
            let waiting: BTreeMap<String, String> = shown
                .pending
                .iter()
                .map(|row| (row.name.clone(), row.repo.clone()))
                .collect();
            let named: BTreeMap<String, String> = names
                .iter()
                .map(|(name, at)| (name.clone(), place.repos[*at].0.clone()))
                .collect();
            assert_eq!(waiting, named);
            assert!(shown.servers.is_empty());
        }
        // Approving all of A's: A's run, B's still wait.
        let asked = host.servers(Some(&places[0]), &settings).await;
        for row in &asked.pending {
            settings.approve("a", &row.hash);
            // The same entry, were it B's, is not approved by it.
            assert!(!settings.is_approved("b", &row.hash));
        }
        let mine = host.servers(Some(&places[0]), &settings).await;
        assert!(mine.pending.is_empty());
        assert_eq!(mine.servers.len(), expected[0].len());
        let theirs = host.servers(Some(&places[1]), &settings).await;
        assert!(theirs.servers.is_empty());
        assert_eq!(theirs.pending.len(), expected[1].len());
        drop(host);
    });
}

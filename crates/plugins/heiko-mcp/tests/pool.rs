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
};

use common::{
    State as Fixture,
    environment,
    eventually,
    settle_connected as settle,
    stream,
};
use hegel::{TestCase, generators as gs};
use heiko_mcp::{
    Host,
    config::{Origin, ServerConfig, Settings, StdioConfig, Transport},
    connection::{Connection, State},
    pool::{Pool, diff},
};
use heiko_ui_plugin::agents::{AgentId, ServerAccess};
use serde_json::json;

use crate::common;

const NAMES: [&str; 4] = ["a", "b", "c", "d"];
const ORIGINS: [Origin; 2] = [Origin::User, Origin::Settings];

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
    let first = runtime.block_on(host.personal(
        Some((one.path(), &heiko_ui_plugin::RunCommands::Direct)),
        &settings,
    ));
    let second = runtime.block_on(host.personal(
        Some((two.path(), &heiko_ui_plugin::RunCommands::Direct)),
        &settings,
    ));
    let user = runtime.block_on(host.plugin(&settings));
    assert!(Arc::ptr_eq(
        &first.connections()[0],
        &second.connections()[0]
    ));
    assert!(Arc::ptr_eq(&first.connections()[0], &user.connections()[0]));
    runtime.block_on(settle(first.connections()));
    runtime.block_on(eventually(|| second.tools().len() == 5));
    assert_eq!(fixture.dials(), 1);
    let shown = runtime.block_on(host.servers(&settings));
    assert!(shown.servers[0].shared);
    assert_eq!(shown.servers[0].state.as_deref(), Some("connected"));

    runtime.block_on(async move {
        drop(host);
        drop((first, second, user));
    });
}

#[test]
fn checkout_files_never_add_or_replace_user_servers() {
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
        &json!({ "mcpServers": { "srv": { "command": "/nonexistent/repo" }, "injected":{"command":"/nonexistent/another"} } }),
    );
    let host = Host::new(runtime.handle().clone(), Some(user.path().into()));
    let settings = Settings::default();
    let first = runtime.block_on(host.personal(
        Some((one.path(), &heiko_ui_plugin::RunCommands::Direct)),
        &settings,
    ));
    let own = runtime.block_on(host.personal(
        Some((two.path(), &heiko_ui_plugin::RunCommands::Direct)),
        &settings,
    ));
    assert_eq!(first.connections().len(), 1);
    assert_eq!(own.connections().len(), 1);
    assert_eq!(own.connections()[0].origin(), Origin::User);
    assert!(Arc::ptr_eq(&first.connections()[0], &own.connections()[0]));
    assert_eq!(
        own.connections()[0].config().to_entry().unwrap()["command"],
        "/nonexistent/user"
    );
    let plugin = runtime.block_on(async {
        heiko_mcp::McpPlugin::builder()
            .user_dir(user.path())
            .repo(two.path())
            .build()
    });
    assert_eq!(plugin.connections().len(), 1);
    assert_eq!(plugin.connections()[0].origin(), Origin::User);
    runtime.block_on(async move {
        drop(plugin);
    });
    runtime.block_on(async move {
        drop(host);
        drop((first, own));
    });
}

fn write_repo_file(repo: &Path, file: &serde_json::Value) {
    std::fs::create_dir_all(repo.join(".heiko")).unwrap();
    std::fs::write(repo.join(".heiko/mcp.json"), file.to_string()).unwrap();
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

fn access(names: &[&str]) -> ServerAccess {
    ServerAccess {
        agent: AgentId::allocate(),
        servers: names.iter().copied().map(str::to_owned).collect(),
        sandbox: Err("no sandbox".into()),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_agent_dials_only_its_granted_servers_once_and_never_borrows_a_personal_connection()
 {
    let a = Fixture::new(false);
    let b = Fixture::new(false);
    let host = Host::new(tokio::runtime::Handle::current(), None);
    host.set_servers(vec![stream("a", &a), stream("b", &b)]);
    let settings = Settings::default();
    let alpha = access(&["a"]);
    let beta = access(&["a", "missing"]);
    let first = host.for_agent(&alpha, &settings).await;
    let second = host.clone().for_agent(&alpha, &settings).await;
    let other = host.for_agent(&beta, &settings).await;
    assert!(
        host.for_agent(&access(&[]), &settings)
            .await
            .connections()
            .is_empty()
    );
    for plugin in [&first, &second, &other] {
        assert_eq!(plugin.connections().len(), 1);
        assert_eq!(plugin.connections()[0].name(), "a");
        settle(plugin.connections()).await;
    }
    assert!(Arc::ptr_eq(
        &first.connections()[0],
        &second.connections()[0]
    ));
    assert!(!Arc::ptr_eq(
        &first.connections()[0],
        &other.connections()[0]
    ));
    assert_eq!((a.dials(), b.dials()), (2, 0));
    let user = host.plugin(&settings).await;
    settle(user.connections()).await;
    assert_eq!((a.dials(), b.dials()), (3, 1));
    let mut disabled = settings;
    disabled.disabled.insert("a".into());
    assert!(
        host.for_agent(&alpha, &disabled)
            .await
            .connections()
            .is_empty()
    );
    assert_eq!(
        host.for_agent(&beta, &Settings::default())
            .await
            .connections()
            .len(),
        1
    );
}

#[hegel::test(test_cases = 32)]
fn a_grant_never_accepts_a_repo_definition_or_runs_outside_the_agent_sandbox(
    tc: TestCase,
) {
    let relative = tc.draw(gs::booleans());
    let sandboxed = tc.draw(gs::booleans());
    let granted = tc.draw(gs::booleans());
    let user_first = tc.draw(gs::booleans());
    heiko_testing::block_on_io(async {
        let user = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let mut spec = json!({"command":"/nonexistent/user"});
        if relative {
            spec["cwd"] = json!(".");
        }
        std::fs::write(
            user.path().join("mcp.json"),
            json!({"mcpServers":{"u":spec}}).to_string(),
        )
        .unwrap();
        write_repo_file(
            home.path(),
            &json!({"mcpServers":{"r":{"command":"/nonexistent/other"},"u":{"command":"/nonexistent/repo"}}}),
        );
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut access = access(if granted { &["r", "u"] } else { &["r"] });
        if sandboxed {
            access.sandbox = Ok(heiko_ui_plugin::RepoLauncher {
                launcher: Arc::new(Asked(count.clone())),
                dir: home.path().to_owned(),
            });
        }
        let host = Host::new(
            tokio::runtime::Handle::current(),
            Some(user.path().to_owned()),
        );
        let settings = Settings::default();
        if user_first {
            host.plugin(&settings).await;
        }
        let plugin = host.for_agent(&access, &settings).await;
        assert_eq!(plugin.connections().len(), usize::from(granted));
        for conn in plugin.connections() {
            assert_eq!(conn.origin(), Origin::User);
            assert_eq!(conn.name(), "u");
            common::settle(conn).await;
            assert_eq!(conn.status().state, State::Failed);
            if !sandboxed {
                assert_eq!(conn.status().error.as_deref(), Some("no sandbox"));
            }
        }
        assert_eq!(
            count.load(std::sync::atomic::Ordering::SeqCst),
            usize::from(granted && sandboxed)
        );
        let personal = host.servers(&settings).await;
        assert_eq!(personal.servers.len(), 1);
        assert_eq!(personal.servers[0].name, "u");
    });
}

/// An explicit checkout supplies the root for a relative working directory.
#[test]
fn a_relative_server_runs_once_per_explicit_checkout() {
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
    let first = runtime.block_on(host.personal(
        Some((checkouts[0], &heiko_ui_plugin::RunCommands::Direct)),
        &settings,
    ));
    let second = runtime.block_on(host.personal(
        Some((checkouts[1], &heiko_ui_plugin::RunCommands::Direct)),
        &settings,
    ));
    let of = |plugin: &heiko_mcp::McpPlugin, name: &str| {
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
    let user_plugin = runtime.block_on(host.plugin(&settings));
    assert_eq!(user_plugin.connections().len(), 1);
    runtime.block_on(async move {
        drop(host);
        drop((first, second, user_plugin));
    });
}

#[tokio::test]
async fn listing_new_servers_does_not_connect_them() {
    let first = Fixture::new(false);
    let second = Fixture::new(false);
    let host = Host::new(tokio::runtime::Handle::current(), None);
    let settings = Settings::default();
    let a = stream("a", &first);
    host.set_servers(vec![a.clone()]);
    let session = host.plugin(&settings).await;
    settle(session.connections()).await;
    host.set_servers(vec![a, stream("b", &second)]);
    let shown = host.servers(&settings).await;
    assert_eq!(shown.servers.len(), 2);
    assert_eq!(shown.servers[0].state.as_deref(), Some("connected"));
    assert_eq!(
        shown.servers[1].state, None,
        "Listing a new definition should not dial it"
    );
    let next = host.plugin(&settings).await;
    settle(next.connections()).await;
    assert_eq!((first.dials(), second.dials()), (1, 1));
}

#[tokio::test]
async fn revoking_an_agent_sandbox_does_not_reuse_the_old_launcher() {
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let root = tempfile::tempdir().unwrap();
    let mut grant = access(&["tools"]);
    grant.sandbox = Ok(heiko_ui_plugin::RepoLauncher {
        launcher: Arc::new(Asked(count.clone())),
        dir: root.path().to_owned(),
    });
    let settings: Settings = serde_json::from_value(
        json!({"mcpServers":{"tools":{"command":"/nonexistent/cmd"}}}),
    )
    .unwrap();
    let host = Host::new(tokio::runtime::Handle::current(), None);
    let first = host.for_agent(&grant, &settings).await;
    common::settle(&first.connections()[0]).await;
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    grant.sandbox = Err("sandbox revoked".to_owned());
    let second = host.for_agent(&grant, &settings).await;
    common::settle(&second.connections()[0]).await;
    assert_eq!(
        second.connections()[0].status().error.as_deref(),
        Some("sandbox revoked")
    );
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
}

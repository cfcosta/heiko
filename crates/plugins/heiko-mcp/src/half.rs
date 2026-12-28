//! heiko-mcp's host half (ADR 0030): the servers' connections, kept per
//! scope, and what the host asks of the plugin.
//!
//! ## On the host
//!
//! Connections outlive runs ([`McpPlugin`]). The user's servers (the
//! user's file, the settings, and the host's own) run once for every
//! project, in a shared [`Pool`]. What is a repository's runs in that
//! repository's own pool, one connection per repository: the servers
//! its `.heiko/mcp.json` names, and a user server whose `cwd` is
//! relative ([`ServerConfig::per_repo`]). The host keeps one plugin per
//! **scope** over the connections it uses: a repository of a project
//! ([`Place`]: a run's home, or the project's first for its page), or
//! the user's servers alone. A project's scope has the servers of the
//! files of all its repositories, each running in the repository whose
//! file names it. A scope is built the first time something needs it: a
//! run, or Connect on the page. Until then the page shows the servers
//! as configured, and a connection as another scope started it.
//!
//! Each time a scope is used (a run starts, the catalog is drawn, an
//! action runs) its servers are read again, from the user's file, the
//! plugin's settings and the files of the project's repositories. When
//! they differ from what its plugin was built from, the plugin is built
//! again over the pools, which keep every connection whose entry did
//! not change: only new and changed servers connect, and removed,
//! changed or disabled ones close once the runs going on that use them
//! end. Files are not watched: an edit by hand shows the next time the
//! scope is used.
//!
//! Every run gets a wrapper ([`RunServers`]) around its scope's plugin:
//! its `start` and tool source. When the host is dropped, every
//! connection is closed.
//!
//! ## Actions
//!
//! The page asks through [`Act`]. The host half reads the plugin's
//! settings, changes them ([`apply`]), and saves them, so an approval
//! or a new server holds for the next run. It refuses what the page
//! should not do: a name the user's file has, an entry that does not
//! parse, approving an entry other than the one the page showed.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use futures_util::future::join_all;
use heiko_agent::{
    plugin::{Plugin, PluginCtx, PluginError, PluginRun, RunPlan},
    tool::ToolSource,
};
use heiko_ui_plugin::{
    HostHalf,
    Link,
    PluginHost,
    PluginInfo,
    ProjectCtx,
    ProjectId,
    RepoCtx,
    RunCtx,
    ScopedHostCx,
    agents::{AgentId, ServerAccess},
};
use serde_json::Value;

use crate::{
    McpPlugin,
    NAME,
    auth::{Grant, GrantKey, SIGN_IN_TIMEOUT, TokenStore},
    config::{
        ConfigError,
        Off,
        Origin,
        PendingApproval,
        Read,
        ServerConfig,
        Settings,
        Sources,
        Transport,
        USER_FILE,
        valid_name,
    },
    connection::{Connection, Environment},
    pool::Pool,
    ui::*,
};

/// Where a set of servers is read and run for: a project (with 0 or more
/// repositories). The project's approvals and switches apply, the files
/// of all its repositories are read, and what runs per repository runs
/// in `home` when present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub project: ProjectId,
    /// The project's repositories, in its order: each one's name and
    /// checkout.
    pub repos: Vec<(String, PathBuf)>,
    /// The checkout of the repository the servers are for: a run's
    /// home, or the project's first for its page. `None` for a 0-repo
    /// project (ADR 0076).
    pub home: Option<PathBuf>,
}

impl Place {
    pub fn in_project(project: &ProjectCtx, home: &RepoCtx) -> Self {
        let mut repos: Vec<(String, PathBuf)> = project
            .repos
            .iter()
            .map(|r| (r.name.clone(), r.checkout.clone()))
            .collect();
        if !repos.iter().any(|(_, c)| *c == home.checkout) {
            repos.push((home.name.clone(), home.checkout.clone()));
        }
        Self {
            project: project.id.clone(),
            repos,
            home: Some(home.checkout.clone()),
        }
    }

    pub fn of_run(run: &RunCtx) -> Option<Self> {
        Some(Self::in_project(&run.project, run.checkout.as_ref()?))
    }

    pub fn of_project(project: &ProjectCtx) -> Self {
        match project.first() {
            Some(first) => Self::in_project(project, first),
            None => Self {
                project: project.id.clone(),
                repos: Vec::new(),
                home: None,
            },
        }
    }

    pub fn alone(project: impl Into<ProjectId>, checkout: &Path) -> Self {
        let name = checkout
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            project: project.into(),
            repos: vec![(name, checkout.to_owned())],
            home: Some(checkout.to_owned()),
        }
    }

    fn defining(
        &self,
        sources: &Sources,
        name: &str,
    ) -> Option<&(String, PathBuf)> {
        self.repos.get(*sources.defined_in.get(name)?)
    }
}

/// Where a set of servers is read: a repository of a project (the
/// user's, the settings' and the files of the project's repositories),
/// or the user's and the settings' alone.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    User,
    Repo {
        project: ProjectId,
        home: Option<PathBuf>,
    },
}

impl Scope {
    fn of(place: Option<&Place>) -> Self {
        place.map_or(Self::User, |place| Self::Repo {
            project: place.project.clone(),
            home: place.home.clone(),
        })
    }
}

/// What a scope's plugin was built from: when it changes, the plugin is
/// built again, over the connections of the servers that did not change.
type Print = (
    Vec<(Origin, ServerConfig)>,
    Vec<ConfigError>,
    Vec<PendingApproval>,
    // Where each repository server runs.
    Vec<(String, PathBuf)>,
);

fn print(loaded: &Loaded) -> Print {
    let sources = &loaded.sources;
    (
        sources.servers.clone(),
        sources.errors.clone(),
        sources.pending.clone(),
        sources
            .defined_in
            .keys()
            .filter_map(|name| {
                let place = loaded.place.as_ref()?;
                let (_, checkout) = place.defining(sources, name)?;
                Some((name.clone(), checkout.clone()))
            })
            .collect(),
    )
}

/// A scope's servers as read now, and the servers every project
/// shares.
struct Loaded {
    /// Where they were read for; none for the user's alone.
    place: Option<Place>,
    /// The scope's: the user's file, the settings, the host's and, in a
    /// project, the files of its repositories.
    sources: Sources,
    /// The user's file's, the settings' and the host's servers that do
    /// not run per repository, as the shared pool runs them.
    shared: Vec<(Origin, ServerConfig)>,
}

/// A scope's plugin.
struct Built {
    print: Print,
    plugin: McpPlugin,
}

/// The plugins built, and the connections no project shares.
#[derive(Default)]
struct Scopes {
    built: BTreeMap<Scope, Built>,
    /// By repository (its checkout): the servers its file names, and
    /// the user's that run per repository. Under no repository: the
    /// user's scope's own.
    pools: BTreeMap<Option<PathBuf>, Pool>,
    agents: BTreeMap<AgentId, Pool>,
}

/// How long the page waits after a connection changes before it asks
/// for a redraw, so a burst of changes makes one.
pub const REFRESH_COALESCE: std::time::Duration =
    std::time::Duration::from_millis(50);

/// The plugin on the host: one pool of connections shared by every
/// project for the user's servers, one pool per repository for the
/// rest, and one [`McpPlugin`] per scope over them, built when first
/// needed and shared by every run in it.
#[derive(Clone)]
pub struct Host {
    state: Arc<State>,
    refresh: Option<Refresh>,
}

/// One lifetime for personal connections and all private agent pools.
struct State {
    runtime: tokio::runtime::Handle,
    /// `~/.config/heiko`, whose `mcp.json` is the user's file.
    user_dir: Option<PathBuf>,
    /// Servers added after the files and the settings, as the settings'.
    servers: Mutex<Vec<ServerConfig>>,
    /// The user's servers, one connection each for every project.
    shared: Pool,
    settings_save: tokio::sync::Mutex<()>,
    scopes: Mutex<Scopes>,
    /// The sign-ins waiting for the browser, by grant: a new one for the
    /// same grant ends the old.
    signing_in: Mutex<BTreeMap<GrantKey, tokio::task::AbortHandle>>,
    /// The connections whose changes reach `refresh` already.
    watched: Mutex<Vec<std::sync::Weak<Connection>>>,
}

/// Asks the interface to draw the catalog again.
pub type Refresh = Arc<dyn Fn() + Send + Sync>;

impl Host {
    /// A host whose user file is in `user_dir`, connecting on `runtime`.
    pub fn new(
        runtime: tokio::runtime::Handle,
        user_dir: Option<PathBuf>,
    ) -> Self {
        let auth = user_dir.as_deref().map(TokenStore::in_dir);
        Self {
            state: Arc::new(State {
                runtime,
                user_dir,
                servers: Mutex::default(),
                shared: Pool::new(Environment::process(None).with_auth(auth)),
                scopes: Mutex::default(),
                settings_save: tokio::sync::Mutex::default(),
                signing_in: Mutex::default(),
                watched: Mutex::default(),
            }),
            refresh: None,
        }
    }

    /// The same host, asking the interface to draw the page again
    /// whenever a connection it started changes: its state, or what the
    /// server lists. Without it, the page shows a connection as it was
    /// when the page last asked, `connecting` for good after Connect.
    pub fn with_refresh(mut self, refresh: Refresh) -> Self {
        self.refresh = Some(refresh);
        self
    }

    /// Sends `connection`'s changes to the interface, once per
    /// connection. The task ends with the connection.
    fn watch(&self, connection: &Arc<Connection>) {
        let Some(refresh) = self.refresh.clone() else {
            return;
        };
        let mut watched = self.state.watched.lock().expect("not poisoned");
        watched.retain(|weak| weak.strong_count() > 0);
        if watched
            .iter()
            .any(|weak| std::ptr::eq(weak.as_ptr(), Arc::as_ptr(connection)))
        {
            return;
        }
        watched.push(Arc::downgrade(connection));
        drop(watched);
        let mut changes = connection.watch();
        self.state.runtime.spawn(async move {
            while changes.changed().await.is_ok() {
                // Changes come in bursts (connected, then the lists):
                // one redraw for each.
                tokio::time::sleep(REFRESH_COALESCE).await;
                changes.borrow_and_update();
                refresh();
            }
        });
    }

    /// `~/.config/heiko/mcp-auth.json`, where sign-ins are kept; none
    /// without a configuration directory.
    pub fn token_store(&self) -> Option<TokenStore> {
        self.state.user_dir.as_deref().map(TokenStore::in_dir)
    }

    /// Servers every scope gets after the files and the settings, as the
    /// settings', replacing the ones set before: an in-process server's,
    /// through [`Transport::Stream`], which no file can name.
    pub fn set_servers(&self, servers: Vec<ServerConfig>) {
        *self.state.servers.lock().expect("not poisoned") = servers;
    }

    async fn load(&self, place: Option<&Place>, settings: &Settings) -> Loaded {
        let user = match self.state.user_dir.as_deref() {
            Some(dir) => {
                read_file_async(&dir.join(USER_FILE), Origin::User).await
            }
            None => Read::default(),
        };
        let mut repos = Vec::new();
        for (_, checkout) in place.iter().flat_map(|p| &p.repos) {
            let path = checkout.join(crate::config::REPO_FILE);
            repos.push(read_file_async(&path, Origin::Repo).await);
        }
        self.build_loaded(place, settings, user, repos)
    }

    fn build_loaded(
        &self,
        place: Option<&Place>,
        settings: &Settings,
        user: Read,
        repos: Vec<Read>,
    ) -> Loaded {
        let added = self.state.servers.lock().expect("not poisoned").clone();
        let with_added = |mut sources: Sources, project: Option<&str>| {
            for server in &added {
                sources.add(server.clone());
            }
            sources.disable(settings, project);
            sources
        };
        let shared =
            with_added(Sources::from_reads(&user, settings, None, &[]), None);
        let sources = match place {
            None => shared.clone(),
            Some(place) => {
                let project = Some(place.project.as_str());
                with_added(
                    Sources::from_reads(&user, settings, project, &repos),
                    project,
                )
            }
        };
        Loaded {
            place: place.cloned(),
            shared: shared
                .servers
                .into_iter()
                .filter(|(_, server)| !server.per_repo())
                .collect(),
            sources,
        }
    }

    /// Snapshots the shared pool's connections once so callers inspecting
    /// multiple servers do not re-lock the shared pool per server.
    fn shared_snapshot(&self) -> HashMap<String, Arc<Connection>> {
        self.state
            .shared
            .connections()
            .into_iter()
            .map(|connection| (connection.name().to_owned(), connection))
            .collect()
    }

    /// Whether the scope's server runs in the shared pool: it is the
    /// user's, does not run per repository, and is the same as the
    /// shared pool's.
    fn shares_in(
        shared: &HashMap<String, Arc<Connection>>,
        origin: Origin,
        server: &ServerConfig,
    ) -> bool {
        origin != Origin::Repo
            && !server.per_repo()
            && shared.get(&server.name).is_some_and(|shared| {
                shared.origin() == origin && shared.config() == server
            })
    }

    /// The names the user's file gives servers, valid entries or not:
    /// the page refuses them for a server of its own.
    pub async fn user_names(&self) -> BTreeSet<String> {
        match self.state.user_dir.as_deref() {
            Some(dir) => user_file_names(dir).await,
            None => BTreeSet::new(),
        }
    }

    /// An agent uses only granted user servers. Repository files, the
    /// shared pool and personal launchers cannot enter this path.
    pub async fn for_agent(
        &self,
        access: &ServerAccess,
        settings: &Settings,
    ) -> McpPlugin {
        let servers = if access.servers.is_empty() {
            Vec::new()
        } else {
            self.load(None, settings)
                .await
                .sources
                .servers
                .into_iter()
                .filter(|(_, s)| s.enabled && access.servers.contains(&s.name))
                .collect()
        };
        let _runtime = self.state.runtime.enter();
        let connections = {
            let mut scopes = self.state.scopes.lock().expect("not poisoned");
            let pool = scopes.agents.entry(access.agent).or_insert_with(|| {
                let dir = access.sandbox.as_ref().ok().map(|s| s.dir.clone());
                let mut env =
                    Environment::process(dir).with_auth(self.token_store());
                env.stdio =
                    crate::connection::Stdio::Agent(access.sandbox.clone());
                Pool::new(env)
            });
            pool.update(servers);
            pool.connections()
        };
        for connection in &connections {
            self.watch(connection);
            connection.start();
        }
        McpPlugin::from_connections(connections, Vec::new())
    }

    /// The plugin of `place` (or of the user's servers alone), built
    /// now if it was not, or again if its servers changed since.
    pub async fn plugin(
        &self,
        place: Option<&Place>,
        settings: &Settings,
    ) -> McpPlugin {
        let loaded = self.load(place, settings).await;
        self.fresh(&loaded, true, None)
            .expect("built when asked to")
    }

    /// The pool `server` of `loaded` runs in, when it is not shared: the
    /// repository whose file names it, for a repository's; else the
    /// scope's home, or the user's scope's own.
    fn pool_of(
        loaded: &Loaded,
        origin: Origin,
        server: &ServerConfig,
    ) -> Option<PathBuf> {
        let place = loaded.place.as_ref()?;
        let defining = (origin == Origin::Repo)
            .then(|| place.defining(&loaded.sources, &server.name))
            .flatten();
        defining.map_or_else(
            || place.home.clone(),
            |(_, checkout)| Some(checkout.clone()),
        )
    }

    /// The connection `server` of `loaded` uses, where it exists: the
    /// shared one, or its repository's.
    fn connection_of(
        &self,
        scopes: &Scopes,
        shared: &HashMap<String, Arc<Connection>>,
        loaded: &Loaded,
        origin: Origin,
        server: &ServerConfig,
    ) -> Option<Arc<Connection>> {
        if Self::shares_in(shared, origin, server) {
            return shared.get(&server.name).cloned();
        }
        scopes
            .pools
            .get(&Self::pool_of(loaded, origin, server))?
            .get(&server.name)
    }

    /// The scope's plugin: built again when its servers changed, and
    /// built at all only when `build`. Building starts the connections
    /// it uses that never started; the others keep going as they were.
    /// `launcher`: what the stdio servers of the scope's home start
    /// through, from a run in it; its pool keeps the last one given.
    fn fresh(
        &self,
        loaded: &Loaded,
        build: bool,
        launcher: Option<&heiko_ui_plugin::RepoLauncher>,
    ) -> Option<McpPlugin> {
        // Connections start, and the ones let go close once their last
        // run lets go of them, on the host's runtime.
        let _runtime = self.state.runtime.enter();
        self.state.shared.update(loaded.shared.clone());
        let scope = Scope::of(loaded.place.as_ref());
        let print = print(loaded);
        let mut scopes = self.state.scopes.lock().expect("not poisoned");
        match scopes.built.get(&scope) {
            Some(built) if built.print == print => {
                return Some(built.plugin.clone());
            }
            None if !build => return None,
            _ => {}
        }
        let home = loaded.place.as_ref().and_then(|place| place.home.clone());
        // Every pool the project's scopes use, each with all it runs
        // whichever scope asks: a pool is one repository's, not one
        // scope's.
        let mut own: BTreeMap<Option<PathBuf>, Vec<(Origin, ServerConfig)>> =
            match &loaded.place {
                None => BTreeMap::from([(None, Vec::new())]),
                Some(place) => place
                    .repos
                    .iter()
                    .map(|(_, checkout)| (Some(checkout.clone()), Vec::new()))
                    .chain([(home.clone(), Vec::new())])
                    .collect(),
            };
        let shared_connections = self.shared_snapshot();
        for (origin, server) in &loaded.sources.servers {
            if *origin == Origin::Repo {
                own.entry(Self::pool_of(loaded, *origin, server))
                    .or_default()
                    .push((*origin, server.clone()));
                continue;
            }
            // The user's: in the pool of each repository that does not
            // take the shared connection. Alone, one that starts in
            // each repository starts in none.
            let shares = Self::shares_in(&shared_connections, *origin, server);
            for (dir, servers) in &mut own {
                if shares || (dir.is_none() && server.per_repo()) {
                    continue;
                }
                servers.push((*origin, server.clone()));
            }
        }
        for (dir, servers) in own {
            let pool = scopes.pools.entry(dir.clone()).or_insert_with(|| {
                Pool::new(
                    Environment::process(dir.clone())
                        .with_auth(self.token_store()),
                )
            });
            // Personal sessions can supply a launcher for their checkout.
            if let Some(launcher) = launcher.filter(|_| dir == home) {
                pool.environment().set_launcher(launcher.clone());
            }
            pool.update(servers);
        }
        let connections: Vec<Arc<Connection>> = loaded
            .sources
            .servers
            .iter()
            .filter_map(|(origin, server)| {
                self.connection_of(
                    &scopes,
                    &shared_connections,
                    loaded,
                    *origin,
                    server,
                )
            })
            .collect();
        let plugin = McpPlugin::from_connections(
            connections,
            loaded.sources.errors.clone(),
        );
        scopes.built.insert(
            scope,
            Built {
                print,
                plugin: plugin.clone(),
            },
        );
        drop(scopes);
        for connection in plugin.connections() {
            self.watch(connection);
            connection.start();
        }
        Some(plugin)
    }

    /// What the page shows of `place`'s servers (or of the user's
    /// alone): as configured, and as connected where they started, for
    /// this scope or, for a connection scopes share, for any.
    pub async fn servers(
        &self,
        place: Option<&Place>,
        settings: &Settings,
    ) -> Servers {
        let loaded = self.load(place, settings).await;
        let user_names = self.user_names().await;
        let grants = match self.state.user_dir.as_deref() {
            Some(dir) => {
                Some(TokenStore::in_dir(dir).grants().await.unwrap_or_default())
            }
            None => None,
        };
        self.build_servers(loaded, settings, user_names, grants.as_deref())
    }

    fn build_servers(
        &self,
        loaded: Loaded,
        settings: &Settings,
        user_names: BTreeSet<String>,
        grants: Option<&[Grant]>,
    ) -> Servers {
        let built = self.fresh(&loaded, false, None);
        let started = built.is_some();
        let sources = &loaded.sources;
        let shared_connections = self.shared_snapshot();
        let shared: BTreeSet<String> = sources
            .servers
            .iter()
            .filter(|(origin, server)| {
                Self::shares_in(&shared_connections, *origin, server)
            })
            .map(|(_, server)| server.name.clone())
            .collect();
        // Before the scope is built, the connections it would use that
        // started for another.
        let plugin = built.unwrap_or_else(|| {
            let scopes = self.state.scopes.lock().expect("not poisoned");
            McpPlugin::from_connections(
                sources
                    .servers
                    .iter()
                    .filter_map(|(origin, server)| {
                        self.connection_of(
                            &scopes,
                            &shared_connections,
                            &loaded,
                            *origin,
                            server,
                        )
                    })
                    .filter(|connection| connection.started())
                    .collect(),
                Vec::new(),
            )
        });
        servers_view(
            &loaded,
            &plugin,
            started,
            &shared,
            settings,
            user_names,
            grants,
            self.state.user_dir.as_deref(),
        )
    }
}

impl State {
    /// Every connection across all personal and agent pools.
    fn all_connections(&self, scopes: &Scopes) -> Vec<Arc<Connection>> {
        let mut conns = self.shared.connections();
        for pool in scopes.pools.values().chain(scopes.agents.values()) {
            conns.extend(pool.connections());
        }
        conns
    }
}

impl Host {
    /// Every connection signing in with `key`, in every pool.
    fn signed_with(&self, key: &GrantKey) -> Vec<Arc<Connection>> {
        let scopes = self.state.scopes.lock().expect("not poisoned");
        self.state
            .all_connections(&scopes)
            .into_iter()
            .filter(|c| c.oauth().is_some_and(|(_, k)| k == *key))
            .collect()
    }

    /// The connection of `server` in `place`'s scope (or the user's
    /// alone), its scope built if it was not.
    async fn connection_async(
        &self,
        place: Option<&Place>,
        settings: &Settings,
        server: &str,
    ) -> Result<Arc<Connection>, String> {
        self.plugin(place, settings)
            .await
            .connections()
            .iter()
            .find(|c| c.name() == server && c.config().enabled)
            .cloned()
            .ok_or_else(|| format!("No server `{server}` is on here."))
    }

    /// Starts signing in to `server` in `place`'s scope: finds its
    /// authorization server, registers a client if it must, and returns
    /// the URL to open. The browser has [`SIGN_IN_TIMEOUT`] to come
    /// back; then the grant is saved, every connection that uses it
    /// connects again, and `done` hears how it went. A sign-in already
    /// waiting for the same grant is dropped.
    pub async fn sign_in(
        &self,
        place: Option<&Place>,
        settings: &Settings,
        server: &str,
        done: impl FnOnce(Result<Grant, String>) + Send + 'static,
    ) -> Result<String, String> {
        let connection = self.connection_async(place, settings, server).await?;
        let (store, request) = connection.sign_in_request()?;
        let key = request.key();
        let sign_in = tokio::time::timeout(
            SIGN_IN_WAIT,
            crate::auth::begin(&store, request),
        )
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "the authorization server gave no answer in {} s",
                SIGN_IN_WAIT.as_secs()
            ))
        })?;
        let url = sign_in.url().to_owned();
        let mut connections = self.signed_with(&key);
        if !connections.iter().any(|c| Arc::ptr_eq(c, &connection)) {
            connections.push(connection);
        }
        let task = self.state.runtime.spawn(async move {
            let finished =
                tokio::time::timeout(SIGN_IN_TIMEOUT, sign_in.finish())
                    .await
                    .unwrap_or_else(|_| {
                        Err(format!(
                            "the browser did not come back in {} minutes",
                            SIGN_IN_TIMEOUT.as_secs() / 60
                        ))
                    });
            if finished.is_ok() {
                for connection in &connections {
                    connection.restart();
                }
            }
            done(finished);
        });
        if let Some(old) = self
            .state
            .signing_in
            .lock()
            .expect("not poisoned")
            .insert(key, task.abort_handle())
        {
            old.abort();
        }
        Ok(url)
    }

    /// Signs out of `server` in `place`'s scope: forgets the grant's
    /// tokens, keeping its client, and connects every connection that
    /// used it again. Whether it was signed in.
    pub async fn sign_out(
        &self,
        place: Option<&Place>,
        settings: &Settings,
        server: &str,
    ) -> Result<bool, String> {
        let connection = self.connection_async(place, settings, server).await?;
        let (store, key) = connection
            .oauth()
            .ok_or_else(|| format!("`{server}` has no sign-in."))?;
        let was = store.sign_out(&key).await.map_err(|error| {
            format!("cannot save {}: {error}", store.path().display())
        })?;
        let _runtime = self.state.runtime.enter();
        for connection in self.signed_with(&key) {
            connection.restart();
        }
        Ok(was)
    }
}

/// How long the host waits for discovery and registration, at most.
pub const SIGN_IN_WAIT: std::time::Duration =
    std::time::Duration::from_secs(60);

impl Drop for State {
    /// Closes every connection, runs going on included: the host is
    /// going away.
    fn drop(&mut self) {
        for handle in std::mem::take(
            &mut *self.signing_in.lock().unwrap_or_else(|e| e.into_inner()),
        )
        .into_values()
        {
            handle.abort();
        }
        let scopes = std::mem::take(
            &mut *self.scopes.lock().unwrap_or_else(|e| e.into_inner()),
        );
        let mut connections = self.all_connections(&scopes);
        for built in scopes.built.values() {
            connections.extend(built.plugin.connections().iter().cloned());
        }
        let _runtime = self.runtime.enter();
        self.runtime.spawn(async move {
            join_all(connections.iter().map(|c| c.shutdown())).await;
        });
        drop(scopes);
    }
}

async fn read_file_async(path: &Path, origin: Origin) -> Read {
    Read::from_result(path, origin, tokio::fs::read_to_string(path).await)
}

/// The names in `<dir>/mcp.json`'s `mcpServers`, whether their entries
/// are valid or not.
pub async fn user_file_names(dir: &Path) -> BTreeSet<String> {
    tokio::fs::read_to_string(dir.join(USER_FILE))
        .await
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| {
            v.get("mcpServers")?
                .as_object()
                .map(|m| m.keys().cloned().collect())
        })
        .unwrap_or_default()
}

/// The sign-in of `config` as the page shows it, when OAuth applies.
fn auth_row(
    grants: Option<&[Grant]>,
    config: &ServerConfig,
    connection: Option<&Arc<Connection>>,
) -> Option<AuthRow> {
    let Transport::Http(http) = &config.transport else {
        return None;
    };
    let grants = grants.filter(|_| http.uses_oauth())?;
    let key = GrantKey {
        url: http.url.clone(),
        client: http.oauth().and_then(|o| o.client_id.clone()),
    };
    let grant = grants
        .iter()
        .find(|g| g.key() == key && g.is_signed_in())
        .cloned()
        .unwrap_or_default();
    Some(AuthRow {
        signed_in: grant.is_signed_in(),
        expires_at: grant.expires_at(),
        refreshes: grant.can_refresh(),
        account: grant.account,
        scopes: grant.scopes,
        issuer: grant.issuer,
        wants_scope: connection
            .and_then(|c| c.auth_need())
            .and_then(|need| need.scope),
    })
}

fn names_suffix(label: &str, pairs: &[(String, String)]) -> String {
    if pairs.is_empty() {
        return String::new();
    }
    let names: Vec<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
    format!(" ({label} {})", names.join(", "))
}

/// How heiko reaches a server, in a line: the command and its arguments,
/// or the URL. Headers and variables show by name only.
pub fn transport(server: &ServerConfig) -> String {
    match &server.transport {
        Transport::Stdio(s) => {
            let line = std::iter::once(s.command.as_str())
                .chain(s.args.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" ");
            format!("{line}{}", names_suffix("env", &s.env))
        }
        Transport::Http(h) => {
            format!("{}{}", h.url, names_suffix("headers", h.headers()))
        }
        Transport::Stream(_) => "in-process".to_owned(),
    }
}

#[allow(clippy::too_many_arguments)]
fn servers_view(
    loaded: &Loaded,
    plugin: &McpPlugin,
    started: bool,
    shared: &BTreeSet<String>,
    settings: &Settings,
    user_names: BTreeSet<String>,
    grants: Option<&[Grant]>,
    user_dir: Option<&Path>,
) -> Servers {
    let sources = &loaded.sources;
    let place = loaded.place.as_ref();
    let defining = |name: &str| {
        place
            .and_then(|p| p.defining(sources, name))
            .map(|(repo, _)| repo.clone())
    };
    let tools = plugin.tools();
    let prompts = plugin.prompts();
    let conns = plugin.connections();
    let servers = sources
        .servers
        .iter()
        .map(|(origin, config)| {
            let conn = conns
                .iter()
                .find(|c| c.name() == config.name && c.started());
            let status = conn.map(|c| c.status());
            let state = if !config.enabled {
                Some("disabled".to_owned())
            } else {
                status.as_ref().map(|s| s.state.to_string())
            };
            ServerRow {
                name: config.name.clone(),
                defined: Defined::of(*origin),
                transport: transport(config),
                exposure: config.exposure.to_string(),
                enabled: config.enabled,
                description: config.description.clone(),
                state,
                shared: shared.contains(&config.name),
                repo: (*origin == Origin::Repo)
                    .then(|| defining(&config.name))
                    .flatten(),
                off: sources.off.get(&config.name).copied(),
                error: status.and_then(|s| s.error),
                tools: conn
                    .map(|c| c.tools())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|info| ToolRow {
                        name: tools
                            .iter()
                            .find(|t| {
                                t.server() == config.name
                                    && t.info().name == info.name
                            })
                            .map(|t| {
                                heiko_agent::tool::AgentTool::name(&**t)
                                    .to_owned()
                            }),
                        exposure: config.exposure_of(&info.name).to_string(),
                        description: info.description,
                        annotations: info.annotations,
                        tool: info.name,
                    })
                    .collect(),
                resources: conn.map(|c| c.resources()).unwrap_or_default(),
                templates: conn.map(|c| c.templates()).unwrap_or_default(),
                prompts: prompts
                    .iter()
                    .filter(|p| p.connection.name() == config.name)
                    .map(|p| PromptRow {
                        command: p.command.clone(),
                        name: p.info.name.clone(),
                        title: p.info.title.clone(),
                        description: p.info.description.clone(),
                        arguments: p.info.arguments.clone(),
                    })
                    .collect(),
                entry: (*origin == Origin::Settings)
                    .then(|| settings.servers.get(&config.name).cloned())
                    .flatten(),
                auth: auth_row(grants, config, conn),
            }
        })
        .collect();
    Servers {
        started,
        servers,
        pending: sources
            .pending
            .iter()
            .map(|p| PendingRow {
                name: p.server.name.clone(),
                repo: defining(&p.server.name).unwrap_or_default(),
                transport: transport(&p.server),
                entry: p.server.to_entry().unwrap_or(Value::Null),
                hash: p.hash.clone(),
                later: p.later,
            })
            .collect(),
        errors: sources.errors.iter().map(ToString::to_string).collect(),
        user_names,
        user_file: user_dir.map(|d| d.join(USER_FILE).display().to_string()),
        repo_files: place
            .iter()
            .flat_map(|p| &p.repos)
            .map(|(_, c)| {
                c.join(crate::config::REPO_FILE).display().to_string()
            })
            .collect(),
    }
}

/// How long the host waits for a prompt, at most.
pub const PROMPT_WAIT: std::time::Duration =
    std::time::Duration::from_secs(120);

impl Host {
    /// Gets the prompt whose command is `command` in `place`'s scope.
    pub async fn prompt(
        &self,
        place: Option<&Place>,
        settings: &Settings,
        command: &str,
        arguments: &str,
    ) -> Result<String, String> {
        let plugin = self.plugin(place, settings).await;
        let cancel = tokio_util::sync::CancellationToken::new();
        tokio::time::timeout(
            PROMPT_WAIT,
            plugin.get_prompt(command, arguments, &cancel),
        )
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "/{command} gave no answer in {} s",
                PROMPT_WAIT.as_secs()
            ))
        })
    }
}

/// The settings after `act`, or why it is refused.
pub fn apply(
    settings: &Settings,
    user_names: &BTreeSet<String>,
    pending: &[PendingApproval],
    act: &Act,
) -> Result<Settings, String> {
    let mut next = settings.clone();
    let settings_entry = |name: &str| {
        settings
            .servers
            .get(name)
            .ok_or_else(|| format!("No server `{name}` was added here."))
    };
    let find_pending = |server: &str| {
        pending
            .iter()
            .find(|p| p.server.name == server)
            .ok_or_else(|| format!("`{server}` is not waiting for approval."))
    };
    match act {
        Act::Approve {
            project,
            server,
            hash,
        } => {
            if find_pending(server)?.hash != *hash {
                return Err(format!(
                    "The entry for `{server}` changed since the page showed \
                     it. Look at it again before approving."
                ));
            }
            next.approve(project, hash);
        }
        Act::Later {
            project,
            server,
            hash,
        } => {
            if find_pending(server)?.hash == *hash {
                next.leave_for_later(project, hash);
            }
        }
        Act::Add { name, entry } => {
            if user_names.contains(name) {
                return Err(format!(
                    "Your file mcp.json has a server named `{name}`: edit it \
                     there, or pick another name."
                ));
            }
            if settings.servers.contains_key(name) {
                return Err(format!(
                    "A server named `{name}` was added already: edit it."
                ));
            }
            let entry = server_entry(name, entry)?;
            let ns = crate::names::namespace(name);
            if let Some(other) = user_names
                .iter()
                .chain(settings.servers.keys())
                .find(|other| crate::names::namespace(other) == ns)
            {
                return Err(format!(
                    "`{name}` clashes with `{other}`: names that differ only \
                     in `-` and `_` share a namespace."
                ));
            }
            next.servers.insert(name.clone(), entry);
        }
        Act::Edit { name, entry } => {
            settings_entry(name)?;
            next.servers
                .insert(name.clone(), server_entry(name, entry)?);
        }
        Act::Remove { name, expected } => {
            if &crate::config::entry_hash(settings_entry(name)?) != expected {
                return Err(format!(
                    "The entry for `{name}` changed. Review it before removing it."
                ));
            }
            next.servers.remove(name);
        }
        Act::Enable {
            project,
            name,
            enabled,
        } => {
            if !valid_name(name) {
                return Err(format!("`{name}` is not a server name."));
            }
            next.disabled.set(project.as_deref(), name, !enabled);
        }
        Act::Reconnect { .. }
        | Act::Prompt { .. }
        | Act::SignIn { .. }
        | Act::SignOut { .. } => {}
    }
    Ok(next)
}

/// Whether the page may turn `name` on or off in `sources`, a
/// project's (`in_project`) or the user's alone: it must be one of
/// them, and turning it on must turn it on. One its entry turns off is
/// turned on there; one turned off for every project, on the page of
/// the user's servers.
fn enabling(
    sources: &Sources,
    in_project: bool,
    name: &str,
    enabled: bool,
) -> Result<(), String> {
    if !sources
        .servers
        .iter()
        .any(|(_, server)| server.name == name)
    {
        return Err(format!("No server `{name}` here."));
    }
    match sources.off.get(name) {
        Some(Off::Entry) if enabled => Err(format!(
            "`{name}` says `\"enabled\": false` in its entry: turn it on there."
        )),
        Some(Off::Everywhere) if enabled && in_project => Err(format!(
            "`{name}` is turned off for every project: turn it on in your \
             servers."
        )),
        _ => Ok(()),
    }
}

/// Where the servers of the project with the id `project` are, for its
/// page: none for the user's alone.
fn place(
    cx: &ScopedHostCx,
    project: Option<&str>,
) -> anyhow::Result<Option<Place>> {
    let Some(id) = project else {
        return Ok(None);
    };
    let project = cx
        .project(id)
        .ok_or_else(|| anyhow::anyhow!("No project {id}"))?;
    Ok(Some(Place::of_project(project)))
}

/// A run's servers: its scope's plugin, shared with every run in it.
/// Dropped on the host's runtime, so the plugin's connections close
/// there once its last run ends after it was replaced.
pub struct RunServers {
    plugin: Option<McpPlugin>,
    runtime: tokio::runtime::Handle,
}

impl Drop for RunServers {
    fn drop(&mut self) {
        let _runtime = self.runtime.enter();
        self.plugin.take();
    }
}

#[async_trait]
impl Plugin for RunServers {
    fn name(&self) -> &str {
        NAME
    }

    fn tool_source(&self) -> Option<Arc<dyn ToolSource>> {
        self.plugin.as_ref()?.tool_source()
    }

    async fn start(
        &self,
        plan: &mut RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        match &self.plugin {
            Some(plugin) => plugin.start(plan, ctx).await,
            None => Ok(Box::new(())),
        }
    }
}

impl PluginHost for Host {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        let refresher = cx.refresher();
        let host =
            Host::new(cx.runtime.clone(), cx.config_dir().map(Path::to_owned))
                .with_refresh(refresher);
        let outside = Arc::new(Outside {
            host: host.clone(),
            saved: cx.services.get::<heiko_ui_plugin::SavedSettings>().cloned(),
        });
        if let Some(tools) = cx.outside_tools() {
            tools.offer(outside.clone());
        }
        if let Some(resources) = cx.outside_resources() {
            resources.offer(outside);
        }
        Ok(host)
    }
}

/// Background polls, watches and sessions share only the connections
/// their owner has explicitly been granted.
struct Outside {
    host: Host,
    /// The plugins' saved settings, not a [`ScopedHostCx`]: what it offers is
    /// among the host's services, which a `ScopedHostCx` carries, so one here
    /// would keep itself, and the host's store, alive past the host.
    saved: Option<heiko_ui_plugin::SavedSettings>,
}

impl Outside {
    fn settings(&self) -> Settings {
        self.saved
            .as_ref()
            .and_then(|s| s.read(NAME, None))
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    async fn connection(
        &self,
        access: &ServerAccess,
        server: &str,
    ) -> Option<Arc<Connection>> {
        let settings = self.settings();
        self.host
            .for_agent(access, &settings)
            .await
            .connections()
            .iter()
            .find(|c| c.name() == server)
            .cloned()
    }
}

impl heiko_ui_plugin::ToolSource for Outside {
    fn call<'a>(
        &'a self,
        access: &'a ServerAccess,
        name: &'a str,
        args: Value,
    ) -> Option<heiko_ui_plugin::registry::HostFuture<'a, Result<Value, String>>>
    {
        if !name.starts_with("mcp__") {
            return None;
        }
        Some(Box::pin(async move {
            let settings = self.settings();
            let plugin = self.host.for_agent(access, &settings).await;
            let cancel = tokio_util::sync::CancellationToken::new();
            let settling = join_all(
                plugin.connections().iter().map(|c| c.settled(&cancel)),
            );
            let _ = tokio::time::timeout(crate::STARTUP_WAIT, settling).await;
            let tool = plugin.tool(name).ok_or_else(|| {
                format!("no MCP server offers `{name}` to this agent")
            })?;
            tool.call_outside(args, &cancel).await
        }))
    }
}

impl heiko_ui_plugin::ResourceSource for Outside {
    fn read<'a>(
        &'a self,
        access: &'a ServerAccess,
        server: &'a str,
        uri: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Option<Result<Value, String>>>
    {
        Box::pin(async move {
            let connection = self.connection(access, server).await?;
            let cancel = tokio_util::sync::CancellationToken::new();
            Some(connection.read_resource(uri, &cancel).await)
        })
    }

    fn watch<'a>(
        &'a self,
        access: &'a ServerAccess,
        server: &'a str,
        uri: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<
        'a,
        Option<
            Result<heiko_ui_plugin::ResourceWatch, heiko_ui_plugin::WatchError>,
        >,
    > {
        Box::pin(async move {
            let connection = self.connection(access, server).await?;
            let cancel = tokio_util::sync::CancellationToken::new();
            Some(connection.watch_resource(uri, &cancel).await)
        })
    }

    /// When the connection changes: its state, or what it offers. One
    /// dropped meanwhile never changes again.
    fn changed<'a>(
        &'a self,
        access: &'a ServerAccess,
        server: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, bool> {
        Box::pin(async move {
            let Some(connection) = self.connection(access, server).await else {
                return false;
            };
            let mut changes = connection.watch();
            if changes.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
            true
        })
    }
}

/// heiko-mcp on the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct McpHost;

impl HostHalf for McpHost {
    type Plugin = McpUi;
    type Host = Host;

    async fn agent_plugins(
        &self,
        host: &Host,
        run: &RunCtx,
        settings: &Settings,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        if run.is_external_agent() {
            return Ok(Vec::new());
        }
        let plugin = if let Some(access) = run.services.get::<ServerAccess>() {
            let plugin = host.for_agent(access, settings).await;
            if plugin.connections().is_empty() {
                return Ok(Vec::new());
            }
            Some(plugin)
        } else {
            let Some(place) = Place::of_run(run) else {
                return Ok(Vec::new());
            };
            let loaded = host.load(Some(&place), settings).await;
            if !loaded.sources.servers.iter().any(|(_, s)| s.enabled) {
                return Ok(Vec::new());
            }
            host.fresh(
                &loaded,
                true,
                match run.services.get::<heiko_ui_plugin::RunCommands>() {
                    Some(heiko_ui_plugin::RunCommands::Through(launcher)) => {
                        Some(launcher)
                    }
                    _ => None,
                },
            )
        };
        Ok(vec![Box::new(RunServers {
            plugin,
            runtime: host.state.runtime.clone(),
        })])
    }

    async fn catalog(
        &self,
        host: &Host,
        cx: &ScopedHostCx,
        settings: &Settings,
    ) -> PluginInfo {
        let (mut names, mut connected, mut sign_in) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        let (mut started, mut pending) = (false, 0);
        let places = std::iter::once(None)
            .chain(cx.projects.iter().map(|p| Some(Place::of_project(p))));
        for place in places {
            let servers = host.servers(place.as_ref(), settings).await;
            started |= servers.started;
            pending += servers.pending.len();
            for s in &servers.servers {
                names.insert(s.name.clone());
                if s.state.as_deref() == Some("connected") {
                    connected.insert(s.name.clone());
                } else if s.state.as_deref() == Some(NEEDS_AUTH) {
                    sign_in.insert(s.name.clone());
                }
            }
        }
        let description = if names.is_empty() && pending == 0 {
            "Connects to external MCP servers and exposes their tools, \
             prompts, and resources to agents."
                .to_owned()
        } else {
            format!(
                "Connects to external MCP servers — {}.",
                summary_with_sign_in(
                    names.len(),
                    started.then_some(connected.len()),
                    sign_in.len(),
                    pending,
                )
            )
        };
        PluginInfo {
            description,
            page: Some(Link::page("servers").param("project", "")),
            ..Default::default()
        }
    }

    async fn data(&self, host: &Host, cx: &ScopedHostCx) -> Servers {
        host.servers(None, &cx.settings(NAME)).await
    }

    async fn project_data(
        &self,
        host: &Host,
        project: &ProjectCtx,
        cx: &ScopedHostCx,
    ) -> Servers {
        let place = Place::of_project(project);
        host.servers(Some(&place), &cx.settings(NAME)).await
    }

    async fn act(
        &self,
        host: &Host,
        action: Value,
        cx: &ScopedHostCx,
    ) -> anyhow::Result<Option<Value>> {
        let act: Act = serde_json::from_value(action)?;
        let settings: Settings = cx.settings(NAME);
        match &act {
            Act::Prompt {
                project,
                command,
                arguments,
            } => {
                let place = place(cx, project.as_deref())?;
                let reply = match host
                    .prompt(place.as_ref(), &settings, command, arguments)
                    .await
                {
                    Ok(text) => Reply::Prompt { text },
                    Err(error) => Reply::PromptFailed {
                        error,
                        command: format!("/{command} {arguments}")
                            .trim_end()
                            .to_owned(),
                    },
                };
                return Ok(Some(serde_json::to_value(reply)?));
            }
            Act::SignIn { project, server } => {
                let place = place(cx, project.as_deref())?;
                let (done_cx, name) = (cx.clone(), server.clone());
                let url = host
                    .sign_in(place.as_ref(), &settings, server, move |done| {
                        if let Err(error) = done {
                            done_cx.alert(
                                format!("Signing in to {name} did not finish"),
                                error,
                            );
                        }
                        done_cx.refresh();
                    })
                    .await
                    .map_err(anyhow::Error::msg)?;
                cx.refresh();
                let reply = Reply::SignIn {
                    server: server.clone(),
                    url,
                };
                return Ok(Some(serde_json::to_value(reply)?));
            }
            Act::SignOut { project, server } => {
                let place = place(cx, project.as_deref())?;
                host.sign_out(place.as_ref(), &settings, server)
                    .await
                    .map_err(anyhow::Error::msg)?;
            }
            Act::Reconnect { project, server } => {
                let place = place(cx, project.as_deref())?;
                let plugin = host.plugin(place.as_ref(), &settings).await;
                let _runtime = host.state.runtime.enter();
                match server {
                    Some(server) => plugin.reconnect(server),
                    None => {
                        for c in plugin.connections() {
                            plugin.reconnect(c.name());
                        }
                    }
                }
            }
            act => {
                let _save = host.state.settings_save.lock().await;
                let settings: Settings = cx.settings(NAME);
                let place = match act {
                    Act::Approve { project, .. }
                    | Act::Later { project, .. }
                    | Act::Enable {
                        project: Some(project),
                        ..
                    } => place(cx, Some(project))?,
                    _ => None,
                };
                let sources =
                    host.load(place.as_ref(), &settings).await.sources;
                if let Act::Enable { name, enabled, .. } = act {
                    enabling(&sources, place.is_some(), name, *enabled)
                        .map_err(anyhow::Error::msg)?;
                }
                let user_names = host.user_names().await;
                let next = apply(&settings, &user_names, &sources.pending, act)
                    .map_err(anyhow::Error::msg)?;
                cx.save_settings(&next).await?;
            }
        }
        cx.refresh();
        Ok(None)
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use super::*;

    /// `Host::prompt` must complete on a single-threaded Tokio runtime
    /// without blocking the worker thread (regression pin for the old
    /// `std::sync::mpsc::Receiver::recv` deadlock).
    #[tokio::test]
    async fn prompt_does_not_deadlock_on_current_thread_runtime() {
        let host = Host::new(tokio::runtime::Handle::current(), None);
        let settings = Settings::default();
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            host.prompt(None, &settings, "missing", ""),
        )
        .await
        .expect("prompt must not deadlock on current_thread runtime");
        let err = outcome.expect_err("missing prompt must fail");
        assert!(
            err.contains("missing") || err.contains("no prompt"),
            "unexpected error: {err}"
        );
    }
}

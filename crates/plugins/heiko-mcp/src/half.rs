//! MCP connections outlive a turn. Heiko's configuration supplies all
//! definitions. Personal sessions share servers with an absolute working
//! directory. A relative directory requires one explicitly opened checkout.
//! Agents draw from a separate pool with their own grants and launcher.

use std::{
    collections::{BTreeMap, BTreeSet},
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
        Read,
        ServerConfig,
        Settings,
        Sources,
        Transport,
        USER_FILE,
        valid_name,
    },
    connection::{Connection, Environment, Stdio},
    pool::Pool,
    ui::*,
};

#[derive(Default)]
struct Pools {
    shared: Option<Pool>,
    checkouts: BTreeMap<PathBuf, Pool>,
    agents: BTreeMap<AgentId, Pool>,
}

impl Pools {
    fn all(&self) -> impl Iterator<Item = &Pool> {
        self.shared
            .iter()
            .chain(self.checkouts.values())
            .chain(self.agents.values())
    }

    fn connections(&self) -> Vec<Arc<Connection>> {
        self.all().flat_map(Pool::connections).collect()
    }
}

/// How long the page waits after a connection changes before it asks
/// for a redraw, so a burst of changes makes one.
pub const REFRESH_COALESCE: std::time::Duration =
    std::time::Duration::from_millis(50);

/// Host settings and connections, shared across sessions.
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
    settings_save: tokio::sync::Mutex<()>,
    pools: Mutex<Pools>,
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
        Self {
            state: Arc::new(State {
                runtime,
                user_dir,
                servers: Mutex::default(),
                pools: Mutex::default(),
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

    async fn load(&self, settings: &Settings) -> Sources {
        let user = match self.state.user_dir.as_deref() {
            Some(dir) => {
                read_file_async(&dir.join(USER_FILE), Origin::User).await
            }
            None => Read::default(),
        };
        Sources::resolve(
            user,
            settings,
            &self.state.servers.lock().expect("not poisoned"),
        )
    }

    /// The names the user's file gives servers, valid entries or not:
    /// the page refuses them for a server of its own.
    pub async fn user_names(&self) -> BTreeSet<String> {
        match self.state.user_dir.as_deref() {
            Some(dir) => user_file_names(dir).await,
            None => BTreeSet::new(),
        }
    }

    /// Every agent on the team uses all enabled user MCP servers. Repository
    /// files, the shared personal pool, and personal launchers never enter this
    /// path.
    pub async fn for_agent(
        &self,
        access: &ServerAccess,
        settings: &Settings,
    ) -> McpPlugin {
        let servers = self
            .load(settings)
            .await
            .servers
            .into_iter()
            .filter(|(_, s)| s.enabled)
            .collect();
        let _runtime = self.state.runtime.enter();
        let connections = {
            let mut pools = self.state.pools.lock().expect("not poisoned");
            let (dir, grant) = match &access.sandbox {
                Ok(launcher) => (
                    Some(launcher.dir.clone()),
                    Stdio::Through(launcher.clone()),
                ),
                Err(reason) => (None, Stdio::Disabled(reason.clone())),
            };
            let pool = self.pool(&mut pools.agents, access.agent, dir, grant);
            pool.update(servers);
            pool.connections()
        };
        self.start(connections, Vec::new())
    }

    fn start(
        &self,
        connections: Vec<Arc<Connection>>,
        errors: Vec<ConfigError>,
    ) -> McpPlugin {
        let _runtime = self.state.runtime.enter();
        for connection in &connections {
            self.watch(connection);
            connection.start();
        }
        McpPlugin::from_connections(connections, errors)
    }

    /// Connect to the user's shared servers, with no working directory.
    pub async fn plugin(&self, settings: &Settings) -> McpPlugin {
        self.personal(None, settings).await
    }

    /// An explicit checkout enables relative working directories. Never
    /// pick one from the catalog when looking up a server.
    pub async fn personal(
        &self,
        checkout: Option<(&Path, &heiko_ui_plugin::RunCommands)>,
        settings: &Settings,
    ) -> McpPlugin {
        let sources = self.load(settings).await;
        let (local, shared) = sources
            .servers
            .into_iter()
            .filter(|(_, s)| s.enabled)
            .partition::<Vec<_>, _>(|(_, s)| s.per_repo());
        let _runtime = self.state.runtime.enter();
        let mut pools = self.state.pools.lock().expect("not poisoned");
        let pool = pools.shared.get_or_insert_with(|| self.shared_pool());
        pool.update(shared);
        let mut connections = pool.connections();
        if let Some((path, commands)) = checkout {
            let grant = match commands {
                heiko_ui_plugin::RunCommands::Direct => Stdio::Direct,
                heiko_ui_plugin::RunCommands::Through(launcher) => {
                    Stdio::Through(launcher.clone())
                }
            };
            let pool = self.pool(
                &mut pools.checkouts,
                path.to_owned(),
                Some(path.to_owned()),
                grant,
            );
            pool.update(local);
            connections.extend(pool.connections());
        }
        drop(pools);
        self.start(connections, sources.errors)
    }

    /// A key locates a pool. Only an equivalent grant can reuse it.
    fn pool<'a, K: Ord>(
        &self,
        pools: &'a mut BTreeMap<K, Pool>,
        key: K,
        dir: Option<PathBuf>,
        grant: Stdio,
    ) -> &'a Pool {
        if pools
            .get(&key)
            .is_some_and(|pool| !pool.environment().stdio.same_as(&grant))
        {
            pools.remove(&key);
        }
        pools.entry(key).or_insert_with(|| {
            let mut env =
                Environment::process(dir).with_auth(self.token_store());
            env.stdio = grant;
            Pool::new(env)
        })
    }

    fn shared_pool(&self) -> Pool {
        Pool::new(Environment::process(None).with_auth(self.token_store()))
    }

    /// Opening settings never starts a server or chooses a checkout.
    pub async fn servers(&self, settings: &Settings) -> Servers {
        let sources = self.load(settings).await;
        let user_names = self.user_names().await;
        let grants = match self.state.user_dir.as_deref() {
            Some(dir) => {
                Some(TokenStore::in_dir(dir).grants().await.unwrap_or_default())
            }
            None => None,
        };
        let connections: Vec<_> = self
            .state
            .pools
            .lock()
            .expect("not poisoned")
            .shared
            .as_ref()
            .into_iter()
            .flat_map(Pool::connections)
            .filter(|c| sources.includes(c.origin(), c.config()))
            .collect();
        let started = connections.iter().any(|c| c.started());
        let plugin = McpPlugin::from_connections(connections, Vec::new());
        servers_view(
            &sources,
            &plugin,
            started,
            settings,
            user_names,
            grants.as_deref(),
            self.state.user_dir.as_deref(),
        )
    }
}

impl Host {
    /// Every connection signing in with `key`, in every pool.
    fn signed_with(&self, key: &GrantKey) -> Vec<Arc<Connection>> {
        self.state
            .pools
            .lock()
            .expect("not poisoned")
            .connections()
            .into_iter()
            .filter(|c| c.oauth().is_some_and(|(_, k)| k == *key))
            .collect()
    }

    /// The shared connection of `server`, started on demand.
    async fn connection_async(
        &self,
        settings: &Settings,
        server: &str,
    ) -> Result<Arc<Connection>, String> {
        self.plugin(settings)
            .await
            .connections()
            .iter()
            .find(|c| c.name() == server && c.config().enabled)
            .cloned()
            .ok_or_else(|| format!("No server `{server}` is on here."))
    }

    /// Starts signing in to `server` in the shared pool: finds its
    /// authorization server, registers a client if it must, and returns
    /// the URL to open. The browser has [`SIGN_IN_TIMEOUT`] to come
    /// back; then the grant is saved, every connection that uses it
    /// connects again, and `done` hears how it went. A sign-in already
    /// waiting for the same grant is dropped.
    pub async fn sign_in(
        &self,
        settings: &Settings,
        server: &str,
        done: impl FnOnce(Result<Grant, String>) + Send + 'static,
    ) -> Result<String, String> {
        let connection = self.connection_async(settings, server).await?;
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

    /// Signs out of `server` in the shared pool: forgets the grant's
    /// tokens, keeping its client, and connects every connection that
    /// used it again. Whether it was signed in.
    pub async fn sign_out(
        &self,
        settings: &Settings,
        server: &str,
    ) -> Result<bool, String> {
        let connection = self.connection_async(settings, server).await?;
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
        let pools = std::mem::take(
            &mut *self.pools.lock().unwrap_or_else(|e| e.into_inner()),
        );
        let connections = pools.connections();
        let _runtime = self.runtime.enter();
        self.runtime.spawn(async move {
            join_all(connections.iter().map(|c| c.shutdown())).await;
        });
        drop(pools);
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
    sources: &Sources,
    plugin: &McpPlugin,
    started: bool,
    settings: &Settings,
    user_names: BTreeSet<String>,
    grants: Option<&[Grant]>,
    user_dir: Option<&Path>,
) -> Servers {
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
                defined: *origin,
                transport: transport(config),
                exposure: config.exposure.to_string(),
                enabled: config.enabled,
                description: config.description.clone(),
                state,
                shared: !config.per_repo(),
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
        errors: sources.errors.iter().map(ToString::to_string).collect(),
        user_names,
        user_file: user_dir.map(|d| d.join(USER_FILE).display().to_string()),
    }
}

/// How long the host waits for a prompt, at most.
pub const PROMPT_WAIT: std::time::Duration =
    std::time::Duration::from_secs(120);

impl Host {
    /// Gets the prompt whose command is `command` in the shared pool.
    pub async fn prompt(
        &self,
        settings: &Settings,
        command: &str,
        arguments: &str,
    ) -> Result<String, String> {
        let plugin = self.plugin(settings).await;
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
    act: &Act,
) -> Result<Settings, String> {
    let mut next = settings.clone();
    let settings_entry = |name: &str| {
        settings
            .servers
            .get(name)
            .ok_or_else(|| format!("No server `{name}` was added here."))
    };
    match act {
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
        Act::Edit {
            name,
            expected,
            entry,
        } => {
            if crate::config::entry_hash(settings_entry(name)?) != *expected {
                return Err(format!(
                    "The entry for `{name}` changed. Reopen it before editing."
                ));
            }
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
            next.disabled.remove(name);
        }
        Act::Enable { name, enabled } => {
            if !valid_name(name) {
                return Err(format!("`{name}` is not a server name."));
            }
            if *enabled {
                next.disabled.remove(name);
            } else {
                next.disabled.insert(name.clone());
            }
        }
        Act::Reconnect { .. }
        | Act::Prompt { .. }
        | Act::SignIn { .. }
        | Act::SignOut { .. } => {}
    }
    Ok(next)
}

fn enabling(
    sources: &Sources,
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
        _ => Ok(()),
    }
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
            .and_then(|s| s.read(NAME, heiko_ui_plugin::Scope::App))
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

    fn servers(
        &self,
    ) -> heiko_ui_plugin::registry::HostFuture<'_, Option<Vec<String>>> {
        Box::pin(async move {
            let settings = self.settings();
            let names = self
                .host
                .load(&settings)
                .await
                .servers
                .into_iter()
                .filter(|(_, s)| s.enabled)
                .map(|(_, s)| s.name)
                .collect();
            Some(names)
        })
    }

    fn server_statuses(
        &self,
    ) -> heiko_ui_plugin::registry::HostFuture<
        '_,
        Option<Vec<heiko_ui_plugin::McpServerStatus>>,
    > {
        Box::pin(async move {
            let settings = self.settings();
            let view = self.host.servers(&settings).await;
            let statuses = view
                .servers
                .into_iter()
                .map(|row| heiko_ui_plugin::McpServerStatus {
                    name: row.name,
                    state: row.state.unwrap_or_else(|| {
                        if row.enabled {
                            "idle".to_owned()
                        } else {
                            "disabled".to_owned()
                        }
                    }),
                    tools: row.tools.len(),
                    resources: row.resources.len(),
                    error: row.error,
                })
                .collect();
            Some(statuses)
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
        let plugin = if let Some(access) = run.services.get::<ServerAccess>() {
            let plugin = host.for_agent(access, settings).await;
            if plugin.connections().is_empty() {
                return Ok(Vec::new());
            }
            Some(plugin)
        } else {
            let Some(commands) =
                run.services.get::<heiko_ui_plugin::RunCommands>()
            else {
                return Ok(Vec::new());
            };
            let Some(repo) = run.checkout.as_ref() else {
                return Ok(Vec::new());
            };
            let plugin = host
                .personal(Some((&repo.checkout, commands)), settings)
                .await;
            if plugin.connections().is_empty() {
                return Ok(Vec::new());
            }
            Some(plugin)
        };
        Ok(vec![Box::new(RunServers {
            plugin,
            runtime: host.state.runtime.clone(),
        })])
    }

    async fn catalog(
        &self,
        host: &Host,
        _cx: &ScopedHostCx,
        settings: &Settings,
    ) -> PluginInfo {
        let servers = host.servers(settings).await;
        PluginInfo {
            description: if servers.servers.is_empty() {
                "Connects to MCP servers for tools, prompts and resources."
                    .into()
            } else {
                format!("Connects to MCP servers — {}.", servers.summary())
            },
            page: Some(Link::page("servers")),
            ..Default::default()
        }
    }

    async fn data(&self, host: &Host, cx: &ScopedHostCx) -> Servers {
        host.servers(&cx.settings(NAME)).await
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
            Act::Prompt { command, arguments } => {
                let reply =
                    match host.prompt(&settings, command, arguments).await {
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
            Act::SignIn { server } => {
                let (done_cx, name) = (cx.clone(), server.clone());
                let url = host
                    .sign_in(&settings, server, move |done| {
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
            Act::SignOut { server } => {
                host.sign_out(&settings, server)
                    .await
                    .map_err(anyhow::Error::msg)?;
            }
            Act::Reconnect { server } => {
                let plugin = host.plugin(&settings).await;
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
                if let Act::Enable { name, enabled, .. } = act {
                    enabling(&host.load(&settings).await, name, *enabled)
                        .map_err(anyhow::Error::msg)?;
                }
                let user_names = host.user_names().await;
                let next = apply(&settings, &user_names, act)
                    .map_err(anyhow::Error::msg)?;
                cx.save_settings(&next).await?;
                let sources = host.load(&next).await;
                let _runtime = host.state.runtime.enter();
                let pools = host.state.pools.lock().expect("not poisoned");
                for pool in pools.all() {
                    pool.retain(&sources);
                }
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
            host.prompt(&settings, "missing", ""),
        )
        .await
        .expect("prompt must not deadlock on current_thread runtime");
        let err = outcome.expect_err("missing prompt must fail");
        assert!(
            err.contains("missing") || err.contains("no prompt"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn outside_servers_lists_enabled_user_mcp_servers() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(USER_FILE),
            serde_json::json!({
                "mcpServers": {
                    "github": { "command": "gh-mcp" },
                    "disabled-entry": { "command": "off", "enabled": false },
                    "linear": { "command": "linear-mcp" },
                }
            })
            .to_string(),
        )
        .unwrap();
        let saved = heiko_ui_plugin::SavedSettings::in_memory();
        let settings = Settings {
            disabled: ["linear".to_owned()].into_iter().collect(),
            ..Settings::default()
        };
        saved
            .save(
                NAME,
                heiko_ui_plugin::Scope::App
                    .set(serde_json::to_value(&settings).unwrap()),
            )
            .await
            .unwrap();
        let host = Host::new(
            tokio::runtime::Handle::current(),
            Some(dir.path().to_owned()),
        );
        let outside = Outside {
            host,
            saved: Some(saved),
        };
        let servers = heiko_ui_plugin::ResourceSource::servers(&outside).await;
        assert_eq!(servers, Some(vec!["github".to_owned()]));
    }
}

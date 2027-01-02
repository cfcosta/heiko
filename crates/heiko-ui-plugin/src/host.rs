//! What a plugin reaches on the machine that runs agents: the run it is
//! built for ([`RunCtx`]), and the host's services ([`ScopedHostCx`]).

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_agent::tool::RunId;
pub use heiko_identity::{
    AgentName,
    OwnerId,
    RepoId,
    RequestId,
    SessionOrigin,
};
use heiko_store::{Entry, Store, TurnUsage};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{SavedSettings, Scope, agents::work::IssueId, services::Services};

/// Filesystem access for a single registered repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCtx {
    pub id: RepoId,
    pub name: String,
    /// Main jj workspace, including for a local checkout.
    pub checkout: PathBuf,
    /// Heiko's data directory containing workspaces and plugin state.
    pub dir: PathBuf,
}

/// The directory a session works in: its workspace. The
/// host puts it in [`RunCtx::services`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceDir(pub PathBuf);

/// Where the person's skills are: `~/.agents/skills`, the folder other
/// agents read them from too, or a test's own. A host service, by
/// [`crate::services::names::SKILLS_DIR`]; what a Luau plugin's
/// `uses.files` names `shared-skills`: every agent reads them (ADR 0094).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillsDir(pub PathBuf);

/// Where plugins put the skills heiko ships of theirs, under heiko's data
/// directory: one folder each, as in the person's folder. heiko-skills
/// offers them as `data/skills`, a skill of the person's with the same
/// name in their place.
pub const SHIPPED_SKILLS: &str = "skills";

/// Permission to run local commands as the person. Every session with a
/// checkout receives this service, and no other does. A wrapped launcher also supplies the working directory
/// for settings-defined servers that start per checkout.
#[derive(Clone, Debug)]
pub enum RunCommands {
    Direct,
    Through(RepoLauncher),
}

/// Reports completion of work started by a tool in this session.
#[derive(Clone)]
pub struct RunWake(pub Arc<dyn Fn(Wake) + Send + Sync>);

#[derive(Debug, Clone, PartialEq)]
pub struct Wake {
    pub ended: crate::LaterEnd,
    /// Omit the wake when a call already reported the result to the model.
    pub text: Option<String>,
}

impl RunWake {
    pub fn ended(&self, ended: crate::LaterEnd, text: Option<String>) {
        (self.0)(Wake { ended, text });
    }
}

impl std::fmt::Debug for RunWake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RunWake")
    }
}

/// A checkout's command launcher and the main workspace directory.
#[derive(Clone)]
pub struct RepoLauncher {
    pub launcher: std::sync::Arc<dyn heiko_agent::launch::Launcher>,
    pub dir: PathBuf,
}

impl std::fmt::Debug for RepoLauncher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepoLauncher")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

/// The run a plugin is built for.
#[derive(Debug, Clone)]
pub struct RunCtx {
    /// The owner of this session and its plugin data.
    pub owner: crate::agents::SessionOwner,
    /// The only checkout this session can write. A session without one
    /// gets its own private directory through `WorkspaceDir`.
    pub checkout: Option<RepoCtx>,
    /// The model for this run.
    pub model: String,
    /// Semantic capability tier of `model`, when known.
    pub tier: Option<crate::provider::ModelTier>,
    /// The reasoning effort picked by hand; `None` is auto.
    pub effort: Option<String>,
    /// What the host has for this run, and what plugins provide: the decider when there is a
    /// key, the run's workspace, and so on.
    pub services: Services,
}

impl RunCtx {
    /// A private session with no checkout or host capabilities.
    pub fn new(
        owner: crate::agents::SessionOwner,
        model: impl Into<String>,
    ) -> Self {
        Self {
            owner,
            model: model.into(),
            checkout: None,
            tier: None,
            effort: None,
            services: Services::default(),
        }
    }
}

/// What a run's turn left in its workspace: its commit, and the paths
/// it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnCommit {
    pub change_id: String,
    pub paths: Vec<String>,
}

/// What hears each turn's snapshot and each recorded commit in a run's
/// workspace. The host puts one in a run's services ([`RunCtx::services`])
/// when the run has a workspace, calling [`Self::turned`] after each turn
/// and [`Self::committed`] whenever the run actually records a commit.
#[derive(Clone, Default)]
pub struct TurnHooks(Arc<std::sync::Mutex<TurnHooksInner>>);

type TurnHook = Arc<dyn Fn(&TurnCommit) + Send + Sync>;

#[derive(Default)]
struct TurnHooksInner {
    turns: Vec<TurnHook>,
    commits: Vec<TurnHook>,
}

impl TurnHooks {
    /// Calls `hook` with each turn's commit from now on.
    pub fn on_turn(&self, hook: impl Fn(&TurnCommit) + Send + Sync + 'static) {
        self.0
            .lock()
            .expect("not poisoned")
            .turns
            .push(Arc::new(hook));
    }

    /// Tells every hook that a turn ended with `commit`.
    pub fn turned(&self, commit: &TurnCommit) {
        let hooks = self.0.lock().expect("not poisoned").turns.clone();
        for hook in hooks {
            hook(commit);
        }
    }

    /// Calls `hook` whenever the run records a real commit (`vcs_commit`
    /// or end-of-run `commit_pending`).
    pub fn on_commit(
        &self,
        hook: impl Fn(&TurnCommit) + Send + Sync + 'static,
    ) {
        self.0
            .lock()
            .expect("not poisoned")
            .commits
            .push(Arc::new(hook));
    }

    /// Tells every commit hook that the run recorded `commit`.
    pub fn committed(&self, commit: &TurnCommit) {
        let hooks = self.0.lock().expect("not poisoned").commits.clone();
        for hook in hooks {
            hook(commit);
        }
    }
}

impl std::fmt::Debug for TurnHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = self.0.lock().expect("not poisoned");
        write!(
            f,
            "TurnHooks({}, {})",
            inner.turns.len(),
            inner.commits.len()
        )
    }
}

/// The person's home directory, where the paths a plugin says it reads
/// start (`~/.claude`, [`crate::Manifest::reads`]). A host service
/// ([`ScopedHostCx::home`]): the app gives the real one; a host without it,
/// such as a test's, gives a plugin no home to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeDir(pub PathBuf);

/// The runs heiko found cut off as it started this time, by id: the last
/// heiko closed while they ran, and none of them runs again by itself. A
/// kernel value ([`ScopedHostCx::interrupted`]): what a plugin that holds
/// something for a run, such as a claim, lets go of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Interrupted(pub Vec<String>);

/// heiko's configuration directory, `~/.config/heiko`: files the user
/// writes by hand, such as heiko-mcp's `mcp.json`. A host service
/// ([`ScopedHostCx::config_dir`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigDir(pub PathBuf);

/// What the host tells the interface after a plugin acted.
#[derive(Debug, Clone, PartialEq)]
pub enum Push {
    /// A record stored with a run: the interface folds it like a
    /// published one.
    Record {
        run: RunId,
        plugin: String,
        body: Value,
    },
    /// The catalog changed (rules, notes, settings): draw it again.
    Catalog,
    Alert {
        title: String,
        message: String,
    },
    /// Opens a page in the person's browser on the computer: a sign-in.
    OpenUrl(String),
}

/// The plugin name under which the host records how each run started
/// ([`HostEntry`]).
pub const HOST_RECORD: &str = "heiko-host";

/// The actual model, limits and location used together for a turn.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct SessionPlan {
    #[n(0)]
    pub choice: crate::choice::ModelChoice,
    #[n(1)]
    pub window: Option<u64>,
    #[n(2)]
    pub access: String,
    #[n(3)]
    pub workspace: String,
}

/// A session can be created empty. Only an accepted input activates it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HostEntry {
    Activated(SessionPlan),
    /// A continuation of delegated work, without a new receipt.
    Peer {
        plan: SessionPlan,
        via: crate::agents::Hop,
    },
    /// The initial input and the receipt for an inbox turn commit together.
    Delivered {
        request: RequestId,
        plan: SessionPlan,
        via: Option<crate::agents::Hop>,
    },
}

/// Read model of one session. The origin is required, a plan and an
/// assignment can arrive separately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRecord {
    pub origin: SessionOrigin,
    pub plan: Option<SessionPlan>,
    /// Peer depth of the last accepted input, for host continuations.
    pub via: Option<crate::agents::Hop>,
    pub issue: Option<IssueId>,
    received: std::collections::HashSet<RequestId>,
}

impl HostRecord {
    pub fn received(
        &self,
        agent: crate::agents::AgentId,
        request: RequestId,
    ) -> anyhow::Result<bool> {
        anyhow::ensure!(
            self.origin.hears() == Some(agent),
            "This session is not {agent}'s"
        );
        Ok(self.received.contains(&request))
    }

    /// Always resolve ownership from the store, including when a client
    /// action arrives after the original conversation disconnected.
    pub async fn load(store: &Store, run: &str) -> anyhow::Result<Self> {
        let row = store
            .run(run)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No run {run}"))?;
        Self::for_run(store, &row).await
    }

    pub async fn for_run(
        store: &Store,
        row: &heiko_store::RunRecord,
    ) -> anyhow::Result<Self> {
        let rows = store.records(&row.id, HOST_RECORD).await?;
        Self::read(row, rows.iter().map(String::as_str))
    }

    pub fn read<'a>(
        row: &heiko_store::RunRecord,
        bodies: impl IntoIterator<Item = &'a str>,
    ) -> anyhow::Result<Self> {
        let run = &row.id;
        let origin = row
            .origin
            .clone()
            .ok_or_else(|| anyhow::anyhow!("No session for {run}"))?;
        Self::of(origin, bodies)
            .ok_or_else(|| anyhow::anyhow!("Invalid session record for {run}"))
    }

    pub(crate) fn of<'a>(
        origin: SessionOrigin,
        bodies: impl IntoIterator<Item = &'a str>,
    ) -> Option<Self> {
        let entries = bodies.into_iter().map(serde_json::from_str::<HostEntry>);
        let mut plan = None;
        let mut via = None;
        let mut received = std::collections::HashSet::new();
        let assignment = origin.delegation().map(|work| work.issue.clone());
        for entry in entries {
            let (next, depth) = match entry.ok()? {
                HostEntry::Activated(plan) => (plan, None),
                HostEntry::Peer { plan, via } => {
                    origin.owner().agent()?;
                    (plan, Some(via))
                }
                HostEntry::Delivered { request, plan, via } => {
                    origin.hears()?;
                    if !received.insert(request) {
                        return None;
                    }
                    (plan, via)
                }
            };
            plan = Some(next);
            via = depth;
        }
        Some(Self {
            origin,
            plan,
            via,
            received,
            issue: assignment,
        })
    }
}

/// A turn a host half starts on the chat `run`
/// ([`Conversations::chat`] gives one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    /// Assigned by the inbox and retained until the input is acknowledged.
    pub request: RequestId,
    pub run: String,
    pub input: heiko_ai::message::EventInput,
    pub actor: crate::agents::Actor,
    pub model: String,
    pub effort: heiko_ai::responses::request::ReasoningEffort,
}

/// What came of waking a chat or delivering a queued batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waking {
    /// The input was accepted, including a retry of a stored batch.
    Started,
    /// The run is busy or admission is blocked. Keep the same offer pending.
    Busy,
    /// The session closed or disappeared before accepting this input.
    Gone,
}

pub use heiko_store::Completion;

/// A session between two turns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    /// The model turns it took so far, from its start.
    pub turns: u32,
    pub completion: Completion,
}

/// The host's conversations, reached by plugin host halves through
/// [`ScopedHostCx::services`] as an `Arc<dyn Conversations>`.
pub trait Conversations: Send + Sync {
    /// Reuse a writable session only while it belongs to `agent`.
    /// Otherwise start a new conversation for this registered identity.
    fn chat(
        &self,
        agent: crate::agents::AgentId,
        run: Option<&str>,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<String>> {
        let _ = (agent, run);
        Box::pin(async { anyhow::bail!("This host makes no chats") })
    }

    /// The agent's seat in the chat of `app`: the session `run` while it
    /// takes messages, or else a new one.
    fn app_chat<'a>(
        &'a self,
        _agent: crate::agents::AgentId,
        _app: &'a crate::agents::apps::AppId,
        _run: Option<&'a str>,
    ) -> crate::registry::HostFuture<'a, anyhow::Result<String>> {
        Box::pin(async { anyhow::bail!("This host makes no chats") })
    }

    /// Whether the chat `run` has a turn going.
    fn running(&self, run: &str) -> bool;

    /// How the last turn of the agent's session `run` ended. None while it
    /// has a turn going.
    fn ended<'a>(
        &'a self,
        _agent: crate::agents::AgentId,
        _run: &'a str,
    ) -> crate::registry::HostFuture<'a, anyhow::Result<Option<Ended>>> {
        Box::pin(async { anyhow::bail!("This host makes no chats") })
    }

    /// Read the stored acknowledgement without starting or steering a turn.
    fn received<'a>(
        &'a self,
        agent: crate::agents::AgentId,
        run: &'a str,
        request: RequestId,
    ) -> crate::registry::HostFuture<'a, anyhow::Result<bool>> {
        let _ = (agent, run, request);
        Box::pin(async { anyhow::bail!("This host has no agent inboxes") })
    }

    /// Accept this request at most once on its agent's inbox conversation.
    /// Retry the same request after a lost acknowledgement. Only `Gone`
    /// authorizes moving it to a new conversation.
    fn turn(
        &self,
        _turn: Turn,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<Waking>> {
        Box::pin(async { anyhow::bail!("This host has no agent inboxes") })
    }

    /// The bridge supplies the real calling session. Only the owner's
    /// active Inbox can select repositories for a new issue.
    fn agent_repositories(
        &self,
        _agent: crate::agents::AgentId,
        _inbox: RunId,
    ) -> crate::registry::HostFuture<
        '_,
        anyhow::Result<crate::agents::github::Access>,
    > {
        Box::pin(async { anyhow::bail!("Repository access is unavailable") })
    }

    /// Read-only summary of repositories granted to `agent` (for live agent apps).
    fn agent_repositories_summary(
        &self,
        _agent: crate::agents::AgentId,
    ) -> crate::registry::HostFuture<
        '_,
        anyhow::Result<crate::agents::github::Access>,
    > {
        Box::pin(async { Ok(crate::agents::github::Access::default()) })
    }

    /// The registered repositories and the GitHub account, for apps.
    fn connected(
        &self,
    ) -> crate::registry::HostFuture<
        '_,
        anyhow::Result<crate::agents::github::Connected>,
    > {
        Box::pin(async { Ok(Default::default()) })
    }

    /// An Inbox can ask for local access. No credentials or repository
    /// content leave the host, and the request itself has no authority.
    fn request_repository(
        &self,
        _actor: crate::agents::Actor,
        _inbox: RunId,
        _repo: crate::forge::RepositoryName,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<crate::agents::NoticeId>>
    {
        Box::pin(async { anyhow::bail!("Repository requests are unavailable") })
    }

    /// Invoked by the agent host on a person's decision. The original
    /// typed notice supplies the target. No Luau command can call this.
    fn review_repository(
        &self,
        _review: crate::agents::work::RepositoryReview,
    ) -> crate::registry::HostFuture<
        '_,
        anyhow::Result<crate::agents::work::RepositoryAnswer>,
    > {
        Box::pin(async { anyhow::bail!("Repository access is unavailable") })
    }

    /// A program can test its dependencies without making a remote call.
    fn github_access(
        &self,
        _agent: crate::agents::AgentId,
    ) -> crate::registry::HostFuture<
        '_,
        anyhow::Result<Vec<crate::forge::RepositoryName>>,
    > {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Read a single resource through the active forge within a live grant.
    fn github(
        &self,
        _caller: crate::agents::github::Caller,
        _read: crate::agents::github::Read,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<serde_json::Value>>
    {
        Box::pin(async { anyhow::bail!("GitHub is unavailable") })
    }

    /// Execute a scoped domain GitHub operation (`github.*` in codemode)
    /// within the agent's live per-repository capability grants (ADR 0095).
    fn github_op(
        &self,
        _agent: crate::agents::AgentId,
        _op: crate::agents::github::Operation,
    ) -> crate::registry::HostFuture<
        '_,
        anyhow::Result<crate::agents::github::OpOutput>,
    > {
        Box::pin(async { anyhow::bail!("GitHub is unavailable") })
    }

    /// Supervise a change or publish a pull from a live tool. The host
    /// resolves the caller's role and original grant again at execution.
    fn agent_work(
        &self,
        _agent: crate::agents::AgentId,
        _run: RunId,
        _request: crate::agents::work::Operation,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<serde_json::Value>>
    {
        Box::pin(async { anyhow::bail!("Agent work is unavailable") })
    }

    fn agent_change(
        &self,
        _actor: crate::agents::Actor,
        _inbox: RunId,
        _change: crate::agents::work::StartChange,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<RunId>> {
        Box::pin(async { anyhow::bail!("Checkout work is unavailable") })
    }

    /// Read only the session bound to a durable Inbox change request.
    fn checkout_status<'a>(
        &'a self,
        _agent: crate::agents::AgentId,
        _work: &'a crate::agents::work::Checkout,
    ) -> crate::registry::HostFuture<
        'a,
        anyhow::Result<crate::agents::work::CheckoutStatus>,
    > {
        Box::pin(async { anyhow::bail!("Checkout results are unavailable") })
    }

    /// A plugin can steer an existing session of the same owner.
    fn steer(
        &self,
        owner: OwnerId,
        run: RunId,
        prompt: heiko_agent::agent::Prompt,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<()>> {
        let _ = (owner, run, prompt);
        Box::pin(async { anyhow::bail!("This host steers no chats") })
    }
}

/// One plugin's tools that run outside any run: what an agent's polls
/// call (ADR 0037). A plugin whose tools need no run offers them in the
/// host's [`OutsideTools`].
pub trait ToolSource: Send + Sync {
    fn call<'a>(
        &'a self,
        access: &'a crate::agents::ServerAccess,
        name: &'a str,
        args: Value,
    ) -> Option<crate::registry::HostFuture<'a, Result<Value, String>>>;
}

/// Shared thread-safe registry of host-side plugin sources (`OutsideTools`,
/// `OutsideResources`).
struct SourceRegistry<S: ?Sized>(Arc<std::sync::Mutex<Vec<Arc<S>>>>);

impl<S: ?Sized> Clone for SourceRegistry<S> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<S: ?Sized> Default for SourceRegistry<S> {
    fn default() -> Self {
        Self(Arc::new(std::sync::Mutex::new(Vec::new())))
    }
}

impl<S: ?Sized> SourceRegistry<S> {
    fn offer(&self, source: Arc<S>) {
        self.0.lock().expect("not poisoned").push(source);
    }

    fn snapshot(&self) -> Vec<Arc<S>> {
        self.0.lock().expect("not poisoned").clone()
    }

    fn len(&self) -> usize {
        self.0.lock().map_or(0, |sources| sources.len())
    }
}

/// The tools a host half may call outside any run, from the plugins
/// that offer them. The host puts one in [`ScopedHostCx::services`]; clones
/// share it.
#[derive(Clone, Default)]
pub struct OutsideTools(SourceRegistry<dyn ToolSource>);

impl OutsideTools {
    /// Adds `source`'s tools.
    pub fn offer(&self, source: Arc<dyn ToolSource>) {
        self.0.offer(source);
    }

    pub async fn call(
        &self,
        access: &crate::agents::ServerAccess,
        name: &str,
        args: Value,
    ) -> Result<Value, String> {
        for source in &self.0.snapshot() {
            if let Some(call) = source.call(access, name, args.clone()) {
                return call.await;
            }
        }
        Err(format!("no tool `{name}` can be called outside a run here"))
    }
}

/// A watch on one MCP resource, outside any run: what an agent's `mcp`
/// trigger follows (ADR 0037). It says each time the resource changed;
/// dropping it stops watching.
pub struct ResourceWatch {
    updates: tokio::sync::mpsc::UnboundedReceiver<()>,
    _held: Box<dyn Send + Sync>,
}

impl ResourceWatch {
    /// A watch that hears of each change on `updates`, keeping `held`,
    /// whatever stops the watching when it drops, until it ends.
    pub fn new(
        updates: tokio::sync::mpsc::UnboundedReceiver<()>,
        held: impl Send + Sync + 'static,
    ) -> Self {
        Self {
            updates,
            _held: Box::new(held),
        }
    }

    pub async fn changed(&mut self) -> bool {
        self.updates.recv().await.is_some()
    }
}

impl std::fmt::Debug for ResourceWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ResourceWatch")
    }
}

/// Why a resource cannot be watched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchError {
    /// Its server does not say when its resources change: only a poll
    /// can follow it.
    Unsupported(String),
    /// Anything else, such as no connection: watching again may work.
    Failed(String),
}

impl std::fmt::Display for WatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(why) | Self::Failed(why) => f.write_str(why),
        }
    }
}

/// Summary of one configured MCP server's live connection state.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct McpServerStatus {
    pub name: String,
    pub state: String,
    pub tools: usize,
    pub resources: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One plugin's MCP resources outside any run: what an agent's `mcp`
/// triggers watch and read (ADR 0037).
pub trait ResourceSource: Send + Sync {
    fn read<'a>(
        &'a self,
        access: &'a crate::agents::ServerAccess,
        server: &'a str,
        uri: &'a str,
    ) -> crate::registry::HostFuture<'a, Option<Result<Value, String>>>;

    fn watch<'a>(
        &'a self,
        access: &'a crate::agents::ServerAccess,
        server: &'a str,
        uri: &'a str,
    ) -> crate::registry::HostFuture<
        'a,
        Option<Result<ResourceWatch, WatchError>>,
    >;

    fn changed<'a>(
        &'a self,
        _access: &'a crate::agents::ServerAccess,
        _server: &'a str,
    ) -> crate::registry::HostFuture<'a, bool> {
        Box::pin(std::future::ready(false))
    }

    /// Enabled MCP server names available to agents, or `None` when this
    /// source does not enumerate servers.
    fn servers(&self) -> crate::registry::HostFuture<'_, Option<Vec<String>>> {
        Box::pin(std::future::ready(None))
    }

    /// Live status snapshot of configured MCP servers, or `None` when this
    /// source does not report statuses.
    fn server_statuses(
        &self,
    ) -> crate::registry::HostFuture<'_, Option<Vec<McpServerStatus>>> {
        Box::pin(std::future::ready(None))
    }
}

/// The MCP resources a host half may read and watch outside any run,
/// from the plugins that offer them. The host puts one in
/// [`ScopedHostCx::services`]; clones share it.
#[derive(Clone, Default)]
pub struct OutsideResources(SourceRegistry<dyn ResourceSource>);

impl OutsideResources {
    /// Adds `source`'s resources.
    pub fn offer(&self, source: Arc<dyn ResourceSource>) {
        self.0.offer(source);
    }

    fn sources(&self) -> Vec<Arc<dyn ResourceSource>> {
        self.0.snapshot()
    }

    pub async fn read(
        &self,
        access: &crate::agents::ServerAccess,
        server: &str,
        uri: &str,
    ) -> Result<Value, String> {
        for source in &self.sources() {
            if let Some(result) = source.read(access, server, uri).await {
                return result;
            }
        }
        Err(no_server(server))
    }

    pub async fn watch(
        &self,
        access: &crate::agents::ServerAccess,
        server: &str,
        uri: &str,
    ) -> Result<ResourceWatch, WatchError> {
        for source in &self.sources() {
            if let Some(result) = source.watch(access, server, uri).await {
                return result;
            }
        }
        Err(WatchError::Failed(no_server(server)))
    }

    pub async fn changed(
        &self,
        access: &crate::agents::ServerAccess,
        server: &str,
    ) {
        for source in &self.sources() {
            if source.changed(access, server).await {
                return;
            }
        }
        std::future::pending().await
    }

    /// Enabled MCP server names reported by registered sources, or `None`
    /// if no source reports them.
    pub async fn servers(&self) -> Option<std::collections::BTreeSet<String>> {
        let mut found = None;
        for source in &self.sources() {
            if let Some(names) = source.servers().await {
                found
                    .get_or_insert_with(std::collections::BTreeSet::new)
                    .extend(names);
            }
        }
        found
    }

    /// Live MCP server statuses reported by registered sources.
    pub async fn server_statuses(&self) -> Vec<McpServerStatus> {
        let mut out = Vec::new();
        for source in &self.sources() {
            if let Some(statuses) = source.server_statuses().await {
                out.extend(statuses);
            }
        }
        out
    }
}

fn no_server(server: &str) -> String {
    format!("no MCP server `{server}` is available to this agent")
}

impl std::fmt::Debug for OutsideResources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OutsideResources({} sources)", self.0.len())
    }
}

impl std::fmt::Debug for OutsideTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OutsideTools({} sources)", self.0.len())
    }
}

/// Shared host state carried by both [`UnscopedHostCx`] and [`ScopedHostCx`].
#[derive(Clone)]
pub struct HostCore {
    pub store: Store,
    /// The host's runtime, to spawn background work on. Nothing blocks
    /// on it (ADR 0028).
    pub runtime: tokio::runtime::Handle,
    /// Host-wide services, by type (scoped when held inside [`ScopedHostCx`]).
    pub services: Services,
    /// heiko's directory for data shared by every repository.
    pub dir: PathBuf,
    pub repos: Arc<[RepoCtx]>,
    push: Arc<dyn Fn(Push) + Send + Sync>,
}

impl HostCore {
    /// Read the live roster once per catalog or recovery pass.
    pub fn owners(&self) -> impl Iterator<Item = (OwnerId, String)> {
        let directory =
            self.services.get::<Arc<dyn crate::agents::Directory>>();
        directory
            .into_iter()
            .flat_map(|d| d.list())
            .map(|entry| (entry.id.scope(), entry.name.as_str().to_owned()))
    }

    /// Where the plugin `plugin` keeps its own files, such as its
    /// database: a directory of its own under heiko's.
    pub fn plugin_dir(&self, plugin: &str) -> PathBuf {
        self.dir.join("plugins").join(plugin)
    }

    /// The host's conversations, when it lets a host half drive them
    /// (ADR 0037).
    pub fn conversations(&self) -> Option<Arc<dyn Conversations>> {
        self.services.get::<Arc<dyn Conversations>>().cloned()
    }
}

/// The host's services before entering a plugin: only the host holds one,
/// and scopes it to one plugin at a time via [`Self::scoped`].
#[derive(Clone)]
pub struct UnscopedHostCx(HostCore);

impl std::ops::Deref for UnscopedHostCx {
    type Target = HostCore;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl UnscopedHostCx {
    pub fn new(
        store: Store,
        runtime: tokio::runtime::Handle,
        services: Services,
        dir: PathBuf,
        push: Arc<dyn Fn(Push) + Send + Sync>,
    ) -> Self {
        Self(HostCore {
            store,
            runtime,
            services,
            dir,
            repos: Arc::default(),
            push,
        })
    }

    pub fn with_repos(mut self, repos: Vec<RepoCtx>) -> Self {
        self.0.repos = repos.into();
        self
    }

    /// Scopes this host context to `plugin`, exposing only the services
    /// `names` it declared ([`Services::scoped`]).
    pub fn scoped(
        &self,
        plugin: &'static str,
        names: &[String],
    ) -> ScopedHostCx {
        let mut core = self.0.clone();
        core.services = self.0.services.scoped(plugin, names);
        ScopedHostCx { plugin, core }
    }
}

/// The host's services, scoped to a single plugin: the only part of the
/// host a plugin reaches.
///
/// Built exclusively via [`UnscopedHostCx::scoped`]; a plugin cannot
/// re-scope it to another plugin, and [`Self::publish`] /
/// [`Self::save_settings`] / [`Self::save_settings_in`] always act on
/// behalf of the owning plugin.
#[derive(Clone)]
pub struct ScopedHostCx {
    plugin: &'static str,
    core: HostCore,
}

impl std::ops::Deref for ScopedHostCx {
    type Target = HostCore;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl ScopedHostCx {
    /// The plugin this context is scoped to.
    pub fn plugin(&self) -> &'static str {
        self.plugin
    }

    /// `plugin`'s records in `run`, oldest first.
    pub async fn records(
        &self,
        run: &RunId,
        plugin: &str,
    ) -> anyhow::Result<Vec<Value>> {
        let bodies = self.store.records(&run.0, plugin).await?;
        Ok(bodies
            .iter()
            .filter_map(|body| serde_json::from_str(body).ok())
            .collect())
    }

    /// `plugin`'s records in every run, each with the run that stored it.
    pub async fn records_everywhere(
        &self,
        plugin: &str,
    ) -> anyhow::Result<Vec<(RunId, Value)>> {
        let rows = self.store.plugin_entries_everywhere(plugin).await?;
        Ok(rows
            .into_iter()
            .filter_map(|(run, body)| {
                Some((RunId(run.into()), serde_json::from_str(&body).ok()?))
            })
            .collect())
    }

    /// Append to this session and deliver the committed record to subscribers.
    pub async fn publish(
        &self,
        run: &RunId,
        body: &Value,
    ) -> anyhow::Result<()> {
        self.publish_all(run, std::slice::from_ref(body)).await
    }

    /// A state change and its projections belong in a single transaction.
    pub async fn publish_all(
        &self,
        run: &RunId,
        bodies: &[Value],
    ) -> anyhow::Result<()> {
        if bodies.is_empty() {
            return Ok(());
        }
        let entries: Vec<_> = bodies
            .iter()
            .map(|body| Entry::Plugin {
                plugin: self.plugin.to_owned(),
                body: body.to_string(),
            })
            .collect();
        self.store
            .append_turn(&run.0, &entries, TurnUsage::default())
            .await?;
        for body in bodies {
            (self.push)(Push::Record {
                run: run.clone(),
                plugin: self.plugin.to_owned(),
                body: body.clone(),
            });
        }
        Ok(())
    }

    /// Runs interrupted by the last shutdown.
    pub fn interrupted(&self) -> &[String] {
        self.services
            .get::<Interrupted>()
            .map_or(&[], |interrupted| interrupted.0.as_slice())
    }

    /// The person's home, when the host says where it is.
    pub fn home(&self) -> Option<&Path> {
        self.services.get::<HomeDir>().map(|dir| dir.0.as_path())
    }

    /// heiko's configuration directory, when the host says where it is.
    pub fn config_dir(&self) -> Option<&Path> {
        self.services.get::<ConfigDir>().map(|dir| dir.0.as_path())
    }

    /// `plugin`'s saved settings, or their default when it has none, or
    /// they no longer read as `T`.
    pub fn settings<T: DeserializeOwned + Default>(&self, plugin: &str) -> T {
        self.settings_in(plugin, Scope::App)
    }

    pub fn settings_in<T: DeserializeOwned + Default>(
        &self,
        plugin: &str,
        scope: Scope,
    ) -> T {
        self.services
            .get::<SavedSettings>()
            .and_then(|saved| saved.read(plugin, scope))
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    /// Saves `settings` for this plugin, as its page would, and asks the
    /// interface to draw the catalog again, which carries them. Runs
    /// started from now on take them.
    pub async fn save_settings(
        &self,
        settings: &impl Serialize,
    ) -> anyhow::Result<()> {
        self.save_settings_in(Scope::App, settings).await
    }

    pub async fn save_settings_in(
        &self,
        scope: Scope,
        settings: &impl Serialize,
    ) -> anyhow::Result<()> {
        let saved = self
            .services
            .get::<SavedSettings>()
            .ok_or_else(|| anyhow::anyhow!("This host saves no settings"))?;
        saved
            .save(self.plugin, scope.set(serde_json::to_value(settings)?))
            .await?;
        self.refresh();
        Ok(())
    }

    /// The computer's window, as phones mirror it, when the host has
    /// one (ADR 0046).
    pub fn app(&self) -> Option<Arc<dyn crate::app::App>> {
        self.services.get::<Arc<dyn crate::app::App>>().cloned()
    }

    /// The tools a host half may call outside any run, when the host
    /// keeps them.
    pub fn outside_tools(&self) -> Option<&OutsideTools> {
        self.services.get::<OutsideTools>()
    }

    /// The MCP resources a host half may read and watch outside any run,
    /// when the host keeps them.
    pub fn outside_resources(&self) -> Option<&OutsideResources> {
        self.services.get::<OutsideResources>()
    }

    /// The person's model as `plugin` asks it outside any run (ADR
    /// 0044): while they are signed in, and the host offers it.
    pub fn model(&self, plugin: &str) -> Option<crate::PluginModel> {
        self.services
            .get::<crate::Model>()
            .filter(|model| model.signed_in())
            .map(|model| model.of(plugin))
    }

    /// The jobs the host keeps for plugins (ADR 0044), when it keeps
    /// them.
    pub fn jobs(&self) -> Option<&crate::Jobs> {
        self.services.get::<crate::Jobs>()
    }

    /// Asks the interface to draw the catalog again.
    pub fn refresh(&self) {
        (self.push)(Push::Catalog);
    }

    /// A lightweight callback that asks the interface to draw the catalog
    /// again, without holding [`ScopedHostCx`] (its store or services) alive.
    pub fn refresher(&self) -> Arc<dyn Fn() + Send + Sync> {
        let push = self.push.clone();
        Arc::new(move || push(Push::Catalog))
    }

    /// Opens `url` in the person's browser on the computer, as a sign-in
    /// that waits for the browser does.
    pub fn open_url(&self, url: impl Into<String>) {
        (self.push)(Push::OpenUrl(url.into()));
    }

    pub fn alert(&self, title: impl Into<String>, message: impl Into<String>) {
        (self.push)(Push::Alert {
            title: title.into(),
            message: message.into(),
        });
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A hook hears every commit after it was added, in order, and none
    /// before.
    #[hegel::test(test_cases = 100)]
    fn a_hook_hears_the_turns_after_it(tc: hegel::TestCase) {
        use hegel::generators as gs;
        // Each step adds a hook (`true`) or ends a turn (`false`).
        let steps: Vec<bool> = tc.draw(gs::vecs(gs::booleans()).max_size(12));
        let hooks = TurnHooks::default();
        let heard: Arc<Mutex<Vec<(usize, String)>>> = Arc::default();
        let mut expected = Vec::new();
        let mut added = 0;
        for (n, adds) in steps.iter().enumerate() {
            if *adds {
                let (heard, hook) = (heard.clone(), added);
                hooks.on_turn(move |commit| {
                    heard.lock().unwrap().push((hook, commit.change_id.clone()))
                });
                added += 1;
            } else {
                let change_id = format!("c{n}");
                expected
                    .extend((0..added).map(|hook| (hook, change_id.clone())));
                hooks.turned(&TurnCommit {
                    change_id,
                    paths: Vec::new(),
                });
            }
        }
        assert_eq!(*heard.lock().unwrap(), expected);
    }

    /// Commit hooks hear only [`TurnHooks::committed`] calls added before
    /// them, while turn hooks hear only [`TurnHooks::turned`] calls.
    #[hegel::test(test_cases = 100)]
    fn a_commit_hook_hears_commits_and_not_turns(tc: hegel::TestCase) {
        use hegel::generators as gs;
        // 0 = add turn hook, 1 = add commit hook, 2 = turned, 3 = committed.
        let steps: Vec<u8> =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(3)).max_size(16));
        let hooks = TurnHooks::default();
        let heard_turns: Arc<Mutex<Vec<(usize, String)>>> = Arc::default();
        let heard_commits: Arc<Mutex<Vec<(usize, String)>>> = Arc::default();
        let mut expected_turns = Vec::new();
        let mut expected_commits = Vec::new();
        let mut turn_hooks = 0;
        let mut commit_hooks = 0;
        for (n, step) in steps.iter().copied().enumerate() {
            match step {
                0 => {
                    let (heard, idx) = (heard_turns.clone(), turn_hooks);
                    hooks.on_turn(move |commit| {
                        heard
                            .lock()
                            .unwrap()
                            .push((idx, commit.change_id.clone()));
                    });
                    turn_hooks += 1;
                }
                1 => {
                    let (heard, idx) = (heard_commits.clone(), commit_hooks);
                    hooks.on_commit(move |commit| {
                        heard
                            .lock()
                            .unwrap()
                            .push((idx, commit.change_id.clone()));
                    });
                    commit_hooks += 1;
                }
                2 => {
                    let change_id = format!("t{n}");
                    expected_turns.extend(
                        (0..turn_hooks).map(|idx| (idx, change_id.clone())),
                    );
                    hooks.turned(&TurnCommit {
                        change_id,
                        paths: Vec::new(),
                    });
                }
                _ => {
                    let change_id = format!("c{n}");
                    expected_commits.extend(
                        (0..commit_hooks).map(|idx| (idx, change_id.clone())),
                    );
                    hooks.committed(&TurnCommit {
                        change_id,
                        paths: vec!["a.rs".into()],
                    });
                }
            }
        }
        assert_eq!(*heard_turns.lock().unwrap(), expected_turns);
        assert_eq!(*heard_commits.lock().unwrap(), expected_commits);
    }

    fn test_host(
        services: Services,
    ) -> (
        tokio::runtime::Runtime,
        Store,
        UnscopedHostCx,
        Arc<Mutex<Vec<Push>>>,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let pushes: Arc<Mutex<Vec<Push>>> = Arc::default();
        let heard = pushes.clone();
        let cx = UnscopedHostCx::new(
            store.clone(),
            runtime.handle().clone(),
            services,
            PathBuf::from("/data/heiko"),
            Arc::new(move |push| heard.lock().unwrap().push(push)),
        );
        (runtime, store, cx, pushes)
    }

    /// A host half's settings come back as it saved them, by plugin; one
    /// with none, or with settings of another shape, reads the default;
    /// and each save asks the interface for the catalog again.
    #[hegel::test(test_cases = 50)]
    fn saved_settings_come_back_by_plugin(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let saves: Vec<(bool, Vec<u32>)> = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::booleans(),
                gs::vecs(gs::integers::<u32>()).max_size(4),
            ))
            .max_size(6),
        );
        let (_runtime, _, base, pushes) = test_host(
            Services::default()
                .with(SavedSettings::in_memory())
                .with(ConfigDir(PathBuf::from("/config/heiko"))),
        );
        let cx_a = base.scoped("a", &[]);
        let cx_b = base.scoped("b", &[]);
        let cx_c = base.scoped("c", &[]);
        let mut expected: [Vec<u32>; 2] = Default::default();
        for (second, value) in &saves {
            let cx = if *second { &cx_b } else { &cx_a };
            cx.runtime.block_on(cx.save_settings(value)).unwrap();
            expected[usize::from(*second)] = value.clone();
        }
        assert_eq!(cx_a.settings::<Vec<u32>>("a"), expected[0]);
        assert_eq!(cx_b.settings::<Vec<u32>>("b"), expected[1]);
        assert_eq!(cx_c.settings::<Vec<u32>>("c"), Vec::<u32>::new());
        // Another shape is the default, not an error.
        cx_c.runtime.block_on(cx_c.save_settings(&"text")).unwrap();
        assert_eq!(cx_c.settings::<Vec<u32>>("c"), Vec::<u32>::new());
        assert_eq!(pushes.lock().unwrap().len(), saves.len() + 1);
        assert_eq!(cx_a.config_dir(), Some(Path::new("/config/heiko")));
    }

    /// A repository's copy of a plugin's settings is its own; one that
    /// keeps none reads the plugin's.
    #[test]
    fn owner_settings_fall_back_to_the_plugin_defaults() {
        let (runtime, _, base, _) =
            test_host(Services::default().with(SavedSettings::in_memory()));
        let cx = base.scoped("a", &[]);
        runtime.block_on(cx.save_settings(&1u32)).unwrap();
        runtime
            .block_on(
                cx.save_settings_in(Scope::Owner(crate::sample::CEO), &2u32),
            )
            .unwrap();
        assert_eq!(cx.settings::<u32>("a"), 1);
        assert_eq!(
            cx.settings_in::<u32>("a", Scope::Owner(crate::sample::CEO)),
            2
        );
        assert_eq!(
            cx.settings_in::<u32>(
                "a",
                Scope::Owner(crate::agents::AgentId::allocate().scope())
            ),
            1
        );
        assert_eq!(
            cx.settings_in::<u32>("b", Scope::Owner(crate::sample::CEO)),
            0
        );
        assert!(cx.conversations().is_none());
    }
}

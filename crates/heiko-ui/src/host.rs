//! Runs real agents behind the workspace: the seams from
//! [`crate::workspace`] wired to `heiko-agent`.
//!
//! The host owns a tokio runtime beside the UI event loop. A new run starts
//! on that runtime; a task reads its events and sends them over a channel
//! the workspace drains on the UI thread. Steering and cancelling go the
//! other way through each run's [`RunControl`].
//!
//! Repositories are cloned from the forge (`heiko.forge`'s plugin), or
//! added from the person's folders: the VCS (`heiko.vcs`'s plugin) makes
//! each a checkout under `$XDG_DATA_HOME/heiko/repos`, and
//! each run gets a workspace there from the VCS ([`RunWorkspace`]) with
//! a commit per turn, so a fork starts from a turn's conversation and code. The
//! repositories heiko lists, and which the sidebar shows open, are kept in
//! `projects.json`; each run records its repository ([`RunTag`]), so past
//! runs come back from the store under theirs.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use futures_util::StreamExt;
use heiko_agent::{
    agent::{Agent, Checkpoint, Input, Prompt, RunControl},
    error::PluginError,
    event::{RunEvent, StopReason},
    limits::Limits,
    plugin::{Plugin, PluginCtx, PluginRun, RunPlan},
    tool::RunId,
};
use heiko_ai::{message::Message, model::find};
use heiko_store::{Entry, RunKind, Status, Store, TurnUsage};
use heiko_sub_agents::{
    AwaitSubAgents,
    ChildModel,
    PollSubAgents,
    RefusingAwaitSubAgents,
    RefusingNestedSubAgentTool,
    RefusingSpawn,
    Spawn,
    SteerSubAgent,
    StopSubAgent,
    SubAgents,
};
use heiko_ui_plugin::{
    HOST_RECORD,
    HostRecord,
    ProjectId,
    RepoId,
    Services,
    services::names,
    vcs::{
        Discard,
        Land,
        Landing,
        Link,
        LocalFolder,
        Newest,
        Onto,
        Open,
        Remote,
        Repository,
        RunSpec,
        RunWorkspace,
        Updated,
        WORKSPACE_PLUGIN,
    },
};
use serde::{Deserialize, Serialize};
use tokio::{runtime::Runtime, sync::mpsc};

use crate::{
    accounts::Credentials,
    catalog::{Catalog, CheckoutStatus, PluginInfo, Repo, Seam, StoreInfo},
    models::{AccessInfo, Effort, ModelChoice, ModelSettings, Models},
    pull_request::PrState,
    setup::{CloneState, RepoClone, SetupUpdate},
    update::HostUpdate,
    view::{
        BranchCode,
        ChildKind,
        CodeState,
        ContextWindow,
        DROPPED_RECORD,
        Ending,
        FileChange,
        FileKind,
        FileStat,
        HEIKO_MESSAGE_RECORD,
        LANDING_RECORD,
        LandingRecord,
        Origin,
        Picture,
        RunView,
        Stored,
    },
    workspace::{AddTo, WorkspaceEvent},
};

/// Writes `bytes` to `path` atomically via a synced owner-only sibling
/// temporary file and rename, cleaning up the temp file on failure.
pub(crate) async fn write_atomic(
    path: &Path,
    bytes: &[u8],
) -> anyhow::Result<()> {
    heiko_ai::files::write_private_async(path, bytes).await?;
    Ok(())
}

/// Writes `settings` to `path`, making its directory.
pub(crate) async fn write_settings(
    path: &Path,
    settings: &ModelSettings,
) -> anyhow::Result<()> {
    let json = serde_json::to_string_pretty(settings)?;
    write_atomic(path, json.as_bytes()).await
}

/// One file's saves, one at a time, each writing what is kept in memory
/// when its turn comes: a save that waited writes the newest state, so
/// saves never land out of order.
#[derive(Clone, Default)]
pub(crate) struct Saving(Arc<tokio::sync::Mutex<()>>);

impl Saving {
    /// Waits for the saves before it, then writes `latest()` with
    /// `write`.
    pub(crate) async fn save<T, F>(
        &self,
        latest: impl FnOnce() -> T,
        write: impl FnOnce(T) -> F,
    ) -> anyhow::Result<()>
    where
        F: std::future::Future<Output = anyhow::Result<()>>,
    {
        let _turn = self.0.lock().await;
        write(latest()).await
    }
}

/// `base` on `choice`: its model, context window, and effort (auto leaves
/// it to a plugin, such as heiko-reasoning), recording how it started
/// (`start`, whose effort is `choice`'s).
fn for_model(
    base: Agent,
    choice: &ModelChoice,
    window: Option<u64>,
    start: HostRecord,
    finding: Option<issues::Finding>,
) -> Agent {
    let mut agent = base
        .model(&choice.model)
        .context_window(window)
        .speed(choice.speed);
    if let Some(effort) = choice.effort.reasoning() {
        agent = agent.reasoning(effort);
    }
    agent.plugin(RunTag(
        HostRecord {
            effort: Some(choice.effort.label().to_owned()),
            ..start
        },
        finding,
    ))
}

/// The model and effort a sub-agent runs on: what its call asked for,
/// else its caller's. An effort the model does not take is refused;
/// the caller's, on another model that does not take it, goes to auto.
fn child_choice(
    models: &Models,
    caller: &ModelChoice,
    asked: &ChildModel,
) -> Result<ModelChoice, heiko_agent::tool::ToolError> {
    let model = asked.model.clone().unwrap_or_else(|| caller.model.clone());
    let Some(effort) = asked.effort else {
        return Ok(models.fit(ModelChoice::new(model, caller.effort)));
    };
    let effort = Effort::of(effort);
    let offered = models.efforts(&model);
    if !offered.contains(&effort) {
        let offered: Vec<&str> = offered.iter().map(|e| e.label()).collect();
        return Err(format!(
            "{model} does not take effort {}; it takes {}",
            effort.label(),
            offered.join(", ")
        )
        .into());
    }
    Ok(ModelChoice::new(model, effort))
}

pub struct Host {
    /// The agent every run starts from; each run adds its own tools.
    base: Agent,
    /// Whether `base` was given ([`Host::with_agent`], as in tests): its
    /// client is its own, so runs start whatever fills `heiko.provider`.
    given_llm: bool,
    /// A provider in place of the slot's: for tests. Shared, so what
    /// plugins were given before it was set reads it too.
    provider_override:
        Arc<std::sync::OnceLock<Arc<dyn heiko_ui_plugin::provider::Provider>>>,
    /// Values a test gives every plugin, beside the host's own
    /// ([`Host::with_service`]).
    given: Services,
    /// The tools plugins offer outside any run: an agent's polls call
    /// them (ADR 0037).
    outside_tools: heiko_ui_plugin::OutsideTools,
    /// The MCP resources plugins offer outside any run: an agent's
    /// `mcp` triggers watch them (ADR 0037).
    outside_resources: heiko_ui_plugin::OutsideResources,
    /// The repositories no person attends, which plugins say.
    unattended: heiko_ui_plugin::Unattended,
    store: Store,
    config: HostConfig,
    /// Repository slots, project list, and in-flight update status under
    /// one lock so catalog reads and repo mutations stay consistent.
    catalog_state: Arc<Mutex<repos::CatalogState>>,
    /// Per-run in-memory state (`sessions`, `working`, `drafts`, `prs`,
    /// `runs`, `unread`, `unshown`, `lanes`, `previews`, `idle`) under one lock.
    run_table: Arc<Mutex<RunTable>>,
    /// Notified whenever a run finishes ending and is removed from `runs`
    /// ([`Host::settle`]).
    settled: Arc<tokio::sync::Notify>,
    /// Held while heiko wakes a run ([`heiko_ui_plugin::RunWake`]): one
    /// wake at a time, so a second waits for the turn the first starts.
    pub(crate) waking: tokio::sync::Mutex<()>,
    /// Exact count of entries in `run_table.unshown`, updated under
    /// `run_table`'s lock so [`Host::hold_unshown`] skips the mutex on the
    /// hot streaming path whenever no new chat is awaiting its initial view.
    unshown_count: std::sync::atomic::AtomicUsize,
    /// How long a forecast waits for more changes before it starts.
    forecast_wait: std::time::Duration,
    /// Jobs the host is doing off the interface's thread, until what
    /// they did is shown.
    jobs: Arc<std::sync::atomic::AtomicUsize>,
    /// The jobs plugins started, which the host keeps past any window
    /// (ADR 0044).
    plugin_jobs: heiko_ui_plugin::Jobs,
    /// Whether `HostCx` exposes `plugin_jobs` so plugins start background
    /// periodic jobs on `HostHalf::resume`. Always `true` in production;
    /// tests that do not exercise background plugin jobs may opt out via
    /// [`Host::with_agent_no_jobs`].
    background_jobs: bool,
    /// Cancelled when the attached workspace is released or [`Host::detach`]
    /// is called, waking attached channel receivers so their `Arc<Host>`
    /// references are dropped cleanly.
    detach_token: tokio_util::sync::CancellationToken,
    /// The user's model choices, as loaded and last saved.
    settings: Arc<Mutex<ModelSettings>>,
    events: mpsc::UnboundedSender<RunEvent>,
    /// The plugins with their UI, each with its state on this host (ADR
    /// 0017).
    hosted: Vec<hosted::Hosted>,
    /// What can fill each slot once the plugins are hosted, with the
    /// person's picks (ADR 0045): `heiko.vcs` opens the repositories'
    /// checkouts ([`Host::vcs`]), `heiko.forge` is where repositories are
    /// cloned from, pushed to and opened pull requests on
    /// ([`Host::forge`]).
    slots: Arc<Mutex<heiko_ui_plugin::slots::Fills>>,
    /// A forge in place of the slot's: for tests.
    forge_override: Option<Arc<dyn heiko_ui_plugin::forge::Forge>>,
    /// Held while a run starts, and while a sweep reads what the
    /// checkouts hold and who owns it, so a sweep never takes a starting
    /// run's workspace.
    /// The saves of `projects.json`, and of the model settings, in order.
    list_saving: Saving,
    settings_saving: Saving,
    /// Every plugin's UI state, and its saves (ADR 0045).
    ui_state: Mutex<heiko_ui_plugin::UiState>,
    ui_saving: Saving,
    /// Class A causal delta-CRDT state and HLC clock, persisted in `crdt.cbor`
    /// (ADR 0072 Phase 3).
    crdt: Mutex<heiko_ui_state::class_a::PersistedClassA>,
    /// Immutable replica identity for this host (mirrors `crdt.hlc.replica()`).
    replica_id: heiko_crdt::dot::ReplicaId,
    // Durable namespace for effects from a locally installed workflow.
    effect_host: heiko_crdt::dot::ReplicaId,
    crdt_saving: Saving,
    /// Each repository's own locks, forecast counter, and sub-agents, by id
    /// (ADR 0028).
    repo_states: Mutex<HashMap<RepoId, Arc<RepoState>>>,
    /// Per-project megamerge workspace orchestration state (ADR 0078).
    project_states: Mutex<HashMap<ProjectId, Arc<megamerge::ProjectState>>>,
    /// Wakes the background coalescing megamerge refresh worker in [`Host::drive`].
    megamerge_wanted: Arc<tokio::sync::Notify>,
    /// Broadcasts authoritative [`ProjectWorkspaceSnapshot`]s to attached loops.
    megamerge_tx: tokio::sync::broadcast::Sender<
        heiko_ui_state::project_workspace::ProjectWorkspaceSnapshot,
    >,
    /// Runs/workspaces with new commits awaiting a coalesced keep-pushing pass
    /// (issue #33).
    keep_push_dirty: Arc<Mutex<pull_request::KeepPushDirty>>,
    /// Wakes the background coalescing keep-pushing worker in [`Host::drive`].
    keep_push_wanted: Arc<tokio::sync::Notify>,
    /// Broadcasts live [`crate::pull_request::PullRequest`] state transitions
    /// (partial merge, push errors, keep-pushing updates) to attached loops.
    pr_update_tx: tokio::sync::broadcast::Sender<(
        RunId,
        crate::pull_request::PullRequest,
    )>,
    /// Fast PR poll interval while checks are `Checks::Running` (issue #17).
    pr_poll_fast: std::time::Duration,
    /// Idle PR poll interval while PRs are open/draft/closed (issue #17).
    pr_poll_idle: std::time::Duration,
    /// The runs that landed and the plugins have not heard of yet, each
    /// with the repositories it landed in ([`Host::tell_landed`]).
    landed: Mutex<Vec<(RunId, Vec<String>)>>,
    /// Asks the catalog's builder for a new one ([`Host::catalog_changed`]).
    catalog_wanted: Arc<tokio::sync::Notify>,
    /// Monotonic sequence bumped on every [`Host::catalog_changed`] and
    /// matched by `catalog_done` once the rebuilt catalog is published.
    catalog_seq: std::sync::atomic::AtomicU64,
    catalog_done: std::sync::atomic::AtomicU64,
    /// The latest catalog the builder made, for the interface to show.
    catalog_feed: tokio::sync::watch::Sender<Option<Catalog>>,
    /// The step after which landings stop, as if heiko closed there: for
    /// tests ([`Host::cut_landing_after`]). Encoded via `LandingStep::to_u8`.
    cut_landing: std::sync::atomic::AtomicU8,
    /// Hears of conflicts still on a main chat after its turn.
    conflicts_hook: Option<lanes::ConflictsHook>,
    /// What plugins' host halves tell the interface, and its receiving
    /// end until [`Self::attach`] takes it.
    pushes: mpsc::UnboundedSender<heiko_ui_plugin::Push>,
    pushed: Option<mpsc::UnboundedReceiver<heiko_ui_plugin::Push>>,
    /// What woke a run ([`heiko_ui_plugin::RunWake`]), with the name of
    /// its workspace, such as a background command's end, and the
    /// receiving end until [`Self::attach`] takes it.
    wakes: mpsc::UnboundedSender<(String, heiko_ui_plugin::Wake)>,
    woken: Option<mpsc::UnboundedReceiver<(String, heiko_ui_plugin::Wake)>>,
    /// What plugins' host halves ask of the host's conversations (ADR
    /// 0037), and its receiving end until [`Self::attach`] takes it.
    asks: mpsc::UnboundedSender<conversations::Ask>,
    asked: Option<mpsc::UnboundedReceiver<conversations::Ask>>,
    /// The window as phones mirror it, which plugins are given
    /// ([`crate::mirror`]), and its window's half until attached.
    mirror: Arc<crate::mirror::Mirror>,
    /// The runs found cut off as this host started.
    interrupted: Vec<String>,
    mirrored: Option<crate::mirror::Mirrored>,
    /// Requests the host has seen, so a repeated launch or message is not sent twice.
    request_ids: Mutex<HashSet<String>>,
    /// Serializes local additions through inspection, setup, and catalog save.
    adding_local_repo: tokio::sync::Mutex<()>,
    /// Kept last so Rust drops `hosted` and other runtime-dependent fields
    /// before shutting down the Tokio runtime (field drop order is
    /// declaration order).
    runtime: OwnedRuntime,
}

/// A Tokio runtime owned by [`Host`] that shuts down in the background if
/// dropped from inside an async context (such as one of its own worker
/// threads holding the last `Arc<Host>`, or `heiko serve`'s outer
/// `runtime.block_on`), avoiding Tokio's blocking-in-async drop panic.
struct OwnedRuntime(Option<Runtime>);

impl OwnedRuntime {
    fn new(runtime: Runtime) -> Self {
        Self(Some(runtime))
    }
}

impl std::ops::Deref for OwnedRuntime {
    type Target = Runtime;

    fn deref(&self) -> &Runtime {
        self.0.as_ref().expect("runtime alive until Host drops")
    }
}

impl Drop for OwnedRuntime {
    fn drop(&mut self) {
        let Some(runtime) = self.0.take() else {
            return;
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            runtime.shutdown_background();
        } else {
            drop(runtime);
        }
    }
}

pub(crate) mod attach;
mod compare;
mod config;
mod conversations;
mod crdt;
mod driver;
mod entering;
mod forecast;
mod going;
mod history;
mod hosted;
pub mod idle;
mod instructions;
mod issues;
mod landing;
mod lanes;
mod megamerge;
pub mod megamerge_coordinator;
mod onboarding;
mod pull_request;
pub mod queue;
mod repos;
mod run_table;
pub mod shipping_coordinator;
mod startup;
mod sub_agents;
mod ui_state;
mod uploads;

pub use self::{
    attach::MirrorPublisher,
    config::{HostConfig, megamerge_workspace_name},
    driver::{
        Admission,
        CommandAnswer,
        HostChannels,
        HostEventsTx,
        HostOut,
        LocalClient,
        LocalEffectSession,
        LocalSubmission,
        ReadAnswer,
        StatusAnswer,
    },
    forecast::RepoForecast,
    history::history,
    landing::{LANDING_INTENT, LandingStep, LandingTarget},
    lanes::{ConflictsHook, DrainReport, QUEUE_PLUGIN},
    repos::NotAdded,
    run_table::Unshown,
    startup::CUT_OFF,
};
use self::{
    config::*,
    history::*,
    instructions::PluginContext,
    pull_request::*,
    repos::*,
    run_table::{RunTable, SessionRun},
};

/// How many past runs history shows.
const HISTORY: u32 = 50;

/// The agent runs start from, reaching models through whatever fills
/// `slots`' `heiko.provider` as each run opens.
fn coder(
    slots: &Arc<Mutex<heiko_ui_plugin::slots::Fills>>,
    model: &str,
) -> Agent {
    Agent::new(heiko_ui_plugin::provider::ProviderLlm::new(slots.clone()))
        .name("coder")
        .model(model)
        // No cap on turns, as in Codex and pi: compaction keeps a long
        // run going, and the person stops it. Plugins that hold a stop
        // cap themselves: the constitution by its holds, a goal by its
        // continuations.
        .limits(Limits::default().max_continuations(u32::MAX))
        // Driven by what fills `heiko.loop`, else heiko-agent's own loop.
        .with_loop(Arc::new(heiko_ui_plugin::loop_::SlotLoop::new(
            slots.clone(),
        )))
}

/// What every run's instructions start with, before the plugins' parts
/// (`HostHalf::prompt`).
const LEAD: &str = "You are heiko, a coding agent working in the user's \
    repository.";

/// What every run's instructions end with, after the plugins' parts.
const CLOSING: &str = "Be concise, and say which tests you ran.";

impl Host {
    /// Locks the host's repository/project catalog state.
    fn catalog_state(&self) -> std::sync::MutexGuard<'_, repos::CatalogState> {
        self.catalog_state.lock().expect("not poisoned")
    }

    /// Locks the host's per-run in-memory state table.
    fn run_table(&self) -> std::sync::MutexGuard<'_, RunTable> {
        self.run_table.lock().expect("not poisoned")
    }

    /// What the host knows of `run` this session.
    fn session_of(&self, run: &RunId) -> SessionRun {
        let rt = self.run_table();
        rt.get(run).map(|e| e.session.clone()).unwrap_or_default()
    }

    /// Changes what the host knows of `run` this session.
    fn session<R>(
        &self,
        run: &RunId,
        f: impl FnOnce(&mut SessionRun) -> R,
    ) -> R {
        f(&mut self.run_table().entry(run).session)
    }

    /// Opens the store and the checkout and builds the agent. Returns the
    /// receiving end of the event channel for [`Host::attach`].
    #[allow(
        clippy::disallowed_methods,
        reason = "builds the runtime, then waits on it before anything runs on it (ADR 0028)"
    )]
    pub fn new(
        config: HostConfig,
    ) -> anyhow::Result<(Self, mpsc::UnboundedReceiver<RunEvent>)> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("heiko-host")
            .build()?;
        if let Some(parent) = config.store.parent() {
            heiko_ai::files::create_private_dir(parent)?;
        }
        // What fills `heiko.store` opens it, as the person picked.
        let store = runtime.block_on(async {
            let ui = Self::load_ui_state(&config).await;
            crate::hosted::open_store(&config.store, &ui).await
        })?;
        let slots = Arc::default();
        let agent = coder(&slots, &config.default_model());
        let (mut host, events) =
            Self::without_plugins(runtime, agent, store, config);
        host.slots = slots;
        host.given_llm = false;
        host.host_plugins();
        host.runtime.block_on(host.list_kinds());
        let host = host.with_listed_repos()?;
        Ok((host, events))
    }

    /// Opens the repositories `projects.json` lists, as heiko starts, each on
    /// the host's runtime, and makes their main chats where they have
    /// none: what [`Self::new`] does, for a host built elsewhere, as in
    /// tests.
    pub fn with_listed_repos(self) -> anyhow::Result<Self> {
        // Importing clones can take a while; the window opens first.
        let listed: Vec<Listed> = self
            .catalog_state()
            .list
            .repos
            .iter()
            .filter(|listed| !listed.hidden)
            .cloned()
            .collect();
        let mut slots = Vec::new();
        for listed in &listed {
            let checkout_dir = if listed.local.is_some() {
                self.config.local_dir(&listed.id)
            } else {
                self.config.checkout_dir_of(&listed.path)
            };
            let slot = RepoSlot {
                id: listed.id.clone(),
                name: listed.name.clone(),
                remote: self.remote_of(listed),
                path: listed.path.clone(),
                checkout_dir,
                local: listed.local.clone(),
                checkout: CheckoutSlot::new(CheckoutState::Importing),
            };
            self.spawn_import(&slot);
            slots.push(slot);
        }
        self.catalog_state().repos = slots;
        Ok(self)
    }

    /// A host over an agent built elsewhere: another model, other
    /// plugins, or a scripted model in tests. It lists no repository
    /// until one is cloned, or given with [`Self::with_repository`].
    pub fn with_agent(
        runtime: Runtime,
        agent: Agent,
        store: Store,
        config: HostConfig,
    ) -> (Self, mpsc::UnboundedReceiver<RunEvent>) {
        let (mut host, events) =
            Self::without_plugins(runtime, agent, store, config);
        host.host_plugins();
        (host, events)
    }

    /// Like [`Self::with_agent`], but omits periodic background plugin jobs
    /// (such as `heiko-memory` import / `heiko-github` / `heiko-schedule`
    /// ticks) so stateful tests stay hermetic and fast.
    pub fn with_agent_no_jobs(
        runtime: Runtime,
        agent: Agent,
        store: Store,
        config: HostConfig,
    ) -> (Self, mpsc::UnboundedReceiver<RunEvent>) {
        let (mut host, events) =
            Self::without_plugins(runtime, agent, store, config);
        host.background_jobs = false;
        host.host_plugins();
        (host, events)
    }

    /// The host's current saved model settings, read directly from memory
    /// without rebuilding plugin catalogs or invoking Luau hooks.
    pub fn model_settings(&self) -> ModelSettings {
        self.settings.lock().expect("not poisoned").clone()
    }

    /// Cancels attached workspace background loops so their `Arc<Host>`
    /// references are dropped when a window or test harness tears down.
    pub fn detach(&self) {
        self.detach_token.cancel();
    }

    /// Cancels every live run and sub-agent on this host so background run
    /// tasks and their plugin threads exit promptly during teardown.
    pub fn cancel_all(&self) {
        let runs: Vec<RunId> = self
            .run_table()
            .iter()
            .filter(|(_, e)| e.turn.going().is_some())
            .map(|(id, _)| id.clone())
            .collect();
        for run in runs {
            self.cancel(&run);
        }
        for agents in self.all_sub_agents() {
            for child in agents.running() {
                agents.stop(&child);
            }
        }
    }

    /// [`Self::with_agent`] before any plugin's host state is made.
    #[allow(
        clippy::disallowed_methods,
        reason = "builds the host on its runtime before anything runs on it (ADR 0028)"
    )]
    fn without_plugins(
        runtime: Runtime,
        agent: Agent,
        store: Store,
        config: HostConfig,
    ) -> (Self, mpsc::UnboundedReceiver<RunEvent>) {
        let (events, receiver) = mpsc::unbounded_channel();
        let (pushes, pushed) = mpsc::unbounded_channel();
        let (wakes, woken) = mpsc::unbounded_channel();
        let (asks, asked) = mpsc::unbounded_channel();
        let (mirror, mirrored) = crate::mirror::Mirror::new();
        // Runs the last heiko left running were cut off as it closed: this
        // one runs none of them.
        let interrupted = match runtime.block_on(store.interrupt_running()) {
            Ok(runs) => runs,
            Err(error) => {
                eprintln!("heiko-ui: cannot mark interrupted runs: {error:#}");
                Vec::new()
            }
        };
        let (mut settings, mut list, mut ui_state, (crdt, effect_host)) =
            runtime.block_on(async {
                (
                    load_settings(&config.settings, &config.default_model())
                        .await,
                    ProjectList::load(&config.project_list).await,
                    Self::load_ui_state(&config).await,
                    Self::load_crdt(&config).await,
                )
            });
        // Project winning Class A CRDT state over legacy JSON files on boot.
        crdt.state.project_ui(&mut ui_state);
        crdt.state.project_model_settings(&mut settings);
        let mut closed_set: HashSet<RunId> = list
            .closed
            .iter()
            .map(|id| RunId(id.as_str().into()))
            .collect();
        crdt.state.project_closed(&mut closed_set);
        list.closed =
            closed_set.into_iter().map(|id| id.0.to_string()).collect();
        list.closed.sort();
        let replica_id = crdt.hlc.replica();
        let catalog_state = Arc::new(Mutex::new(repos::CatalogState {
            list,
            ..repos::CatalogState::default()
        }));
        let plugin_jobs =
            Self::plugin_jobs(&runtime, &config, &catalog_state, &pushes);
        let (megamerge_tx, _) = tokio::sync::broadcast::channel(128);
        let (pr_update_tx, _) = tokio::sync::broadcast::channel(128);
        let host = Self {
            runtime: OwnedRuntime::new(runtime),
            base: agent,
            given_llm: true,
            provider_override: Arc::default(),
            given: Services::default(),
            outside_tools: heiko_ui_plugin::OutsideTools::default(),
            outside_resources: heiko_ui_plugin::OutsideResources::default(),
            unattended: heiko_ui_plugin::Unattended::default(),
            store,
            settings: Arc::new(Mutex::new(settings)),
            config,
            catalog_state,
            run_table: Arc::default(),
            unshown_count: std::sync::atomic::AtomicUsize::new(0),
            forecast_wait: forecast::SETTLE,
            jobs: Arc::default(),
            plugin_jobs,
            background_jobs: true,
            detach_token: tokio_util::sync::CancellationToken::new(),
            settled: Arc::default(),
            waking: tokio::sync::Mutex::new(()),
            events,
            hosted: Vec::new(),
            slots: Arc::default(),
            forge_override: None,
            list_saving: Saving::default(),
            settings_saving: Saving::default(),
            ui_state: Mutex::new(ui_state),
            ui_saving: Saving::default(),
            crdt: Mutex::new(crdt),
            effect_host,
            replica_id,
            crdt_saving: Saving::default(),
            repo_states: Mutex::default(),
            project_states: Mutex::default(),
            megamerge_wanted: Arc::default(),
            megamerge_tx,
            keep_push_dirty: Arc::default(),
            keep_push_wanted: Arc::default(),
            pr_update_tx,
            pr_poll_fast: std::time::Duration::from_secs(15),
            pr_poll_idle: std::time::Duration::from_secs(60),
            landed: Mutex::default(),
            catalog_wanted: Arc::default(),
            catalog_seq: std::sync::atomic::AtomicU64::new(0),
            catalog_done: std::sync::atomic::AtomicU64::new(0),
            catalog_feed: tokio::sync::watch::Sender::new(None),
            cut_landing: std::sync::atomic::AtomicU8::new(0),
            conflicts_hook: None,
            pushes,
            pushed: Some(pushed),
            wakes,
            woken: Some(woken),
            asks,
            asked: Some(asked),
            mirror,
            mirrored: Some(mirrored),
            interrupted,
            request_ids: Mutex::default(),
            adding_local_repo: tokio::sync::Mutex::default(),
        };
        (host, receiver)
    }

    /// Claims delivery of `request`, returning false when the host already received it.
    pub fn claim_request(&self, request: &str) -> bool {
        self.request_ids
            .lock()
            .expect("not poisoned")
            .insert(request.to_owned())
    }

    /// Frees the launch `request`, which could not start, to be sent
    /// again (issue #101).
    pub(crate) fn release_request(&self, request: &str) {
        self.request_ids
            .lock()
            .expect("not poisoned")
            .remove(request);
    }

    /// Where sign-ins and keys are kept.
    pub fn credentials(&self) -> &Credentials {
        &self.config.credentials
    }

    /// Gives every plugin `value` beside the host's own services, as a
    /// value of the kernel's (`Services::with`): for tests, such as a decider
    /// to ask in place of TypeSafe's (`heiko_decide::Upstream`).
    pub fn with_service<T: Send + Sync + 'static>(mut self, value: T) -> Self {
        self.given = std::mem::take(&mut self.given).with(value);
        self
    }

    /// `services`, what a test gave ([`Host::with_service`]), and what each
    /// plugin provides now (`HostHalf::provide`).
    pub(super) fn provided(&self, services: Services) -> Services {
        let services = services.and(&self.given);
        crate::hosted::provided(&self.hosted, services)
    }

    /// Reaches models, the plan's refusals and when caches lapse through
    /// `provider`, in place of what fills `heiko.provider`: for tests.
    pub fn with_provider(
        self,
        provider: Arc<dyn heiko_ui_plugin::provider::Provider>,
    ) -> Self {
        let _ = self.provider_override.set(provider);
        self
    }

    /// Every plugin filling `heiko.provider` now (or a test's override alone).
    pub(crate) fn providers(
        &self,
    ) -> Vec<(String, Arc<dyn heiko_ui_plugin::provider::Provider>)> {
        if let Some(over) = self.provider_override.get().cloned() {
            return vec![("override".to_owned(), over)];
        }
        self.slots
            .lock()
            .expect("not poisoned")
            .all(&heiko_ui_plugin::provider::PROVIDER)
    }

    /// The primary provider: first signed-in provider, else first registered.
    pub(crate) fn provider(
        &self,
    ) -> Option<Arc<dyn heiko_ui_plugin::provider::Provider>> {
        let providers = self.providers();
        providers
            .iter()
            .find(|(_, provider)| provider.llm().is_some())
            .or_else(|| providers.first())
            .map(|(_, provider)| provider.clone())
    }

    /// The signed-in provider that owns `model`, falling back to [`Self::provider`].
    pub(crate) fn provider_for(
        &self,
        model: &str,
    ) -> Option<Arc<dyn heiko_ui_plugin::provider::Provider>> {
        let providers = self.providers();
        if !model.is_empty()
            && let Some((_, provider)) = providers
                .iter()
                .find(|(_, p)| p.llm().is_some() && p.owns_model(model))
        {
            return Some(provider.clone());
        }
        providers
            .iter()
            .find(|(_, provider)| provider.llm().is_some())
            .or_else(|| providers.first())
            .map(|(_, provider)| provider.clone())
    }

    /// The model runs use when nothing else is chosen: the one the
    /// person said (`--model`), else the coder's default among the
    /// provider's models.
    pub(crate) fn default_model(&self) -> String {
        match self.config.model.clone() {
            Some(model) => model,
            None => self.models().default_for("coder").model,
        }
    }

    /// Default [`ModelChoice`] used when starting a run without an explicit
    /// UI picker selection (e.g. plugin-initiated chats or headless mode).
    pub(crate) fn default_choice(&self) -> ModelChoice {
        let mut choice = self.models().default_for("coder");
        if let Some(model) = self.config.model.clone() {
            choice.model = model;
        }
        choice
    }

    /// Handle to the host's Tokio runtime, used by [`crate::serve`].
    pub(crate) fn runtime_handle(&self) -> tokio::runtime::Handle {
        self.runtime.handle().clone()
    }

    /// Whether runs have a model to run on now.
    pub fn signed_in(&self) -> bool {
        self.provider()
            .is_some_and(|provider| provider.llm().is_some())
    }

    /// Reaches repositories' forge through `forge`, in place of the
    /// plugin's that fills `heiko.forge`: for tests.
    pub fn with_forge(
        mut self,
        forge: Arc<dyn heiko_ui_plugin::forge::Forge>,
    ) -> Self {
        self.forge_override = Some(forge);
        self
    }

    /// The slots' fillers as they are now, with the person's picks: for
    /// what outside the host calls a slot, such as the app's notices
    /// (`heiko.notify`).
    pub fn slots(&self) -> Arc<Mutex<heiko_ui_plugin::slots::Fills>> {
        self.slots.clone()
    }

    /// What fills the `heiko.vcs` slot now.
    pub(crate) fn vcs(&self) -> Option<Arc<dyn heiko_ui_plugin::vcs::Vcs>> {
        self.slots
            .lock()
            .expect("not poisoned")
            .get(&heiko_ui_plugin::vcs::VCS)
    }

    /// What fills the `heiko.forge` slot now.
    pub(crate) fn forge(
        &self,
    ) -> Option<Arc<dyn heiko_ui_plugin::forge::Forge>> {
        self.forge_override.clone().or_else(|| {
            self.slots
                .lock()
                .expect("not poisoned")
                .get(&heiko_ui_plugin::forge::FORGE)
        })
    }

    /// Each slot some plugin can fill, with them in its order, for the
    /// Plugins screen.
    fn slot_infos(&self) -> Vec<crate::catalog::SlotInfo> {
        let slots = self.slots.lock().expect("not poisoned");
        slots
            .slots()
            .into_iter()
            .map(|slot| crate::catalog::SlotInfo {
                name: slot.to_owned(),
                candidates: slots.candidates(slot),
            })
            .collect()
    }

    /// Closes a conversation, or opens it again, for the sidebar.
    pub async fn set_closed(
        &self,
        run: &RunId,
        closed: bool,
    ) -> anyhow::Result<()> {
        self.mark_closed(run, closed)?;
        self.save_list().await
    }

    /// Keeps `run` closed or open, at once; [`Host::set_closed`] saves
    /// it too.
    pub fn mark_closed(&self, run: &RunId, closed: bool) -> anyhow::Result<()> {
        let mut cat = self.catalog_state();
        let list = &mut cat.list;
        list.closed.retain(|id| **id != *run.0);
        if closed {
            list.closed.push(run.0.to_string());
        }
        drop(cat);
        if closed {
            let mut rt = self.run_table();
            rt.close_ui(run);
            self.unshown_count
                .store(rt.unshown_len(), std::sync::atomic::Ordering::Release);
            let states = self.project_states.lock().expect("not poisoned");
            for st in states.values() {
                let mut qr = st.queued_route.lock().expect("not poisoned");
                if qr.clear_if_target(run) {
                    *st.last_notice.lock().expect("not poisoned") = Some(
                        "Target run closed before queued changes applied; your changes remain in Workspace."
                            .to_owned(),
                    );
                }
            }
        }
        self.notify_all_project_megamerges();
        Ok(())
    }

    /// Writes `projects.json` as the list is kept now (ADR 0028).
    pub(super) async fn save_list(&self) -> anyhow::Result<()> {
        let path = self.config.project_list.clone();
        self.list_saving
            .save(
                || self.catalog_state().list.clone(),
                async move |list| list.save(&path).await,
            )
            .await
    }

    /// Writes the model settings as they are kept now (ADR 0028).
    pub(super) async fn persist_settings(&self) -> anyhow::Result<()> {
        let path = self.config.settings.clone();
        self.settings_saving
            .save(
                || self.settings.lock().expect("not poisoned").clone(),
                async move |settings| write_settings(&path, &settings).await,
            )
            .await
    }

    /// `plugin`'s records for `run`, along its fork chain, as stored.
    pub async fn plugin_records(
        &self,
        run: &RunId,
        plugin: &str,
    ) -> Vec<serde_json::Value> {
        self.store
            .records(&run.0, plugin)
            .await
            .unwrap_or_default()
            .iter()
            .filter_map(|body| serde_json::from_str(body).ok())
            .collect()
    }

    /// Waits for a run whose `RunEnd` went by to finish: storing its
    /// outcome and its plugins' finishing, which may call a model and
    /// take longer than any fixed wait; or a sub-agent's work to be
    /// checked. The marks that say so go with the run, so the wait ends
    /// with it. A run still working is not waited on.
    async fn settle(&self, run: &RunId) {
        loop {
            // Register the waiter before inspecting `self.runs` so a
            // removal right after the check cannot miss the wakeup.
            let notified = self.settled.notified();
            let run_ending = matches!(
                self.run_table()
                    .get(run)
                    .and_then(|entry| entry.turn.going()),
                Some(going) if going.is_ending()
            );
            if run_ending {
                notified.await;
                continue;
            }
            if self.settle_sub_agent(run).await {
                continue;
            }
            return;
        }
    }

    /// Whether the host is still doing something it was asked, or that
    /// a run's end set off: a landing, a forecast, an update.
    pub fn busy(&self) -> bool {
        self.jobs.load(std::sync::atomic::Ordering::SeqCst) > 0
    }

    /// Counts a job as begun, until the guard is dropped.
    pub(crate) fn job(&self) -> Job {
        self.jobs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Job(self.jobs.clone())
    }

    /// Takes `run` for a resume about to start a turn, or says it is
    /// still going.
    fn claim(&self, run: &RunId) -> anyhow::Result<Claim> {
        let number = going::number();
        let claimed = !self.sub_agent_running(run)
            && self.run_table().entry(run).turn.claim(number);
        if !claimed {
            anyhow::bail!("The run is still going; steer it instead");
        }
        Ok(Claim {
            run_table: self.run_table.clone(),
            run: run.clone(),
            number,
        })
    }

    pub fn is_running(&self, run: &RunId) -> bool {
        self.run_table()
            .get(run)
            .is_some_and(|entry| entry.turn.going().is_some())
            || self.sub_agent_running(run)
    }

    /// The directory holding per-run project workspaces (`<data>/runs`).
    pub(super) fn runs_dir(&self) -> PathBuf {
        self.config.runs_dir()
    }

    /// The interactive directory `Open terminal` and `Open in editor`
    /// target for `project`'s always-on megamerge workspace (ADR 0078 §1):
    /// `<data>/projects/<id>/workspace/<repo>` for a 1-repository project,
    /// `<data>/projects/<id>/workspace` when 2+ active repositories are
    /// listed, or `None` when `project` is unlisted or has 0 active
    /// repositories.
    pub fn project_interactive_dir(
        &self,
        project: &ProjectId,
    ) -> Option<PathBuf> {
        let repo_names: Vec<String> = {
            let cat = self.catalog_state();
            if !cat.list.lists(project) {
                return None;
            }
            cat.list
                .repos_of(project)
                .into_iter()
                .map(|listed| listed.name.clone())
                .collect()
        };
        self.config.project_interactive_dir(project, &repo_names)
    }

    /// Active top-level (`RunKind::Root`) runs belonging to `project`, in
    /// deterministic creation (`RunId`) order: runs stored as `Root` that
    /// have not ended (`ending` is `None` in SQLite and in computed plugin
    /// endings) and are not closed in `CatalogState.list.closed` (ADR 0078
    /// §2).
    pub async fn active_project_root_runs(
        &self,
        project: &ProjectId,
    ) -> anyhow::Result<Vec<RunId>> {
        if project.as_str().is_empty() {
            return Ok(Vec::new());
        }
        let (closed, repo_projects, listed): (
            HashSet<String>,
            HashMap<RepoId, ProjectId>,
            HashSet<String>,
        ) = {
            let cat = self.catalog_state();
            let closed = cat.list.closed.iter().cloned().collect();
            let mut repo_projects = HashMap::new();
            for proj in &cat.list.projects {
                for repo_id in &proj.repos {
                    repo_projects.insert(repo_id.clone(), proj.id.clone());
                }
            }
            let listed =
                cat.repos.iter().map(|slot| slot.id.0.to_string()).collect();
            (closed, repo_projects, listed)
        };
        let tags = stored_tags(&self.store).await?;
        let computed_endings = endings(&self.store, Some(&listed)).await?;
        let records = self.store.retained_runs().await?;
        let mut active = Vec::new();
        for record in records {
            if record.kind != RunKind::Root
                || record.ending.is_some()
                || computed_endings.contains_key(&record.id)
                || closed.contains(&record.id)
            {
                continue;
            }
            let run_id = RunId(record.id.as_str().into());
            let belongs = match tags.get(&record.id) {
                Some(tag) if !tag.project.as_str().is_empty() => {
                    &tag.project == project
                }
                Some(tag) => tag
                    .repos
                    .first()
                    .and_then(|repo_id| repo_projects.get(repo_id))
                    .is_some_and(|owner| owner == project),
                None => self
                    .session_of(&run_id)
                    .repo
                    .as_deref()
                    .and_then(|repo_name| self.project_of(repo_name))
                    .is_some_and(|owner| &owner == project),
            };
            if belongs {
                active.push(run_id);
            }
        }
        Ok(active)
    }

    /// The workspace `run` works in, if it started in this session.
    pub async fn workspace(&self, run: &RunId) -> Option<PathBuf> {
        let name = self.session_of(run).workspace?;
        Some(self.runs_dir().join(&name))
    }

    /// What the workspace shows beyond runs: the agent's plugins and the
    /// store.
    pub async fn catalog(&self) -> Catalog {
        let mut plugins = vec![PluginInfo {
            name: "workspace".into(),
            description: "Gives each run an isolated workspace and a commit \
                          per turn so you can fork from any step."
                .into(),
            reach: heiko_ui_plugin::Reach {
                seams: vec![Seam::Start],
                ..Default::default()
            },
            page: None,
            group: heiko_ui_plugin::Group::Environment,
            note: None,
            entries: Vec::new(),
            settings: false,
            ui: false,
            rewrites_keep_transcript: false,
            accent: None,
        }];
        let source = self.access_label();
        let (slots, list, updating, last_update) = {
            let cat = self.catalog_state();
            (
                cat.repos.clone(),
                cat.list.clone(),
                cat.updating.first().cloned(),
                cat.last_update.clone(),
            )
        };
        // An import going on shows first, then an update, then a failed
        // import.
        let importing = slots.iter().find(|slot| {
            matches!(slot.checkout.peek(), CheckoutState::Importing)
        });
        let failed = slots.iter().find(|slot| {
            matches!(slot.checkout.peek(), CheckoutState::Failed(_))
        });
        let checkout = match (importing, updating, failed) {
            (Some(slot), _, _) => CheckoutStatus::Importing(slot.name.clone()),
            (None, Some(name), _) => CheckoutStatus::Updating(name),
            (None, None, Some(slot)) => {
                CheckoutStatus::Failed(slot.name.clone())
            }
            (None, None, None) => CheckoutStatus::Unknown,
        };
        // In the list's order, which adding a repository again keeps.
        // A removed repository is among them, marked: History names it.
        let mut repos: Vec<Repo> = Vec::new();
        for listed in &list.repos {
            let slot = slots.iter().find(|slot| slot.name == listed.name);
            if slot.is_none() && !listed.hidden {
                continue;
            }
            let Ok(mut repo) = self.repo_entry(&listed.name) else {
                continue;
            };
            if let Some(slot) = slot.filter(|_| !listed.hidden) {
                if let Some(repository) = slot.checkout.ready() {
                    repo.trunk = repository.trunk_name().await.ok();
                }
                repo.open_prs = self.open_pr_count(&listed.name);
                repo.model = self.conversation_model(slot).await;
            }
            repos.push(repo);
        }
        // The projects, in the switcher's order, each with what plugins
        // keep for it. A removed one is among them, marked; one with no
        // repository too (ADR 0076).
        let mut projects = Vec::new();
        for listed in &list.projects {
            let mut project = self.project_entry(&listed.id).await;
            project
                .repos
                .retain(|id| repos.iter().any(|repo| &repo.id == id));
            projects.push(project);
        }
        // The plugins with their UI, with their data and settings.
        let (registered, plugin_data, plugin_settings) =
            self.registered_catalog().await;
        plugins.extend(registered);
        // The person: their account on the forge, else their user on
        // this machine.
        let signed_in = match self.forge() {
            Some(forge) => forge.signed_in().await,
            None => None,
        };
        let person = signed_in
            .clone()
            .or_else(|| std::env::var("USER").ok())
            .or_else(|| std::env::var("LOGNAME").ok())
            .unwrap_or_default();
        let mut catalog = Catalog {
            person,
            plugin_data,
            plugin_settings,
            project_plugin_settings: self.project_plugin_settings(),
            agent: "coder".into(),
            agent_source: Some(source.to_owned()),
            plugins,
            projects,
            repos,
            open_projects: list.open,
            closed_runs: list
                .closed
                .iter()
                .map(|id| RunId(id.as_str().into()))
                .collect(),
            store: StoreInfo {
                path: self.config.store.display().to_string(),
                size: tokio::fs::metadata(&self.config.store)
                    .await
                    .map(|meta| format!("{:.1} MB", meta.len() as f64 / 1e6))
                    .unwrap_or_default(),
                sample_query: "select agent, sum(input_tokens + \
                               output_tokens) from runs group by agent"
                    .into(),
            },
            pull_requests: signed_in.is_some(),
            forge: self.forge().map(|forge| forge.name().to_owned()),
            slots: self.slot_infos(),
            checkout,
            update: last_update,
            models: self.models(),
            jobs: self.plugin_jobs.running(),
        };
        let host = self.replica_id().to_string();
        let services = self.provided(Services::default());
        let shared_graphs =
            match heiko_ui_plugin::client_services::port(&services) {
                Ok(port) => port.shared_graphs(host.clone()).await,
                Err(_) => Vec::new(),
            };
        catalog.set_shared_client_graphs(&host, shared_graphs);
        catalog
    }

    /// The agent for one run, with its tools on the run's workspace, and
    /// the workspace's name.
    ///
    /// `main`: the run is its repository's main chat, which commits on
    /// trunk and alone gets `spawn` and `wait`, as runs nest one level (ADR
    /// 0016).
    ///
    /// `others` are the repositories of its project the run was allowed
    /// into before (ADR 0075): it gets a workspace of the same name in
    /// each.
    ///
    /// `finding` says its issue once the host or, as it works, the
    /// plugins know it, for a run that has none yet (ADR 0075).
    #[allow(
        clippy::too_many_arguments,
        reason = "one run's whole making, in one place"
    )]
    async fn agent_for_run(
        &self,
        choice: &ModelChoice,
        repo: &RepoSlot,
        name: String,
        resolving: bool,
        others: &[RepoSlot],
        finding: Option<issues::Finding>,
        _permit: &repos::RepoPermit<'_>,
    ) -> anyhow::Result<entering::Built> {
        if !self.given_llm && !self.signed_in() {
            anyhow::bail!(
                "heiko has no model plan to run on. Sign in to a provider on \
                 the Models screen and try again."
            );
        }
        let kind = heiko_ui_plugin::RunKind::Chat;
        let registered = self.registered(repo).await;
        // Open the repository's shared artifact store once so both `Agent`'s
        // symbolic I/O (RLM Choice #1 + CLM zero-loss archival) and `codemode`
        // operate on the same `art:<id>` handles.
        let artifacts_dir = self.repo_ctx(repo).dir.join("artifacts");
        let artifacts = tokio::task::spawn_blocking(move || {
            heiko_artifacts::Bytes::new(
                artifacts_dir,
                heiko_artifacts::Quotas::default(),
            )
        })
        .await??;
        let clm_notice = "Your live working transcript is mirrored at \
            `.heiko/context.md` (system instructions remain outside it). \
            You may inspect, prune, or condense `.heiko/context.md` directly \
            with file tools or scripts; edits are validated and synced at \
            turn end (supports `role=notes` for working ledgers).";
        let base_instructions = {
            let existing = registered.instructions(kind);
            if existing.trim().is_empty() {
                clm_notice.to_owned()
            } else {
                format!("{existing}\n\n{clm_notice}")
            }
        };
        // What hangs on the model: its effort, context window, and
        // provider label. A sub-agent can run on another model than its
        // caller.
        let for_model = {
            let base = self.base.clone().instructions(base_instructions);
            let models = self.models();
            let mut record = self.record_for(&repo.name);
            record
                .repos
                .extend(others.iter().map(|other| other.id.clone()));
            let symbolic_io = heiko_agent::symbolic_io::SymbolicIoConfig::new(
                artifacts.clone(),
            );
            move |choice: &ModelChoice,
                  workspace: &dyn RunWorkspace,
                  finding: Option<issues::Finding>| {
                let window = models
                    .find(&choice.model)
                    .map(|option| option.context)
                    .or_else(|| find(&choice.model).map(|m| m.context_window));
                let start = HostRecord {
                    access: Some(
                        models.provider_label_for(&choice.model).to_owned(),
                    ),
                    workspace: Some(workspace.dir().display().to_string()),
                    ..record.clone()
                };
                for_model(base.clone(), choice, window, start, finding)
                    .context_mirror_dir(workspace.dir())
                    .symbolic_io(symbolic_io.clone())
                    .plugin(
                        heiko_agent::context_rewind::ContextRewindPlugin::new(),
                    )
            }
        };
        let repository = repo.repository().await?;
        let notes = self.vcs().ok_or_else(no_vcs)?.spawn_notes();
        // A run and its sub-agents work the same way, each in its own
        // workspace: `spawn`, the plugins' tools, then the VCS's parts,
        // then what plugins add, which hear each turn's commit. Every run
        // declares the same tools, in the same order, so each reads the
        // others' prompt cache (ADR 0022): sub-agents do not nest, so
        // theirs `spawn` refuses, as the VCS's landing tool does on the
        // runs that do not propose their landing (ADR 0014).
        let home_ws = repository
            .run_workspace(RunSpec {
                name: name.clone(),
                kind,
            })
            .await?;
        home_ws.set_home_name(&repo.name);
        let mut mounted = vec![(self.repo_ctx(repo), home_ws.dir())];
        let mut mounts = vec![(repo.name.clone(), home_ws.dir())];
        for other in others {
            let entered = other
                .repository()
                .await?
                .run_workspace(RunSpec {
                    name: name.clone(),
                    kind,
                })
                .await?;
            home_ws
                .enter(&other.id.0, &other.name, entered.clone())
                .await?;
            mounted.push((self.repo_ctx(other), entered.dir()));
            mounts.push((other.name.clone(), entered.dir()));
        }
        let home_dir = home_ws.dir();
        let workspace: Arc<dyn RunWorkspace> = {
            let root = self.runs_dir().join(&name);
            Arc::new(entering::ProjectWorkspace::new(root, home_ws, &mounts)?)
        };
        if let Some(proj) = self.project_of(&repo.name) {
            self.attach_root_commit_hook(&proj, workspace.as_ref());
        }
        self.attach_keep_push_commit_hook(name.clone(), workspace.as_ref());
        // How the run's commands start: through what the plugins give
        // them, an environment. An agent's commands run only in its
        // sandbox: without one, its runs have no commands (ADR 0037).
        let agent_repo = self
            .config
            .kind_of(&repo.path)
            .is_some_and(|(_, kind)| kind.sandboxed);
        let commands = match self.launcher_of(repo).await {
            // A command at the project workspace's root starts as one in
            // its first repository's mount would (ADR 0076).
            Some(launcher) => heiko_ui_plugin::RunCommands::Through(Arc::new(
                entering::MountedLauncher {
                    inner: launcher,
                    root: workspace.dir(),
                    home: home_dir,
                },
            )),
            None if agent_repo => heiko_ui_plugin::RunCommands::Off,
            None => heiko_ui_plugin::RunCommands::Direct,
        };
        // What a run's workspace offers its plugins: the turn hooks, its
        // directory, how its commands start, and what wakes it.
        let home_ctx = self.repo_ctx(repo);
        let services_of =
            move |workspace: &dyn RunWorkspace,
                  wake: Option<heiko_ui_plugin::RunWake>,
                  repos: Option<heiko_ui_plugin::RunRepos>| {
                // A sub-agent keeps to its caller's home.
                let repos = repos.unwrap_or_else(|| {
                    heiko_ui_plugin::RunRepos::mounted([(
                        home_ctx.clone(),
                        workspace.dir(),
                    )])
                });
                let mut services = Services::default()
                    .offer(names::TURN_HOOKS, workspace.turns())
                    .offer(
                        names::WORKSPACE_DIR,
                        heiko_ui_plugin::WorkspaceDir(workspace.dir()),
                    )
                    .offer(names::ARTIFACTS, artifacts.clone())
                    .offer(names::RUN_REPOS, repos)
                    .offer(names::RUN_COMMANDS, commands.clone());
                if agent_repo {
                    services = services
                        .offer(names::AGENT_REPO, heiko_ui_plugin::AgentRepo);
                }
                if let Some(wake) = wake {
                    services = services.offer(names::RUN_WAKE, wake);
                }
                if let Some(reader) = workspace.tree_reader() {
                    services = services.offer(names::REPO_TREE, reader);
                }
                services
            };
        let repos = heiko_ui_plugin::RunRepos::mounted(mounted);
        // Its own issue is recorded once the run has one
        // ([`Host::name_issue`]).
        let agent = for_model(choice, workspace.as_ref(), finding);
        let offered = self.models();
        let models: Vec<String> = offered
            .options
            .iter()
            .map(|model| model.id.clone())
            .collect();
        // Any non-sub-agent run (top-level or forked) can spawn sub-agents
        // (ADR 0076); sub-agents still get RefusingSpawn so they cannot nest.
        let sub_policy = self.sub_agent_policy();
        let agents = self.sub_agents_of(&repo.id);
        let child_services = services_of.clone();
        let registered_for_spawn = registered.clone();
        let caller = choice.clone();
        let offered = offered.clone();
        let refused = models.clone();
        let child_notes = notes.clone();
        let child_policy = sub_policy.clone();
        let child_project_note = entering::project_note(&repos);
        let parent_workspace_dir = workspace.dir();
        let spawn = Spawn::with_policy(
            workspace.clone(),
            agents.clone(),
            &notes,
            &models,
            &sub_policy,
            move |child, asked| {
                let choice = match child_choice(&offered, &caller, asked) {
                    Ok(choice) => choice,
                    Err(error) => {
                        return Box::pin(std::future::ready(Err(error)));
                    }
                };
                let agent = for_model(&choice, child.as_ref(), None)
                    .crew_mirror_dir(parent_workspace_dir.clone())
                    .tool(RefusingSpawn::with_policy(
                        &child_notes,
                        &refused,
                        &child_policy,
                    ))
                    .tool(RefusingAwaitSubAgents::with_policy(&child_policy))
                    .tool(RefusingNestedSubAgentTool::poll(&child_policy))
                    .tool(RefusingNestedSubAgentTool::steer(&child_policy))
                    .tool(RefusingNestedSubAgentTool::stop(&child_policy));
                // A sub-agent is not woken: it ends and lands.
                let services = child_services(child.as_ref(), None, None);
                let registered = registered_for_spawn.clone();
                let child_project_note = child_project_note.clone();
                Box::pin(async move {
                    let kind = heiko_ui_plugin::RunKind::SubAgent;
                    let built = async {
                        let run = registered.run(kind, &choice, services, &[]);
                        let agent = registered
                            .on_workspace(agent, child.as_ref(), &run)
                            .await?;
                        let agent = registered.with_context(agent, kind, None);
                        let agent = match child_project_note {
                            Some(note) => agent
                                .plugin(instructions::ExtraInstructions(note)),
                            None => agent,
                        };
                        registered.agent_plugins(agent, &run).await
                    };
                    built.await.map_err(|error| format!("{error:#}").into())
                })
            },
        );
        let agent = agent
            .tool(spawn)
            .tool(AwaitSubAgents::new(agents.clone()))
            .tool(PollSubAgents::new(agents.clone()))
            .tool(SteerSubAgent::new(agents.clone()))
            .tool(StopSubAgent::new(agents));
        // heiko's turn resolving a landing's conflicts stops only once
        // they are resolved, or after one more try (ADR 0024).
        let hold = resolving.then(|| lanes::ResolveHold {
            workspace: workspace.clone(),
        });
        // What wakes the run with heiko's message, as a command it left
        // running ends: a turn of it, by its workspace's name.
        let wake = {
            let (wakes, workspace) = (self.wakes.clone(), name.clone());
            heiko_ui_plugin::RunWake(Arc::new(move |wake| {
                let _ = wakes.send((workspace.clone(), wake));
            }))
        };
        let services =
            services_of(workspace.as_ref(), Some(wake), Some(repos.clone()));
        let entered: Vec<heiko_ui_plugin::RepoCtx> =
            others.iter().map(|other| self.repo_ctx(other)).collect();
        let run = registered.run(kind, choice, services, &entered);
        let agent = registered
            .on_workspace(agent, workspace.as_ref(), &run)
            .await?;
        let agent = match hold {
            Some(hold) => agent.plugin(hold),
            None => agent,
        };
        let agent = registered.with_context(agent, kind, None);
        let agent = match entering::project_note(&repos) {
            Some(note) => agent.plugin(instructions::ExtraInstructions(note)),
            None => agent,
        };
        let agent = registered.agent_plugins(agent, &run).await?;
        Ok(entering::Built {
            agent,
            workspace: name,
            others: others.iter().map(|other| other.name.clone()).collect(),
        })
    }

    /// Starts a top-level chat in `repo`, which must be listed, with
    /// every repository of its project mounted, each on its trunk (ADR
    /// 0076). Returns the chat's view, ready to be pushed into the
    /// workspace before its first event arrives. The chat starts on no
    /// issue (ADR 0075).
    pub async fn start(
        &self,
        prompt: impl Into<Prompt>,
        choice: &ModelChoice,
        repo: &str,
    ) -> anyhow::Result<RunView> {
        self.start_on(prompt, choice, repo, None).await
    }

    /// Starts a run in `project` (ADR 0076): mounts all repositories of
    /// `project` side-by-side in `<runs>/<ws>/<repo>/`, or runs in a plain
    /// workspace when `project` has 0 repositories.
    pub async fn start_in_project(
        &self,
        prompt: impl Into<Prompt>,
        choice: &ModelChoice,
        project: &ProjectId,
        issue: Option<String>,
    ) -> anyhow::Result<RunView> {
        let prompt = prompt.into();
        let first_repo = {
            let cat = self.catalog_state();
            let list = &cat.list;
            anyhow::ensure!(
                list.lists(project),
                "No project {}",
                project.as_str()
            );
            list.repos_of(project)
                .into_iter()
                .next()
                .map(|listed| listed.name.clone())
        };
        if let Some(id) = &issue {
            self.ensure_issue_in(project, id).await?;
        }
        if let Some(repo) = first_repo {
            return self.start_on(prompt, choice, &repo, issue).await;
        }
        self.start_zero_repo(prompt, choice, project, issue).await
    }

    /// Starts a run in a 0-repository project using a plain directory
    /// workspace with no VCS plugins (ADR 0076).
    async fn start_zero_repo(
        &self,
        prompt: Prompt,
        choice: &ModelChoice,
        project: &ProjectId,
        issue: Option<String>,
    ) -> anyhow::Result<RunView> {
        self.keep_uploads(&prompt.images).await;
        let choice = &self.models().fit(choice.clone());
        let name = workspace_name(&branch_slug(&prompt.text));
        let (agent, tracked) =
            self.zero_repo_agent(choice, project, name, issue.clone())?;
        let running = agent.start(
            Input::new(&prompt.text).images(prompt.images.clone()),
            &self.store,
        );
        {
            let mut rt = self.run_table();
            rt.entry(&running.id()).unshown = Some(Vec::new());
            self.unshown_count
                .store(rt.unshown_len(), std::sync::atomic::Ordering::Release);
        }
        let (id, mut started) = self.track(running, tracked, choice, "");
        if let Err(error) = started.stored().await {
            self.take_unshown(&id);
            return Err(error);
        }
        let mut view = RunView::new(
            id,
            crate::titles::placeholder(&prompt.text),
            "coder",
            &choice.model,
        )
        .started("just now");
        view.project = project.clone();
        view.repos = Vec::new();
        view.issue = issue;
        view.push_user(prompt.text.clone());
        Ok(view)
    }

    /// The agent for a run of the 0-repository project `project`, in the
    /// plain workspace `name` (ADR 0076), and what the host keeps of it.
    fn zero_repo_agent(
        &self,
        choice: &ModelChoice,
        project: &ProjectId,
        name: String,
        issue: Option<String>,
    ) -> anyhow::Result<(Agent, entering::Tracked)> {
        let workspace: Arc<dyn RunWorkspace> = Arc::new(
            entering::PlainWorkspace::new(self.runs_dir(), name.clone())?,
        );
        let models = self.models();
        let window = models
            .find(&choice.model)
            .map(|option| option.context)
            .or_else(|| find(&choice.model).map(|m| m.context_window));
        let start = HostRecord {
            project: project.clone(),
            repos: Vec::new(),
            effort: choice
                .effort
                .reasoning()
                .map(|effort| effort.as_str().to_owned()),
            access: Some(models.provider_label_for(&choice.model).to_owned()),
            workspace: Some(workspace.dir().display().to_string()),
            issue,
        };
        let agent = for_model(self.base.clone(), choice, window, start, None);
        let tracked = entering::Tracked {
            workspace: name,
            others: Vec::new(),
        };
        Ok((agent, tracked))
    }

    /// The project of `run` when it is a run of a 0-repository project
    /// (ADR 0076), and the plain workspace it works in, by name.
    async fn zero_repo_of(&self, run: &RunId) -> Option<(ProjectId, String)> {
        let start = stored_start(&self.store, &run.0).await?;
        if !start.repos.is_empty() || start.project.as_str().is_empty() {
            return None;
        }
        let name = start
            .workspace
            .as_deref()
            .and_then(|dir| Path::new(dir).file_name())
            .map(|name| name.to_string_lossy().into_owned())?;
        Some((start.project, name))
    }

    /// Starts a top-level (`RunKind::Root`) run on `repo` and all sibling
    /// repositories of its project (ADR 0076), with no synthetic `"main"`
    /// parent run.
    pub async fn start_on(
        &self,
        prompt: impl Into<Prompt>,
        choice: &ModelChoice,
        repo: &str,
        issue: Option<String>,
    ) -> anyhow::Result<RunView> {
        let prompt = prompt.into();
        let repo = self
            .slot(repo)
            .ok_or_else(|| anyhow::anyhow!("No repository {repo}"))?;
        self.keep_uploads(&prompt.images).await;
        let state = self.repo_state(&repo.id);
        let starting = state.lock_lifecycle().await;
        let choice = &self.models().fit(choice.clone());
        let name = workspace_name(&branch_slug(&prompt.text));
        let others: Vec<RepoSlot> = self
            .project_ctx_of(&repo)
            .repos
            .into_iter()
            .filter(|other| other.id != repo.id)
            .filter_map(|other| self.slot(&other.name))
            .collect();
        let (naming, named) = issues::Naming::new();
        let finding = issues::Finding {
            named: Some(named),
            asker: self.asker(&repo),
        };
        let built = self
            .agent_for_run(
                choice,
                &repo,
                name,
                false,
                &others,
                Some(finding),
                &starting,
            )
            .await?;
        let running = built.agent.start(
            Input::new(&prompt.text).images(prompt.images.clone()),
            &self.store,
        );
        {
            let mut rt = self.run_table();
            rt.entry(&running.id()).unshown = Some(Vec::new());
            self.unshown_count
                .store(rt.unshown_len(), std::sync::atomic::Ordering::Release);
        }
        let (id, mut started) =
            self.track(running, built.tracked(), choice, &repo.name);
        drop(starting);
        if let Err(error) = started.stored().await {
            self.take_unshown(&id);
            return Err(error);
        }
        naming.say(
            self.name_issue(&id, &repo, issues::On::Issue(issue), &prompt.text)
                .await,
        );
        let starting_records = self
            .starting(&self.run_ctx(
                heiko_ui_plugin::RunKind::Chat,
                &repo,
                choice,
                &others,
            ))
            .await;
        let mut view = self.view(id, &prompt, &repo).await;
        for hosted in &self.hosted {
            let name = hosted.plugin.name();
            let records: Vec<serde_json::Value> = starting_records
                .iter()
                .filter(|(plugin, _)| plugin == name)
                .map(|(_, body)| body.clone())
                .collect();
            if !records.is_empty() {
                view.restate(name, &records);
            }
        }
        if let Some(proj) = self.project_of(&repo.name) {
            self.notify_project_megamerge(&proj);
        }
        Ok(view)
    }

    /// Forks `run` after `turn` (its latest turn when `None`): any
    /// non-sub-agent run (top-level or forked) can be forked (ADR 0076).
    pub async fn fork(
        &self,
        run: &RunId,
        turn: Option<u32>,
        prompt: impl Into<Prompt>,
        choice: &ModelChoice,
    ) -> anyhow::Result<RunView> {
        let prompt = prompt.into();
        let repo = self.slot_of_run(run).await?;
        if self.is_sub_agent(run)
            || matches!(
                self.store.run(&run.0).await?.map(|record| record.kind),
                Some(heiko_store::RunKind::Subagent { .. })
            )
        {
            anyhow::bail!("A sub-agent cannot be forked");
        }
        self.refuse_fork_of(run).await?;
        let (source, seq, link) = self
            .fork_point(run, turn)
            .await?
            .ok_or_else(|| match turn {
                Some(turn) => {
                    anyhow::anyhow!("Turn {turn} has no commit to fork from")
                }
                None => anyhow::anyhow!(
                    "The run has no finished turn to fork from yet"
                ),
            })?;
        let on = issues::On::ForkOf(run.clone());
        self.fork_at(&repo, source, seq, link.turn, &prompt, choice, on)
            .await
    }

    /// Starts a run on `prompt` that continues `source` from its entry
    /// `seq`, after its turn `turn`, in a workspace of its own in `repo`,
    /// on the issue `on` says.
    #[allow(
        clippy::too_many_arguments,
        reason = "where a fork starts, and on what"
    )]
    async fn fork_at(
        &self,
        repo: &RepoSlot,
        source: RunId,
        seq: i64,
        turn: u32,
        prompt: &Prompt,
        choice: &ModelChoice,
        on: issues::On,
    ) -> anyhow::Result<RunView> {
        self.keep_uploads(&prompt.images).await;
        let state = self.repo_state(&repo.id);
        let starting = state.lock_lifecycle().await;
        // No model named takes the default; an effort the model does not
        // take falls back to auto.
        let choice = &self.models().fit(choice.clone());
        // Named after what it was asked, so the workspace says what it is
        // for.
        let name = workspace_name(&branch_slug(&prompt.text));
        // Mount all other listed repositories of the project beside `repo`
        // (ADR 0076).
        let others: Vec<RepoSlot> = self
            .project_ctx_of(repo)
            .repos
            .into_iter()
            .filter(|other| other.id != repo.id)
            .filter_map(|other| self.slot(&other.name))
            .collect();
        let (naming, named) = issues::Naming::new();
        let finding = issues::Finding {
            named: Some(named),
            asker: self.asker(repo),
        };
        let built = self
            .agent_for_run(
                choice,
                repo,
                name,
                false,
                &others,
                Some(finding),
                &starting,
            )
            .await?;
        let forked = built
            .agent
            .fork(&Checkpoint::at(source.clone(), seq))
            .after_turn(turn)
            .start(
                Input::new(&prompt.text).images(prompt.images.clone()),
                &self.store,
            );
        // The interface holds its events until it has its view, which
        // comes once the message is stored ([`Host::take_unshown`]).
        {
            let mut rt = self.run_table();
            rt.entry(&forked.id()).unshown = Some(Vec::new());
            self.unshown_count
                .store(rt.unshown_len(), std::sync::atomic::Ordering::Release);
        }
        let (id, mut started) =
            self.track(forked, built.tracked(), choice, &repo.name);
        // It started: a landing may go on while its first turn stores
        // what it was asked.
        drop(starting);
        if let Err(error) = started.stored().await {
            self.take_unshown(&id);
            return Err(error);
        }
        // Its issue, now that it is stored: the one it was started on,
        // its parent's, or a new one (ADR 0075).
        naming.say(self.name_issue(&id, repo, on, &prompt.text).await);
        // What each plugin's state is as the fork inherits it: a goal set
        // in the main chat, which heiko-goal goes on checking; then what it
        // says as the fork starts.
        let starting = self
            .starting(&self.run_ctx(
                heiko_ui_plugin::RunKind::Chat,
                repo,
                choice,
                &[],
            ))
            .await;
        let mut inherited: Vec<(String, Vec<serde_json::Value>)> = Vec::new();
        for hosted in &self.hosted {
            let name = hosted.plugin.name();
            let mut records = self.plugin_records_at(&source, seq, name).await;
            records.extend(
                starting
                    .iter()
                    .filter(|(plugin, _)| plugin == name)
                    .map(|(_, body)| body.clone()),
            );
            inherited.push((name.to_owned(), records));
        }
        let mut view = self
            .view(id, prompt, repo)
            .await
            .with_origin(Origin::Fork { from: source, turn });
        for (plugin, records) in inherited {
            view.restate(&plugin, &records);
        }
        Ok(view)
    }

    /// `plugin`'s records a fork of `source` at `seq` inherits: along
    /// `source`'s chain, without what `source` stored after `seq`.
    async fn plugin_records_at(
        &self,
        source: &RunId,
        seq: i64,
        plugin: &str,
    ) -> Vec<serde_json::Value> {
        let all = self.plugin_records(source, plugin).await;
        let after = self
            .store
            .plugin_entries(&source.0, plugin)
            .await
            .unwrap_or_default()
            .iter()
            .filter(|(at, _)| *at > seq)
            .count();
        let keep = all.len().saturating_sub(after);
        all.into_iter().take(keep).collect()
    }

    /// Where forking `run` after `turn` starts: the run that took the
    /// turn, which for a turn a fork inherited is an ancestor, with the
    /// `seq` and link of that turn.
    async fn fork_point(
        &self,
        run: &RunId,
        turn: Option<u32>,
    ) -> anyhow::Result<Option<(RunId, i64, Link)>> {
        let mut run = run.clone();
        loop {
            if let Some((seq, link)) = self.link(&run, turn).await? {
                return Ok(Some((run, seq, link)));
            }
            if turn.is_none() {
                return Ok(None);
            }
            let record = self.store.run(&run.0).await?;
            match record.map(|record| record.kind) {
                Some(RunKind::Fork { parent, .. }) => {
                    run = RunId(parent.into());
                }
                _ => return Ok(None),
            }
        }
    }

    /// Goes on with `run`, a finished chat, on `prompt`: the same run,
    /// in the same workspace, on `choice`. Its events carry on in the
    /// view the workspace already has.
    pub async fn resume(
        &self,
        run: &RunId,
        prompt: impl Into<Prompt>,
        choice: &ModelChoice,
    ) -> anyhow::Result<()> {
        self.resume_as(run, prompt.into(), choice, Resumer::Person)
            .await
    }

    /// [`Host::resume`] with a message of heiko's, not the person's (a
    /// report, an agent's events, a run cut off): a stored run shows it
    /// as heiko's, as the live one does.
    pub async fn resume_by_heiko(
        &self,
        run: &RunId,
        prompt: &str,
        choice: &ModelChoice,
    ) -> anyhow::Result<()> {
        self.resume_as(run, Prompt::new(prompt), choice, Resumer::Heiko)
            .await
    }

    /// Stores that the message heiko is about to send `run` with `prompt`
    /// is heiko's, and, when `ended` says so, that it tells of a call's
    /// later end: history draws that end in the call's row and the
    /// message nowhere. With no `prompt` it stores only the end, which a
    /// call reported to the model already. Stored before the run reads
    /// it, as the run stores the message once it reads it.
    pub async fn record_heiko_message(
        &self,
        run: &RunId,
        prompt: Option<&str>,
        ended: Option<&heiko_ui_plugin::LaterEnd>,
    ) -> anyhow::Result<()> {
        let mut body = serde_json::Map::new();
        if let Some(prompt) = prompt {
            body.insert("prompt".into(), prompt.into());
        }
        if let Some(ended) = ended {
            body.insert("ended".into(), serde_json::to_value(ended)?);
        }
        self.store
            .append_turn(
                &run.0,
                &[Entry::Plugin {
                    plugin: HEIKO_MESSAGE_RECORD.to_owned(),
                    body: serde_json::Value::Object(body).to_string(),
                }],
                TurnUsage::default(),
            )
            .await?;
        Ok(())
    }

    /// [`Host::resume_by_heiko`] with the message's record stored already
    /// ([`Host::record_heiko_message`]).
    pub async fn resume_recorded(
        &self,
        run: &RunId,
        prompt: &str,
        choice: &ModelChoice,
    ) -> anyhow::Result<()> {
        self.resume_as(run, Prompt::new(prompt), choice, Resumer::Recorded)
            .await
    }

    /// [`Host::resume`], by `resumer`.
    async fn resume_as(
        &self,
        run: &RunId,
        prompt: Prompt,
        choice: &ModelChoice,
        resumer: Resumer,
    ) -> anyhow::Result<()> {
        let resolving = resumer == Resumer::Resolving;
        self.keep_uploads(&prompt.images).await;
        // A run whose `RunEnd` already went by may still be finishing its
        // teardown in `self.runs`; wait for it to settle before checking
        // whether it is still running.
        self.settle(run).await;
        // Held until its turn starts: another resume of the run, here
        // in the meantime, is refused rather than starting a second.
        let _claim = self.claim(run)?;
        self.refuse_ended(run).await?;
        // Its message is heiko's: the record says so before the turn
        // stores it.
        if matches!(resumer, Resumer::Heiko | Resumer::Resolving) {
            self.record_heiko_message(run, Some(&prompt.text), None)
                .await?;
        }
        // It goes on from its transcript as an idle compaction left it.
        self.stop_compacting(run).await;
        // A run of a project with no repository goes on in its plain
        // workspace (ADR 0076).
        if let Some((project, name)) = self.zero_repo_of(run).await {
            let choice = &self.models().fit(choice.clone());
            let issue = self.issue_of(run).await;
            let (agent, tracked) =
                self.zero_repo_agent(choice, &project, name, issue.clone())?;
            let resumed = agent.resume(run).start(
                Input::new(prompt.text).images(prompt.images),
                &self.store,
            );
            let (_, mut started) = self.track(resumed, tracked, choice, "");
            self.session(run, |session| session.issue = issue);
            started.stored().await?;
            return Ok(());
        }
        let repo = self.slot_of_run(run).await?;
        let state = self.repo_state(&repo.id);
        let starting = state.lock_lifecycle().await;
        // The workspace its last turn worked in, which still has its
        // files.
        let known = self.session_of(run).workspace;
        // A run cut off in its first turn has no link yet: the workspace
        // it recorded as it started.
        let workspace = match known {
            Some(name) => Some(name),
            None => match self.link(run, None).await? {
                Some((_, link)) => Some(link.workspace),
                None => self.started_in(run).await,
            },
        };
        // No model named takes the default; an effort the model does not
        // take falls back to auto.
        let choice = &self.models().fit(choice.clone());
        // A run without a workspace yet gets one, named after the
        // message.
        let workspace = workspace
            .unwrap_or_else(|| workspace_name(&branch_slug(&prompt.text)));
        // The repositories it was allowed into before, which it still
        // works in.
        let others = self.others_of(run, &repo).await;
        // A run that goes on keeps the issue it has. One that has none
        // yet asks the plugins for it as each of its steps ends, until
        // its agent opened one.
        let issue = self.issue_of(run).await;
        let finding = issue.is_none().then(|| issues::Finding {
            named: None,
            asker: self.asker(&repo),
        });
        let built = self
            .agent_for_run(
                choice, &repo, workspace, resolving, &others, finding,
                &starting,
            )
            .await?;
        let resumed = built
            .agent
            .resume(run)
            .start(Input::new(prompt.text).images(prompt.images), &self.store);
        let (_, mut started) =
            self.track(resumed, built.tracked(), choice, &repo.name);
        self.session(run, |session| session.issue = issue);
        drop(starting);
        started.stored().await?;
        // Nothing lands on a run while it works.
        if self.has_lane(run) {
            self.main_started(run).await;
        }
        Ok(())
    }

    /// The name of the workspace `run` recorded as it started, if it
    /// did and it is still there.
    async fn started_in(&self, run: &RunId) -> Option<String> {
        let dir = stored_start(&self.store, &run.0).await?.workspace?;
        let dir = Path::new(&dir);
        tokio::fs::metadata(dir.join(".jj"))
            .await
            .is_ok_and(|meta| meta.is_dir())
            .then(|| dir.file_name())
            .flatten()
            .map(|name| name.to_string_lossy().into_owned())
    }

    /// The link of `turn` in `run` (the latest when `None`), with the
    /// `seq` to fork at.
    async fn link(
        &self,
        run: &RunId,
        turn: Option<u32>,
    ) -> anyhow::Result<Option<(i64, Link)>> {
        let entries =
            self.store.plugin_entries(&run.0, WORKSPACE_PLUGIN).await?;
        let mut links = entries.iter().filter_map(|(seq, body)| {
            landing::home_link(body).map(|link| (*seq, link))
        });
        Ok(match turn {
            Some(turn) => links.find(|(_, link)| link.turn == turn),
            None => links.next_back(),
        })
    }

    /// `run`'s title: the one a model wrote, or until then the
    /// placeholder for the words it started with.
    pub(crate) async fn title_of(&self, run: &RunId) -> anyhow::Result<String> {
        let written = self
            .store
            .run(&run.0)
            .await?
            .and_then(|record| record.title);
        match written {
            Some(title) => Ok(title),
            None => {
                if let Some(title) = self.sub_agent_title(run) {
                    return Ok(title);
                }
                Ok(crate::titles::placeholder(&self.stored_prompt(run).await?))
            }
        }
    }

    /// The words `run` was started with, from the store.
    async fn stored_prompt(&self, run: &RunId) -> anyhow::Result<String> {
        first_prompt(&self.store, &run.0).await
    }

    /// Runs `future` on the host's runtime and waits for it: for tests,
    /// which are synchronous. `clippy.toml` keeps everything else from
    /// calling it (ADR 0028).
    #[allow(
        clippy::disallowed_methods,
        reason = "the tests' way onto the host's runtime (ADR 0028)"
    )]
    pub fn block_on<F: std::future::Future>(&self, future: F) -> F::Output {
        self.runtime.block_on(future)
    }

    /// What the catalog lists changed: the host builds a new one on its
    /// runtime and pushes it to the interface (ADR 0028). Changes that
    /// come together make one build.
    pub fn catalog_changed(&self) {
        self.catalog_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.catalog_wanted.notify_one();
    }

    /// Whether a requested catalog rebuild has not finished publishing yet.
    pub fn catalog_pending(&self) -> bool {
        self.catalog_seq.load(std::sync::atomic::Ordering::SeqCst)
            != self.catalog_done.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Starts the catalog's builder, which makes one whenever it is
    /// asked, and pushes it to the receivers it returns. It stops once
    /// the host is gone.
    pub(super) fn follow_catalog(
        self: &Arc<Self>,
    ) -> tokio::sync::watch::Receiver<Option<Catalog>> {
        let receiver = self.catalog_feed.subscribe();
        let (wanted, host) =
            (self.catalog_wanted.clone(), Arc::downgrade(self));
        self.runtime.spawn(async move {
            loop {
                wanted.notified().await;
                let Some(host) = host.upgrade() else {
                    return;
                };
                let target =
                    host.catalog_seq.load(std::sync::atomic::Ordering::SeqCst);
                let catalog = host.catalog().await;
                host.catalog_feed.send_replace(Some(catalog));
                host.catalog_done
                    .store(target, std::sync::atomic::Ordering::SeqCst);
            }
        });
        self.catalog_changed();
        receiver
    }

    /// Retrieves installed client layouts for this process's desktop UI.
    pub fn installed_client_presentations(
        &self,
    ) -> Vec<heiko_ui_plugin::client_services::InstalledPresentation> {
        let services = self.provided(heiko_ui_plugin::Services::default());
        heiko_ui_plugin::client_services::port(&services)
            .map(|port| port.installed_presentations())
            .unwrap_or_default()
    }

    pub fn approved_client_release_builds(
        &self,
    ) -> Vec<heiko_ui_plugin::client_services::ReleaseBuild> {
        let services = self.provided(heiko_ui_plugin::Services::default());
        heiko_ui_plugin::client_services::port(&services)
            .map(|port| port.release_builds())
            .unwrap_or_default()
    }

    pub async fn publish_installed_client_release(
        &self,
        reviewed: heiko_ui_plugin::client_services::ReleaseBuild,
    ) -> Result<
        heiko_ui_client::release::Notice,
        heiko_ui_plugin::client_services::Error,
    > {
        let services = self.provided(heiko_ui_plugin::Services::default());
        heiko_ui_plugin::client_services::port(&services)?
            .publish_installed_release(self.replica_id().to_string(), reviewed)
            .await
    }

    pub fn watch_installed_client_read(
        &self,
        origin: &heiko_ui_plugin::client_services::Origin,
        read: &heiko_ui_plugin::client_services::Read,
    ) -> Option<tokio::sync::watch::Receiver<()>> {
        use heiko_ui_plugin::client_services;
        if !self.accepts_installed_origin(origin) {
            return None;
        }
        let services = self.provided(heiko_ui_plugin::Services::default());
        client_services::port(&services)
            .ok()?
            .watch_installed_read(origin, read)
    }

    fn accepts_installed_origin(
        &self,
        origin: &heiko_ui_plugin::client_services::Origin,
    ) -> bool {
        origin.principal
            == heiko_ui_plugin::client_services::INSTALLED_PRINCIPAL
            && (origin.host == self.replica_id().to_string()
                || origin.host == self.effect_host.to_string())
    }

    pub fn watch_cached_client_read(
        &self,
        origin: &heiko_ui_plugin::client_services::Origin,
        read: &heiko_ui_plugin::client_services::Read,
    ) -> Option<tokio::sync::watch::Receiver<()>> {
        if origin.host != self.replica_id().to_string() {
            return None;
        }
        let services = self.provided(heiko_ui_plugin::Services::default());
        heiko_ui_plugin::client_services::port(&services)
            .ok()?
            .watch_read(origin, read)
    }

    pub async fn read_cached_client(
        &self,
        origin: heiko_ui_plugin::client_services::Origin,
        call: heiko_ui_plugin::client_services::Read,
    ) -> heiko_ui_client::read::ReadState {
        self.read_desktop_client(origin, call, false).await
    }

    pub async fn read_installed_client(
        &self,
        origin: heiko_ui_plugin::client_services::Origin,
        call: heiko_ui_plugin::client_services::Read,
    ) -> heiko_ui_client::read::ReadState {
        self.read_desktop_client(origin, call, true).await
    }

    async fn read_desktop_client(
        &self,
        origin: heiko_ui_plugin::client_services::Origin,
        call: heiko_ui_plugin::client_services::Read,
        installed: bool,
    ) -> heiko_ui_client::read::ReadState {
        use heiko_ui_client::read::{Failure, ReadState};
        use heiko_ui_plugin::client_services::{self, Error};
        if (installed && !self.accepts_installed_origin(&origin))
            || (!installed && origin.host != self.replica_id().to_string())
        {
            return ReadState::Denied;
        }
        let services = self.provided(heiko_ui_plugin::Services::default());
        let Ok(port) = client_services::port(&services) else {
            return ReadState::Unavailable;
        };
        let result = if installed {
            port.read_installed(origin, call).await
        } else {
            port.read(origin, call).await
        };
        match result {
            Ok(page) => ReadState::Ready(page),
            Err(Error::Denied) => ReadState::Denied,
            Err(Error::Overflow { limit }) => {
                ReadState::Error(Failure::Overflow { limit })
            }
            Err(Error::RefreshRequired) => {
                ReadState::Error(Failure::RefreshRequired)
            }
            Err(_) => ReadState::Unavailable,
        }
    }

    /// The catalog now, for the process's entry point to open its window
    /// with, before the interface runs.
    #[allow(
        clippy::disallowed_methods,
        reason = "the process's entry point, before the interface runs (ADR 0028)"
    )]
    pub fn catalog_now(&self) -> Catalog {
        self.runtime.block_on(self.catalog())
    }

    /// Runs `job`'s future on the host's runtime (ADR 0028): what the
    /// interface asks of the host, which it awaits without blocking.
    pub fn spawn<T, F>(
        self: &Arc<Self>,
        job: impl FnOnce(Arc<Host>) -> F,
    ) -> tokio::task::JoinHandle<T>
    where
        T: Send + 'static,
        F: std::future::Future<Output = T> + Send + 'static,
    {
        self.runtime.spawn(job(self.clone()))
    }

    /// Keeps how late the runtime wakes a task that asked for ten
    /// milliseconds, as `host lag` (`heiko-perf`): it grows when the
    /// runtime's threads are all busy.
    pub fn measure_lag(&self) {
        self.runtime.spawn(async {
            let every = std::time::Duration::from_millis(10);
            loop {
                let asked = std::time::Instant::now();
                tokio::time::sleep(every).await;
                heiko_perf::record(
                    "thread",
                    "host lag",
                    asked.elapsed().saturating_sub(every),
                );
            }
        });
    }

    /// Waits for `future` while the host is being built, before anything
    /// runs on its runtime.
    #[allow(
        clippy::disallowed_methods,
        reason = "building the host: nothing runs on its runtime yet (ADR 0028)"
    )]
    pub(super) fn setting_up<F: std::future::Future>(
        &self,
        future: F,
    ) -> F::Output {
        self.runtime.block_on(future)
    }

    /// Follows a started run: its control, its workspace, and a task
    /// that forwards its events. The caller awaits [`Started::stored`]
    /// before it answers.
    fn track(
        &self,
        mut run: heiko_agent::agent::Run,
        built: entering::Tracked,
        choice: &ModelChoice,
        repo: &str,
    ) -> (RunId, Started) {
        let id = run.id();
        let turn = going::number();
        {
            let mut rt = self.run_table();
            let entry = rt.entry(&id);
            // A run that goes on keeps the issue it has.
            let issue = entry.session.issue.take();
            entry.session = SessionRun {
                repo: Some(repo.to_owned()),
                others: built.others,
                workspace: Some(built.workspace),
                choice: Some(choice.clone()),
                issue,
            };
            entry.turn.start(turn, run.control());
        }
        let events = self.events.clone();
        let pushes = self.pushes.clone();
        let run_table = self.run_table.clone();
        let settled = self.settled.clone();
        let (stored, on_stored) = tokio::sync::oneshot::channel();
        let mut stored = Some(stored);
        self.runtime.spawn(async move {
            let id = run.id();
            let mut ended_sent = false;
            {
                let mut stream = run.events();
                while let Some(event) = stream.next().await {
                    // A turn starts once the message it reads is stored.
                    if let RunEvent::TurnStart { run, .. } = &event
                        && *run == id
                        && let Some(stored) = stored.take()
                    {
                        let _ = stored.send(Ok(()));
                    }
                    // Its end goes by before its outcome is stored: it
                    // stops in a moment (`Host::settle`).
                    match &event {
                        RunEvent::RunEnd { run, .. } if *run == id => {
                            ended_sent = true;
                            if let Some(entry) = run_table
                                .lock()
                                .expect("not poisoned")
                                .get_mut(&id)
                            {
                                entry.turn.end(turn);
                            }
                        }
                        RunEvent::TurnEnd { run, usage, .. } if *run == id => {
                            Host::turn_ended(&run_table, &id, usage);
                        }
                        _ => {}
                    }
                    if events.send(event).is_err() {
                        break;
                    }
                }
            }
            // The outcome is stored by the run; the events said it all,
            // but what its last request went with.
            let outcome = run.outcome().await;
            // It ended before its first turn stored anything: its caller
            // hears so, and why when it failed, as a plugin that cannot
            // check the run fails it.
            if let Some(stored) = stored.take() {
                let why = outcome.as_ref().err().map(ToString::to_string);
                let _ = stored.send(Err(why));
            }
            match outcome {
                Ok(outcome) => {
                    for (plugin, body) in outcome.finish_reports {
                        let _ = pushes.send(heiko_ui_plugin::Push::Record {
                            run: id.clone(),
                            plugin: plugin.to_string(),
                            body,
                        });
                    }
                    Host::run_ended(&run_table, &id, outcome.request);
                }
                Err(error) => {
                    eprintln!("heiko-ui: run {} failed: {error}", id.0);
                    if !ended_sent {
                        let _ = events.send(RunEvent::RunEnd {
                            run: id.clone(),
                            parent: None,
                            stop: heiko_agent::event::StopReason::Error(
                                error.to_string(),
                            ),
                            cost: 0.0,
                        });
                    }
                }
            }
            // Only this turn: a resume may have started the next one
            // since its end went by.
            if let Some(entry) =
                run_table.lock().expect("not poisoned").get_mut(&id)
            {
                entry.turn.finish(turn);
            }
            settled.notify_waiters();
        });
        (id, Started(Some(on_stored)))
    }

    async fn view(
        &self,
        id: RunId,
        prompt: &Prompt,
        repo: &RepoSlot,
    ) -> RunView {
        let choice = self.session_of(&id).choice.unwrap_or_else(|| {
            ModelChoice::new(self.default_model(), Effort::Medium)
        });
        let mut view = RunView::new(
            id,
            crate::titles::placeholder(&prompt.text),
            "coder",
            &choice.model,
        )
        .started("just now");
        let record = self.record_for(&repo.name);
        view.project = record.project;
        view.repos = record.repos;
        view.issue = self.session_of(&view.id).issue;
        // A run that goes on shows where it works by now.
        for other in self.session_of(&view.id).others {
            if let Some(slot) = self.slot(&other)
                && !view.repos.contains(&slot.id)
            {
                view.repos.push(slot.id);
            }
        }
        if !prompt.text.trim().is_empty() {
            view.push_user(prompt.text.clone());
        }
        view.push_pictures(prompt.images.iter().map(Picture::of).collect());
        // What plugins say as it starts.
        let run =
            self.run_ctx(heiko_ui_plugin::RunKind::Chat, repo, &choice, &[]);
        for (plugin, body) in self.starting(&run).await {
            view.fold(&plugin, &body);
        }
        let models = self.models();
        let window = models
            .find(&choice.model)
            .map(|option| option.context)
            .or_else(|| find(&choice.model).map(|model| model.context_window));
        view.context = ContextWindow {
            window,
            ..ContextWindow::default()
        };
        let workspace = self.session_of(&view.id).workspace;
        let dir = workspace
            .as_ref()
            .map(|name| self.runs_dir().join(name).display().to_string());
        view.plugins = Vec::new();
        view.set_base_plan(
            &choice.model,
            choice.effort.label(),
            models.provider_label_for(&choice.model),
            dir.as_deref().or(workspace.as_ref().map(|_| "")),
        );
        view
    }

    /// Steers `run` with `text` if it is going: it reads it before its
    /// next turn. One that is not goes on with the message instead
    /// ([`Host::resume`]), except a sub-agent, which never goes on (ADR
    /// 0026): what it would have read goes to its main chat, whose work
    /// it is now. A chat that landed or was dropped is refused: it takes
    /// no more messages.
    pub async fn steer(
        &self,
        run: &RunId,
        prompt: impl Into<Prompt>,
    ) -> anyhow::Result<Delivery> {
        let prompt = prompt.into();
        self.refuse_ended(run).await?;
        // A run whose end went by reads nothing more.
        self.settle(run).await;
        // Only a run still working reads what it is steered with.
        let control = self
            .run_table()
            .get(run)
            .and_then(|e| e.turn.going())
            .and_then(Going::steerable)
            .cloned();
        let Some(control) = control.or_else(|| self.sub_agent_control(run))
        else {
            if !self.is_sub_agent(run) {
                return Ok(Delivery::GoOn);
            }
            let caller = self.parent_of(run).await?;
            let unread = [prompt.text.clone()];
            let sub_agents::Forwarded { text, steered } =
                Box::pin(self.forward_unread(&caller, run, &unread)).await?;
            return Ok(Delivery::ToCaller {
                caller,
                text,
                steered,
            });
        };
        self.keep_uploads(&prompt.images).await;
        let mut table = self.run_table();
        table.entry(run).unread.push(prompt.clone());
        control.steer(prompt);
        Ok(Delivery::Steered)
    }

    /// Decides whether `WorkspaceEvent::Say` should execute immediately or
    /// queue behind an in-flight resume/burst for `run`.
    ///
    /// Returns `true` if the caller should proceed with `steer`/`resume`, or
    /// `false` if `(prompt, model)` was enqueued to run sequentially once the
    /// active turn finishes.
    pub(super) fn begin_or_queue_say(
        &self,
        run: &RunId,
        prompt: Prompt,
        model: ModelChoice,
    ) -> bool {
        let mut rt = self.run_table();
        let entry = rt.entry(run);
        let is_running = entry.turn.going().is_some();
        entry.follow_up.begin_or_queue(is_running, prompt, model)
    }

    /// Marks the startup phase of a `Say`-initiated resume as finished.
    pub(super) fn finish_starting_say(&self, run: &RunId) {
        if let Some(entry) = self.run_table().get_mut(run) {
            entry.follow_up.finish_starting();
        }
    }

    /// Pops the next queued sequential follow-up for `run`, marking `run` as
    /// starting again so any further burst messages queue behind it.
    pub(super) fn take_next_follow_up(
        &self,
        run: &RunId,
    ) -> Option<(Prompt, ModelChoice)> {
        self.run_table().get_mut(run)?.follow_up.take_next()
    }

    /// Drops any pending follow-ups for `run` (e.g., on user cancellation or
    /// resume failure).
    pub(super) fn clear_follow_ups(&self, run: &RunId) -> Vec<Prompt> {
        let mut dropped = Vec::new();
        if let Some(entry) = self.run_table().get_mut(run) {
            while let Some((prompt, _)) = entry.follow_up.take_next() {
                dropped.push(prompt);
            }
            entry.follow_up.clear();
        }
        dropped
    }

    /// `run` read `text` it was steered with: the message, with its images.
    pub fn steer_read(&self, run: &RunId, text: &str) -> Option<Prompt> {
        self.steer_read_request(run, text, None)
    }

    pub(super) fn steer_read_request(
        &self,
        run: &RunId,
        text: &str,
        request: Option<&str>,
    ) -> Option<Prompt> {
        let mut rt = self.run_table();
        let prompts = &mut rt.get_mut(run)?.unread;
        let at = prompts.iter().position(|unread| {
            unread.request.as_deref() == request && unread.text == text
        })?;
        Some(prompts.remove(at))
    }

    /// What `run`, which stopped, was steered with and never read.
    pub fn take_unread(&self, run: &RunId) -> Vec<Prompt> {
        self.run_table()
            .get_mut(run)
            .map(|entry| std::mem::take(&mut entry.unread))
            .unwrap_or_default()
    }

    /// The model `run` last ran on.
    /// The run working in the workspace called `workspace`.
    pub fn run_in(&self, workspace: &str) -> Option<RunId> {
        self.run_table()
            .iter()
            .find(|(_, entry)| {
                entry.session.workspace.as_deref() == Some(workspace)
            })
            .map(|(run, _)| run.clone())
    }

    pub fn choice_of(&self, run: &RunId) -> ModelChoice {
        self.session_of(run).choice.unwrap_or_else(|| {
            ModelChoice::new(self.default_model(), Effort::Medium)
        })
    }

    /// How `run` ended for good, if it did: landed on its parent, or
    /// dropped. Such a chat takes no more messages.
    /// Whether `run` takes a message now: it is stored, and it neither
    /// landed nor was dropped.
    pub async fn wakeable(&self, run: &RunId) -> anyhow::Result<bool> {
        if self.store.run(&run.0).await?.is_none() {
            return Ok(false);
        }
        Ok(self.ending_of(run).await?.is_none())
    }

    pub async fn ending_of(
        &self,
        run: &RunId,
    ) -> anyhow::Result<Option<Ending>> {
        let listed = self.listed_repo_ids();
        stored_ending(&self.store, &run.0, Some(&listed)).await
    }

    /// Persists `run`'s terminal [`Ending`] directly on the `runs.ending`
    /// column so future checks are O(1) lookups without scanning plugin
    /// entries.
    pub(super) async fn record_ending(
        &self,
        run: &RunId,
        ending: &Ending,
    ) -> anyhow::Result<()> {
        let encoded = serde_json::to_string(ending)?;
        self.store.set_ending(&run.0, &encoded).await?;
        Ok(())
    }

    /// Fails, saying why, when `run` landed or was dropped: going on
    /// would rebuild its workspace and a new head, `refs/heiko/runs/<run>`,
    /// that nothing lands.
    async fn refuse_ended(&self, run: &RunId) -> anyhow::Result<()> {
        match self.ending_of(run).await? {
            // One that works in several repositories and landed in
            // some has no workspace left there to go on in.
            None => {
                let several = stored_start(&self.store, &run.0)
                    .await
                    .is_some_and(|start| start.repos.len() > 1);
                if several
                    && !history::stored_landings(&self.store, &run.0)
                        .await?
                        .is_empty()
                {
                    anyhow::bail!(
                        "This chat landed in some of its repositories, so \
                         it no longer takes messages. Land it in the \
                         others, or drop what is left."
                    );
                }
                Ok(())
            }
            Some(Ending::Landed { on, .. }) => {
                let on = self.title_of(&on).await?;
                anyhow::bail!(
                    "This chat landed on {on}, so it no longer takes \
                     messages. Its work is on {on}: start a new chat from it."
                )
            }
            Some(Ending::Merged { .. }) => anyhow::bail!(
                "This chat's pull requests merged, so it no longer takes \
                 messages. Start a new run."
            ),
            Some(Ending::Dropped) => anyhow::bail!(
                "This chat was dropped, so it no longer takes messages. \
                 Start a new chat from main."
            ),
        }
    }

    /// Keeps `event` for the interface until it has the view of the new
    /// chat it is about ([`Host::take_unshown`]): whether it kept it.
    pub fn hold_unshown(&self, event: &RunEvent) -> bool {
        if self
            .unshown_count
            .load(std::sync::atomic::Ordering::Acquire)
            == 0
        {
            return false;
        }
        let mut rt = self.run_table();
        match rt.get_mut(event.run()).and_then(|e| e.unshown.as_mut()) {
            Some(held) => {
                held.push(Unshown::Event(event.clone()));
                true
            }
            None => false,
        }
    }

    /// Keeps a plugin record for the interface until it has the view of
    /// the new chat it is about ([`Host::take_unshown`]): whether it kept it.
    pub fn hold_unshown_record(
        &self,
        run: &RunId,
        plugin: &str,
        body: &serde_json::Value,
    ) -> bool {
        if self
            .unshown_count
            .load(std::sync::atomic::Ordering::Acquire)
            == 0
        {
            return false;
        }
        let mut rt = self.run_table();
        match rt.get_mut(run).and_then(|e| e.unshown.as_mut()) {
            Some(held) => {
                held.push(Unshown::PluginRecord {
                    run: run.clone(),
                    plugin: plugin.to_owned(),
                    body: body.clone(),
                });
                true
            }
            None => false,
        }
    }

    /// The interface has the view of the new chat `run`: what it said
    /// before, in order, and nothing is held for it any more.
    pub fn take_unshown(&self, run: &RunId) -> Vec<Unshown> {
        let mut rt = self.run_table();
        let items = rt
            .get_mut(run)
            .and_then(|e| e.unshown.take())
            .unwrap_or_default();
        self.unshown_count
            .store(rt.unshown_len(), std::sync::atomic::Ordering::Release);
        items
    }

    /// Stops `run`: one of the host's, or a sub-agent going on.
    pub fn cancel(&self, run: &RunId) {
        if let Some(going) =
            self.run_table().get(run).and_then(|e| e.turn.going())
        {
            going.control().cancel();
            return;
        }
        self.stop_sub_agent(run);
    }
}

/// A run going on in this session ([`going::Run`]).
pub(crate) type Going = going::Run<RunControl>;

/// Who has a run of this session ([`going::Turn`]).
pub(crate) type Turn = going::Turn<RunControl>;

/// A resume's hold on a run until it starts its turn
/// ([`going::Turn::claim`]): dropped without a turn started, it lets the
/// run go.
struct Claim {
    run_table: Arc<Mutex<RunTable>>,
    run: RunId,
    number: u64,
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(entry) = self
            .run_table
            .lock()
            .expect("not poisoned")
            .get_mut(&self.run)
        {
            entry.turn.release(self.number);
        }
    }
}

/// A run [`Host::track`] follows, until it stored what it was asked.
pub(crate) struct Started(
    Option<tokio::sync::oneshot::Receiver<Result<(), Option<String>>>>,
);

impl Started {
    /// Waits for the run to store the message it started on, as its first
    /// turn starts: the person's message is kept from then on, whatever
    /// happens to heiko. Fails when the run ended before it could.
    async fn stored(&mut self) -> anyhow::Result<()> {
        let Some(stored) = self.0.take() else {
            return Ok(());
        };
        match stored.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(Some(why))) => {
                anyhow::bail!("The chat did not start: {why}")
            }
            _ => anyhow::bail!(
                "The message could not be stored, so the chat did not take it"
            ),
        }
    }
}

/// Where a message to a run went ([`Host::steer`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    /// The run is going: it reads the message before its next turn.
    Steered,
    /// The run stopped: it goes on with the message ([`Host::resume`]).
    GoOn,
    /// The run is a sub-agent that ended before reading it: the run
    /// that called it got `text`, which quotes it. Steered into the
    /// caller's turn, or, when it was idle, for a turn to start with.
    ToCaller {
        caller: RunId,
        text: String,
        steered: bool,
    },
}

/// A branch name's words from the prompt: its first four, or its
/// goal's, lowercase and joined by dashes. The prompt is lowercased
/// before it is split, as a letter can lowercase to more than a letter
/// (`İ` to an `i` and a combining dot).
pub fn branch_slug(prompt: &str) -> String {
    let read = crate::plugins::read_prompt(prompt);
    let prompt = read.as_deref().unwrap_or(prompt).to_lowercase();
    let words: Vec<&str> = prompt
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(4)
        .collect();
    if words.is_empty() {
        "untitled".into()
    } else {
        words.join("-")
    }
}

/// A job the host is doing, counted by [`Host::busy`] until dropped.
pub struct Job(Arc<std::sync::atomic::AtomicUsize>);

impl Drop for Job {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository at `/home/p/<name>`, from the forge.
    fn a_listed(name: &str) -> PathBuf {
        PathBuf::from(format!("/home/p/{name}"))
    }

    /// Every repository is in exactly one project, and each project names
    /// only repositories the list has, none twice (0-repo projects are
    /// allowed per ADR 0076).
    fn assert_one_project_each(list: &ProjectList) {
        for listed in &list.repos {
            let owners: Vec<&ListedProject> = list
                .projects
                .iter()
                .filter(|project| project.repos.contains(&listed.id))
                .collect();
            assert_eq!(
                owners.len(),
                1,
                "{} is in {} projects: {list:#?}",
                listed.name,
                owners.len()
            );
        }
        for project in &list.projects {
            let mut seen = HashSet::new();
            for id in &project.repos {
                assert!(seen.insert(id), "{} names {id} twice", project.name);
                assert!(
                    list.repo_by_id(id).is_some(),
                    "{} names {id}, which is not listed",
                    project.name
                );
            }
        }
        let mut ids = HashSet::new();
        for project in &list.projects {
            assert!(ids.insert(&project.id), "two projects share an id");
        }
        for open in &list.open {
            assert!(
                list.project(open).is_some_and(|project| !project.hidden),
                "an open project is not listed"
            );
        }
    }

    /// A repository added to no project is a project of its own, under
    /// its name; added to a new project by name, the first is its home
    /// and the next ones join it; added to a project there, it is last.
    #[test]
    fn a_repository_goes_into_the_project_it_is_added_to() {
        let mut list = ProjectList::default();
        let own = list.list(&a_listed("docbert"), &AddTo::Own);
        assert_eq!(own, "docbert");
        let docbert = list.project_of_named("docbert").unwrap().clone();
        assert_eq!(docbert.name, "docbert");
        assert_eq!(docbert.repos, [list.id_of("docbert")]);
        let new = AddTo::New("heiko".into());
        list.list(&a_listed("heiko-agent"), &new);
        list.list(&a_listed("heiko-plugins"), &new);
        let heiko = list.project_of_named("heiko-agent").unwrap().clone();
        assert_eq!(heiko.name, "heiko");
        assert_eq!(
            heiko.repos,
            [list.id_of("heiko-agent"), list.id_of("heiko-plugins")],
            "the first repository added is the home"
        );
        list.list(&a_listed("notes"), &AddTo::Project(docbert.id.clone()));
        assert_eq!(
            list.project(&docbert.id).unwrap().repos,
            [list.id_of("docbert"), list.id_of("notes")]
        );
        assert_one_project_each(&list);
    }

    /// A project keeps its id under a new name, and with it its
    /// repositories; a name another project has is made unique.
    #[test]
    fn a_renamed_project_keeps_its_id_and_repositories() {
        let mut list = ProjectList::default();
        list.list(&a_listed("a"), &AddTo::Own);
        list.list(&a_listed("b"), &AddTo::Own);
        let a = list.project_of_named("a").unwrap().clone();
        assert_eq!(list.rename_project(&a.id, "work").as_deref(), Some("work"));
        let renamed = list.project(&a.id).unwrap();
        assert_eq!((renamed.name.as_str(), &renamed.repos), ("work", &a.repos));
        assert_eq!(list.rename_project(&a.id, "b").as_deref(), Some("b-2"));
        assert_eq!(list.rename_project(&a.id, "  "), None);
        assert_one_project_each(&list);
    }

    /// A repository that moves leaves its project (which stays listed
    /// with 0 repositories per ADR 0076), and a project's last repository
    /// can be removed.
    #[test]
    fn a_moved_repository_is_in_its_new_project_alone() {
        let mut list = ProjectList::default();
        list.list(&a_listed("a"), &AddTo::Own);
        list.list(&a_listed("b"), &AddTo::Own);
        let a = list.project_of_named("a").unwrap().id.clone();
        let b = list.project_of_named("b").unwrap().id.clone();
        assert!(list.move_repo("b", &a));
        assert!(
            list.project(&b).unwrap().repos.is_empty(),
            "an emptied project stays with 0 repos"
        );
        assert!(list.lists(&b));
        assert_eq!(
            list.project(&a).unwrap().repos,
            [list.id_of("a"), list.id_of("b")]
        );
        assert!(!list.move_repo("b", &a), "it is there already");
        assert!(list.remove_repo("b"));
        assert_eq!(list.repos_of(&a).len(), 1);
        assert!(!list.shows("b") && list.shows("a"));
        assert!(
            list.remove_repo("a"),
            "a project's last repo can be removed"
        );
        assert!(list.repos_of(&a).is_empty() && list.lists(&a));
        assert_one_project_each(&list);
    }

    /// A project whose repositories are removed or moved away stays listed
    /// with 0 active repositories until explicitly hidden (ADR 0076).
    #[test]
    fn a_project_with_zero_active_repositories_stays_listed() {
        let mut list = ProjectList::default();
        list.list(&a_listed("a"), &AddTo::Own);
        list.list(&a_listed("b"), &AddTo::Own);
        let a = list.project_of_named("a").unwrap().id.clone();
        let b = list.project_of_named("b").unwrap().id.clone();
        list.list(&a_listed("c"), &AddTo::Project(b.clone()));
        list.open = vec![a.clone(), b.clone()];
        assert!(list.remove_repo("b"));
        assert!(list.lists(&b));
        assert!(list.move_repo("c", &a));
        assert_eq!(list.project(&b).unwrap().repos, [list.id_of("b")]);
        assert!(list.lists(&b), "0-active-repo project stays listed");
        assert!(list.repos_of(&b).is_empty());
        assert!(!list.remove_repo("b") && !list.shows("b"));
        assert!(list.move_repo("c", &b));
        assert!(list.lists(&b) && list.shows("c"));
        assert_one_project_each(&list);
    }

    /// A removed project leaves the open ones; a repository of it added
    /// again with `AddTo::Own` lists its old project again, whereas adding
    /// it into an explicit target project moves it into that project.
    #[test]
    fn a_hidden_project_is_listed_again_or_moved_into_target_project() {
        let mut list = ProjectList::default();
        list.list(&a_listed("a"), &AddTo::Own);
        let a = list.project_of_named("a").unwrap().id.clone();
        list.open = vec![a.clone()];
        assert!(list.hide_project(&a, true));
        assert!(list.open.is_empty() && !list.shows("a"));

        // Re-adding without a target project (`AddTo::Own`) revives `a`.
        list.list(&a_listed("a"), &AddTo::Own);
        assert!(list.shows("a"));
        assert_eq!(list.project_of_named("a").unwrap().id, a);
        assert_eq!(list.projects.len(), 1);
        assert_one_project_each(&list);

        // Hiding `a` and re-adding into a named project places it into
        // `"other"` instead of reviving `a` alongside `"other"`.
        assert!(list.hide_project(&a, true));
        list.list(&a_listed("a"), &AddTo::New("other".into()));
        assert!(list.shows("a"));
        let other = list.project_of_named("a").unwrap();
        assert_ne!(other.id, a);
        assert_eq!(other.name, "other");
        assert!(!list.lists(&a));
        assert_one_project_each(&list);
    }

    /// A list whose projects and repositories do not hold together is
    /// settled as it loads: a repository no project names gets its own,
    /// one two projects name stays in the first, and a project of
    /// repositories that are not listed goes.
    #[test]
    fn a_loaded_list_is_settled() {
        let mut list = ProjectList::default();
        list.list(&a_listed("a"), &AddTo::Own);
        list.list(&a_listed("b"), &AddTo::Own);
        let (a, b) = (list.id_of("a"), list.id_of("b"));
        let first = list.projects[0].id.clone();
        list.projects[0].repos = vec![a.clone(), b.clone(), a.clone()];
        list.projects.push(ListedProject {
            id: new_project_id(),
            name: "gone".into(),
            repos: vec![RepoId("nothing".into())],
            hidden: false,
        });
        list.list(&a_listed("c"), &AddTo::Own);
        let c = list.id_of("c");
        list.projects.retain(|project| !project.repos.contains(&c));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("projects.json");
        heiko_testing::block_on_io(list.save(&file)).unwrap();
        let loaded = heiko_testing::block_on_io(ProjectList::load(&file));
        assert_one_project_each(&loaded);
        assert_eq!(loaded.project(&first).unwrap().repos, [a, b]);
        assert_eq!(loaded.project_of(&c).unwrap().name, "c");
        assert!(
            loaded
                .projects
                .iter()
                .find(|project| project.name == "gone")
                .is_some_and(|project| project.repos.is_empty()),
            "unknown repo ids are stripped while the 0-repo project stays"
        );
    }

    #[hegel::composite]
    fn listed(tc: &hegel::TestCase) -> Listed {
        use hegel::generators as gs;
        let n = tc.draw(gs::integers::<u16>());
        let name = format!("repo-{n}");
        let path = PathBuf::from(format!("/home/p/{name}"));
        let kind = tc.draw(gs::integers::<u8>().max_value(3));
        let text = || gs::from_regex("[a-z0-9-]{1,8}").fullmatch(true);
        let local = (kind == 2).then(|| Local {
            folder: path.clone(),
            main_dir: PathBuf::from(format!("/data/local/{n}/main")),
            runs_dir: PathBuf::from(format!(
                "/data/local/{n}/runs/{}",
                tc.draw(text())
            )),
            main_workspace: tc.draw(gs::sampled_from(vec![
                "heiko-main".to_owned(),
                "heiko-main-2".to_owned(),
            ])),
            push: if tc.draw(gs::booleans()) {
                PushTo::Forge(format!(
                    "{}/{}",
                    tc.draw(text()),
                    tc.draw(text())
                ))
            } else {
                PushTo::Nowhere
            },
            links: tc
                .draw(gs::vecs(text()).max_size(3))
                .into_iter()
                .map(PathBuf::from)
                .collect(),
        });
        Listed {
            id: RepoId(tc.draw(text())),
            name,
            path,
            hidden: tc.draw(gs::booleans()),
            forge: (kind == 0).then(|| format!("o/{n}")),
            kind: (kind == 1).then(|| "agent".to_owned()),
            local,
        }
    }

    /// A list of several projects, each of one to three repositories.
    #[hegel::composite]
    fn project_list(tc: &hegel::TestCase) -> ProjectList {
        use hegel::generators::{self as gs, Generator as _};
        let mut repos =
            tc.draw(gs::vecs(listed().print_as_debug()).max_size(8));
        let mut seen = HashSet::new();
        repos.retain(|listed| seen.insert(listed.name.clone()));
        for (n, listed) in repos.iter_mut().enumerate() {
            listed.id = RepoId(format!("r{n}"));
        }
        let mut projects: Vec<ListedProject> = Vec::new();
        for listed in &repos {
            let joins = projects.last().is_some_and(|last| {
                last.repos.len() < 3 && tc.draw(gs::booleans())
            });
            if joins {
                projects
                    .last_mut()
                    .expect("there is one")
                    .repos
                    .push(listed.id.clone());
            } else {
                projects.push(ListedProject {
                    id: ProjectId(format!("p{}", projects.len())),
                    name: format!("project-{}", projects.len()),
                    repos: vec![listed.id.clone()],
                    hidden: tc.draw(gs::booleans()),
                });
            }
        }
        // Only a listed project is open: one not hidden, with a
        // repository that is not removed.
        let shown = |project: &ListedProject| {
            !project.hidden
                && repos.iter().any(|listed| {
                    !listed.hidden && project.repos.contains(&listed.id)
                })
        };
        let open = projects
            .iter()
            .filter(|project| shown(project) && tc.draw(gs::booleans()))
            .map(|project| project.id.clone())
            .collect();
        ProjectList {
            projects,
            repos,
            open,
            closed: tc.draw(gs::vecs(gs::text().max_size(6)).max_size(3)),
        }
    }

    /// `projects.json` keeps what it is given: a list saved and loaded
    /// is the list, projects, repositories, open ones and closed chats.
    #[hegel::test(test_cases = 200)]
    fn a_saved_list_loads_as_it_was(tc: hegel::TestCase) {
        use hegel::generators::Generator as _;
        let list = tc.draw(project_list().print_as_debug());
        assert_one_project_each(&list);
        let text = serde_json::to_string_pretty(&list).unwrap();
        let read: ProjectList = serde_json::from_str(&text).unwrap();
        assert_eq!(read, list);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("projects.json");
        heiko_testing::block_on_io(list.save(&file)).unwrap();
        let loaded = heiko_testing::block_on_io(ProjectList::load(&file));
        assert_eq!(loaded, list);
    }

    /// What the list's own operations may do to it, in any order.
    struct Lists {
        list: ProjectList,
        added: usize,
    }

    impl Lists {
        fn names(&self) -> Vec<String> {
            self.list
                .repos
                .iter()
                .map(|listed| listed.name.clone())
                .collect()
        }

        fn projects(&self) -> Vec<ProjectId> {
            self.list
                .projects
                .iter()
                .map(|project| project.id.clone())
                .collect()
        }
    }

    #[hegel::state_machine]
    impl Lists {
        /// A repository is added: to a project of its own, a new one by
        /// name, one there already, or one that is not there.
        #[rule(weight = 4)]
        fn add(&mut self, tc: hegel::TestCase) {
            use hegel::generators::{self as gs, Generator as _};
            self.added += 1;
            let path = a_listed(&format!("added-{}", self.added));
            let projects = self.projects();
            let into = match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 => AddTo::Own,
                1 => AddTo::New(
                    tc.draw(gs::sampled_from(vec!["work", "play", " "]))
                        .to_owned(),
                ),
                2 if !projects.is_empty() => AddTo::Project(
                    tc.draw(gs::sampled_from(projects).print_as_debug()),
                ),
                _ => AddTo::Project(ProjectId("nowhere".into())),
            };
            let name = if tc.draw(gs::booleans()) {
                self.list.list(&path, &into)
            } else {
                self.list.list_as(&path, Some("agent".into()), &into)
            };
            assert!(self.list.shows(&name), "{name} was just listed");
        }

        /// A repository listed before is added again: `AddTo::Own`
        /// revives it where it was, while a targeted project moves an
        /// unshown repository into that project.
        #[rule(weight = 2)]
        fn add_again(&mut self, tc: hegel::TestCase) {
            use hegel::generators::{self as gs, Generator as _};
            let names = self.names();
            if names.is_empty() {
                tc.reject();
            }
            let name = tc.draw(gs::sampled_from(names));
            let listed = self.list.repo(&name).unwrap().clone();
            let was_shown = self.list.shows(&name);
            let before = self.list.project_of(&listed.id).unwrap().id.clone();
            let projects = self.projects();
            let into = match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => AddTo::Own,
                1 => AddTo::New("work".into()),
                _ => AddTo::Project(
                    tc.draw(gs::sampled_from(projects).print_as_debug()),
                ),
            };
            let again = self.list.list(&listed.path, &into);
            assert_eq!(again, name);
            assert!(self.list.shows(&name));
            if was_shown || matches!(into, AddTo::Own) {
                assert_eq!(
                    self.list.project_of(&listed.id).unwrap().id,
                    before
                );
            }
            assert_one_project_each(&self.list);
        }

        /// Multiple repositories cloned together under one project name
        /// always land in one shared project — never splitting into
        /// multiple projects.
        #[rule(weight = 3)]
        fn add_batch_under_one_project(&mut self, tc: hegel::TestCase) {
            use hegel::generators as gs;
            let project_name =
                tc.draw(gs::sampled_from(vec!["work", "play", "stack"]));
            let count =
                tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
            let listed_before = self
                .list
                .projects
                .iter()
                .filter(|p| self.list.lists(&p.id))
                .count();
            let had_matching = self
                .list
                .projects
                .iter()
                .any(|p| self.list.lists(&p.id) && p.name == project_name);
            let id = self.list.ensure_new_project(project_name).unwrap();
            let target = AddTo::Project(id.clone());
            let mut batch_names = Vec::new();
            for _ in 0..count {
                self.added += 1;
                let path = a_listed(&format!("added-{}", self.added));
                batch_names.push(self.list.list(&path, &target));
            }
            for repo_name in &batch_names {
                assert_eq!(
                    self.list.project_of_named(repo_name).unwrap().id,
                    id,
                    "every repository in a batch must belong to the single project"
                );
            }
            let listed_after = self
                .list
                .projects
                .iter()
                .filter(|p| self.list.lists(&p.id))
                .count();
            let expected_after = listed_before + usize::from(!had_matching);
            assert_eq!(
                listed_after, expected_after,
                "a multi-repo batch must create at most 1 listed project"
            );
            assert_one_project_each(&self.list);
        }

        #[rule(weight = 2)]
        fn hide_or_show(&mut self, tc: hegel::TestCase) {
            use hegel::generators::{self as gs, Generator as _};
            let projects = self.projects();
            if projects.is_empty() {
                tc.reject();
            }
            let id = tc.draw(gs::sampled_from(projects).print_as_debug());
            let hidden = tc.draw(gs::booleans());
            assert!(self.list.hide_project(&id, hidden));
            assert_eq!(self.list.project(&id).unwrap().hidden, hidden);
        }

        #[rule(weight = 2)]
        fn rename(&mut self, tc: hegel::TestCase) {
            use hegel::generators::{self as gs, Generator as _};
            let projects = self.projects();
            if projects.is_empty() {
                tc.reject();
            }
            let id = tc.draw(gs::sampled_from(projects).print_as_debug());
            let repos = self.list.project(&id).unwrap().repos.clone();
            let name =
                tc.draw(gs::sampled_from(vec!["work", "play", "", "added-1"]));
            let renamed = self.list.rename_project(&id, name);
            assert_eq!(renamed.is_none(), name.is_empty());
            assert_eq!(self.list.project(&id).unwrap().repos, repos);
        }

        #[rule(weight = 2)]
        fn create_project(&mut self, tc: hegel::TestCase) {
            use hegel::generators as gs;
            let name =
                tc.draw(gs::sampled_from(vec!["notes", "work", " ", "plan"]));
            let created = self.list.create_project(name);
            assert_eq!(created.is_none(), name.trim().is_empty());
            if let Some(id) = created {
                assert!(self.list.lists(&id));
                assert!(self.list.repos_of(&id).is_empty());
            }
        }

        #[rule(weight = 2)]
        fn remove(&mut self, tc: hegel::TestCase) {
            use hegel::generators as gs;
            let names = self.names();
            if names.is_empty() {
                tc.reject();
            }
            let name = tc.draw(gs::sampled_from(names));
            let project = self.list.project_of_named(&name).unwrap().id.clone();
            let shown = self.list.repos_of(&project).len();
            let was = self.list.repo(&name).unwrap().hidden;
            let removed = self.list.remove_repo(&name);
            assert_eq!(removed, !was, "{name}: {:#?}", self.list);
            if removed {
                assert_eq!(self.list.repos_of(&project).len(), shown - 1);
            }
        }

        #[rule(weight = 3)]
        fn move_repo(&mut self, tc: hegel::TestCase) {
            use hegel::generators::{self as gs, Generator as _};
            let (names, projects) = (self.names(), self.projects());
            if names.is_empty() {
                tc.reject();
            }
            let name = tc.draw(gs::sampled_from(names));
            let to = tc.draw(gs::sampled_from(projects).print_as_debug());
            let id = self.list.id_of(&name);
            let from = self.list.project_of(&id).unwrap().id.clone();
            // The person may have the project it leaves open.
            if self.list.lists(&from)
                && !self.list.open.contains(&from)
                && tc.draw(gs::booleans())
            {
                self.list.open.push(from.clone());
            }
            let moved = self.list.move_repo(&name, &to);
            assert_eq!(moved, from != to);
            assert_eq!(self.list.project_of(&id).unwrap().id, to);
        }

        #[rule]
        fn save_and_load(&mut self, _tc: hegel::TestCase) {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("projects.json");
            heiko_testing::block_on_io(self.list.save(&file)).unwrap();
            let loaded = heiko_testing::block_on_io(ProjectList::load(&file));
            assert_eq!(loaded, self.list);
        }

        #[invariant]
        fn every_repository_is_in_exactly_one_project(
            &mut self,
            _tc: hegel::TestCase,
        ) {
            assert_one_project_each(&self.list);
        }

        /// A non-hidden project is listed even with 0 active repositories,
        /// and every open project is listed (ADR 0076).
        #[invariant]
        fn an_open_project_is_listed(&mut self, _tc: hegel::TestCase) {
            for id in &self.list.open {
                assert!(self.list.lists(id), "{id:?}: {:#?}", self.list);
            }
            for project in &self.list.projects {
                assert_eq!(
                    self.list.lists(&project.id),
                    !project.hidden,
                    "{}",
                    project.name
                );
            }
        }
    }

    /// After any sequence of adding, adding again, hiding, renaming,
    /// removing and moving, every repository is in exactly one project
    /// (ADR 0075).
    #[hegel::test(test_cases = 300)]
    fn every_repository_is_in_exactly_one_project(tc: hegel::TestCase) {
        use hegel::generators::Generator as _;
        let list = tc.draw(project_list().print_as_debug());
        hegel::stateful::machine(Lists { list, added: 0 })
            .steps(30)
            .run(tc);
    }

    #[hegel::test(test_cases = 300)]
    fn a_sub_agent_runs_on_what_its_call_asked(tc: hegel::TestCase) {
        use hegel::generators::{self as gs, Generator as _};
        use heiko_ai::responses::request::ReasoningEffort;
        let models = Models {
            options: vec![
                heiko_ui_state::models::ModelOption {
                    id: "model-full".into(),
                    name: Some("Full".into()),
                    context: 200_000,
                    reasoning: true,
                    speeds: Vec::new(),
                    efforts: vec![
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                        ReasoningEffort::Xhigh,
                    ],
                    provider: String::new(),
                    provider_label: String::new(),
                    tier: None,
                },
                heiko_ui_state::models::ModelOption {
                    id: "model-mid".into(),
                    name: Some("Mid".into()),
                    context: 128_000,
                    reasoning: true,
                    speeds: Vec::new(),
                    efforts: vec![
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                    ],
                    provider: String::new(),
                    provider_label: String::new(),
                    tier: None,
                },
                heiko_ui_state::models::ModelOption {
                    id: "model-flat".into(),
                    name: Some("Flat".into()),
                    context: 128_000,
                    reasoning: false,
                    speeds: Vec::new(),
                    efforts: Vec::new(),
                    provider: String::new(),
                    provider_label: String::new(),
                    tier: None,
                },
            ],
            ..Models::default()
        };
        let ids: Vec<String> = models
            .options
            .iter()
            .map(|model| model.id.clone())
            .collect();
        let caller_model: String = tc.draw(gs::sampled_from(ids.clone()));
        let caller_effort = tc.draw(
            gs::sampled_from(models.efforts(&caller_model)).print_as_debug(),
        );
        let caller = ModelChoice::new(caller_model, caller_effort);
        let asked = ChildModel {
            model: tc.draw(gs::optional(gs::sampled_from(ids))),
            effort: tc.draw(gs::optional(
                gs::sampled_from(ReasoningEffort::ALL.to_vec())
                    .print_as_debug(),
            )),
        };
        let model = asked.model.clone().unwrap_or(caller.model.clone());
        let offered = models.efforts(&model);
        match (child_choice(&models, &caller, &asked), asked.effort) {
            (Ok(choice), Some(effort)) => {
                assert_eq!(choice.model, model);
                assert_eq!(choice.effort, Effort::of(effort));
                assert!(offered.contains(&choice.effort));
            }
            (Err(error), Some(effort)) => {
                assert!(!offered.contains(&Effort::of(effort)));
                assert!(error.to_string().contains(&model), "{error}");
            }
            (Ok(choice), None) => {
                assert_eq!(choice.model, model);
                let kept = if offered.contains(&caller.effort) {
                    caller.effort
                } else {
                    Effort::Auto
                };
                assert_eq!(choice.effort, kept);
            }
            (Err(error), None) => panic!("refused without an effort: {error}"),
        }
    }

    /// A name is the slug, a dash and the creation time in hex: parsing
    /// the hex gives a time inside the window the call happened in, so
    /// names sort by when they were made. (The slug is only put in
    /// front, so one slug is enough.)
    #[test]
    fn workspace_names_are_the_slug_then_the_time_in_hex() {
        let slug = "fix-the-retry-loop";
        let now = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("after the epoch")
                .as_millis()
        };
        let before = now();
        let name = workspace_name(slug);
        let after = now();
        let hex = name
            .strip_prefix(&format!("{slug}-"))
            .unwrap_or_else(|| panic!("the slug first: {name}"));
        let millis = u128::from_str_radix(hex, 16)
            .unwrap_or_else(|_| panic!("hex after the slug: {name}"));
        assert!((before..=after).contains(&millis), "{name}");
    }

    /// A branch's slug is the prompt's first four words, lowercase and
    /// joined by dashes, whatever separates them, or `untitled` when it
    /// has none; a goal's slug is its condition's.
    #[hegel::test(test_cases = 300)]
    fn branch_slugs_are_the_first_four_words(tc: hegel::TestCase) {
        use hegel::generators as gs;
        crate::test_plugins::install();
        let words: Vec<String> = tc.draw(
            gs::vecs(gs::text().alphabet("aZq09éÅ").min_size(1).max_size(6))
                .max_size(7),
        );
        let separator = || gs::text().alphabet(" ,.!?_/\n\t'").min_size(1);
        let lead: String = tc.draw(gs::text().alphabet(" ,.!?").max_size(3));
        let mut prompt = String::new();
        let mut body = String::new();
        for (n, word) in words.iter().enumerate() {
            if n > 0 {
                body.push_str(&tc.draw(separator()));
            }
            body.push_str(word);
        }
        body.push_str(&tc.draw(gs::text().alphabet(" .!?").max_size(3)));
        prompt.push_str(&lead);
        prompt.push_str(&body);
        let expected = if words.is_empty() {
            "untitled".to_owned()
        } else {
            words
                .iter()
                .take(4)
                .cloned()
                .collect::<Vec<_>>()
                .join("-")
                .to_lowercase()
        };
        assert_eq!(branch_slug(&prompt), expected, "{prompt:?}");
        if !words.is_empty() {
            let continuations: u32 =
                tc.draw(gs::integers::<u32>().min_value(1).max_value(20));
            // A goal is its first line: its words, on one line.
            let goal = format!(
                "/goal --continuations {continuations} {}",
                words.join(" ")
            );
            assert_eq!(branch_slug(&goal), expected, "{goal:?}");
        }
    }

    /// A branch's slug is its own slug, and holds only letters, digits
    /// and dashes, whatever the case of the letters it came from: `İ`
    /// lowercases to an `i` and a combining dot.
    #[hegel::test(test_cases = 300)]
    fn a_branch_slug_is_its_own_slug(tc: hegel::TestCase) {
        use hegel::generators as gs;
        crate::test_plugins::install();
        let prompt: String = tc
            .draw(
                gs::vecs(gs::sampled_from(vec![
                    "a", "Z", "9", "İ", "é", "e\u{301}", "ß", "ǅ", "Σ", " ",
                    "-", "/",
                ]))
                .max_size(12),
            )
            .concat();
        let slug = branch_slug(&prompt);
        assert_eq!(branch_slug(&slug), slug, "{prompt:?}");
        assert!(
            slug.chars().all(|c| c == '-' || c.is_alphanumeric()),
            "{prompt:?} {slug:?}"
        );
    }

    /// `İ` slugs to `i`: it lowercases to an `i` and a combining dot,
    /// and the dot, no letter, was kept, so the slug's slug was `i`.
    #[test]
    fn a_dotted_capital_i_slugs_to_i() {
        crate::test_plugins::install();
        assert_eq!(branch_slug("İ"), "i");
        assert_eq!(branch_slug("İstanbul trip"), "i-stanbul-trip");
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn write_atomic_replaces_whole_and_cleans_up_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        write_atomic(&path, b"{\"v\":1}").await.unwrap();
        write_atomic(&path, b"{\"v\":2}").await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"v\":2}");
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["settings.json".to_owned()]);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    fn owned_runtime_drops_cleanly_from_its_own_worker_thread() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let owned = Arc::new(OwnedRuntime::new(rt));
        let (main_dropped_tx, main_dropped_rx) =
            tokio::sync::oneshot::channel::<()>();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();

        let worker_owned = Arc::clone(&owned);
        owned.spawn(async move {
            let _ = main_dropped_rx.await;
            // Drop the last Arc<OwnedRuntime> on its own tokio-rt-worker thread.
            drop(worker_owned);
            let _ = done_tx.send(());
        });

        drop(owned);
        let _ = main_dropped_tx.send(());
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("worker thread must drop OwnedRuntime without panicking");
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    fn owned_runtime_drops_cleanly_inside_outer_block_on() {
        let outer = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let inner = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let owned = OwnedRuntime::new(inner);
        outer.block_on(async move {
            // Mirrors `heiko serve` dropping `Host` inside `runtime.block_on`.
            drop(owned);
        });
    }
}

/// Who goes on with a run ([`Host::resume_as`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resumer {
    Person,
    /// heiko, with a message of its own.
    Heiko,
    /// heiko, with a message whose record is stored already.
    Recorded,
    /// heiko's turn resolving what a landing left in conflict on a main
    /// chat, whose stop is held once while conflicts remain.
    Resolving,
}

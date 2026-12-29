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
//! each a checkout under `$XDG_DATA_HOME/heiko/v2/repos`, and
//! each run gets a workspace there from the VCS ([`heiko_ui_plugin::vcs::SessionCheckout`]) with
//! a commit per turn. The
//! repositories heiko lists, and which the sidebar shows open, are kept in
//! `repositories.json`; each run records its repository ([`RunTag`]), so past
//! runs come back from the store under theirs.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use futures_util::StreamExt;
use heiko_agent::{
    agent::{Agent, NewSession, Prompt, RunControl},
    error::PluginError,
    event::{RunEvent, StopReason},
    limits::Limits,
    plugin::{Plugin, PluginCtx, PluginRun, RunPlan},
    tool::RunId,
};
use heiko_ai::model::find;
use heiko_store::{Completion, Entry, Store, TurnUsage};
use heiko_ui_plugin::{
    HOST_RECORD,
    HostRecord,
    OwnerId,
    RepoId,
    Services,
    SessionOrigin,
    SessionPlan,
    agents::work::IssueId,
    services::names,
    vcs::{LocalFolder, Open, Remote, Repository, Updated},
};
use serde::{Deserialize, Serialize};
use tokio::{runtime::Runtime, sync::mpsc};

use crate::{
    accounts::Credentials,
    catalog::{Catalog, PluginInfo, Repo, Seam, StoreInfo},
    models::{AccessInfo, Effort, ModelChoice, ModelSettings, Models},
    setup::SetupUpdate,
    update::{HostUpdate, Input, Resumption},
    view::{Ending, Picture, RunView, Stored},
    workspace::WorkspaceEvent,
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
async fn write_settings(
    path: &Path,
    settings: &StoredSettings,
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

/// Apply the fitted choice to a model invocation.
fn for_model(base: Agent, choice: &ModelChoice, window: Option<u64>) -> Agent {
    let mut agent = base
        .model(&choice.model)
        .context_window(window)
        .speed(choice.speed);
    if let Some(effort) = choice.effort.reasoning() {
        agent = agent.reasoning(effort);
    }
    agent
}

/// Supply both session dependencies together, without opening desktop storage.
struct Provided {
    agent: Agent,
    store: Store,
    background: bool,
}

pub struct Host {
    /// An embedded host can supply an agent with its own model client.
    supplied: Option<Agent>,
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
    store: Store,
    config: HostConfig,
    /// Repository slots, workspace list, and in-flight update status under
    /// one lock so catalog reads and repo mutations stay consistent.
    catalog_state: Arc<Mutex<repos::CatalogState>>,
    /// Per-run in-memory state (`sessions`, `working`, `drafts`, `prs`,
    /// `runs`, `unread`, `unshown`, `lanes`, `previews`, `idle`) under one lock.
    run_table: Arc<Mutex<RunTable>>,
    /// Notified whenever a run finishes ending and is removed from `runs`
    /// ([`Host::settle`]).
    settled: Arc<tokio::sync::Notify>,
    /// Exact count of entries in `run_table.unshown`, updated under
    /// `run_table`'s lock so [`Host::hold_unshown`] skips the mutex on the
    /// hot streaming path whenever no new chat is awaiting its initial view.
    unshown_count: std::sync::atomic::AtomicUsize,
    /// Jobs the host is doing off the interface's thread, until what
    /// they did is shown.
    jobs: Arc<std::sync::atomic::AtomicUsize>,
    /// The jobs plugins started, which the host keeps past any window
    /// (ADR 0044). `None` only when background plugin jobs are disabled
    /// ([`Host::with_agent_no_jobs`]); read on `&self` for the host's
    /// lifetime.
    plugin_jobs: Option<heiko_ui_plugin::Jobs>,
    /// Cancelled when the attached workspace is released or [`Host::detach`]
    /// is called, waking attached channel receivers so their `Arc<Host>`
    /// references are dropped cleanly.
    detach_token: tokio_util::sync::CancellationToken,
    /// The user's model choices, as loaded and last saved.
    settings: Arc<Mutex<StoredSettings>>,
    events: mpsc::UnboundedSender<SessionEvent>,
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
    /// The saves of the model settings, in order.
    settings_saving: Saving,
    /// Every plugin's UI state, and its saves (ADR 0045).
    ui_state: Mutex<heiko_ui_plugin::UiState>,
    ui_saving: Saving,
    /// Class A causal delta-CRDT state and HLC clock, persisted in `crdt.cbor`
    /// (ADR 0072 Phase 3).
    crdt: Mutex<crdt::Replica>,
    crdt_saving: Saving,
    /// Sessions with new commits awaiting a coalesced push.
    keep_push_dirty: Arc<Mutex<HashSet<RunId>>>,
    /// Wakes the background coalescing keep-pushing worker in [`Host::drive`].
    keep_push_wanted: Arc<tokio::sync::Notify>,
    /// Fast PR poll interval while checks are `Checks::Running` (issue #17).
    pr_poll_fast: std::time::Duration,
    /// Idle PR poll interval while PRs are open/draft/closed (issue #17).
    pr_poll_idle: std::time::Duration,
    /// Asks the catalog's builder for a new one ([`Host::catalog_changed`]).
    catalog_wanted: Arc<tokio::sync::Notify>,
    /// Monotonic sequence bumped on every [`Host::catalog_changed`] and
    /// matched by `catalog_done` once the rebuilt catalog is published.
    catalog_seq: std::sync::atomic::AtomicU64,
    catalog_done: std::sync::atomic::AtomicU64,
    /// The latest catalog the builder made, for the interface to show.
    catalog_feed: tokio::sync::watch::Sender<Option<Catalog>>,
    /// What plugins' host halves tell the interface; the receiving end lives
    /// in [`HostWiring`] until [`Host::drive`] consumes it.
    pushes: mpsc::UnboundedSender<heiko_ui_plugin::Push>,
    /// What plugins' host halves ask of the host's conversations (ADR
    /// 0037); the receiving end lives in [`HostWiring`] until [`Host::drive`]
    /// consumes it.
    asks: mpsc::UnboundedSender<conversations::Ask>,
    /// The window as phones mirror it, which plugins are given
    /// ([`crate::mirror`]); the window's half lives in [`HostWiring`] until
    /// [`Host::drive`] hands it to the frontend in [`HostChannels`].
    mirror: Arc<crate::mirror::Mirror>,
    /// The runs found cut off as this host started.
    interrupted: Vec<String>,
    /// Launch work waiting for its first write or its original receipt.
    launching: driver::Launching,
    /// Messages and repository imports received by this host.
    request_ids: Mutex<HashSet<heiko_ui_state::RequestId>>,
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

mod agent_pull;
pub(crate) mod attach;
mod config;
mod conversations;
mod crdt;
mod driver;
mod entering;
mod github;
mod going;
mod history;
mod hosted;
pub mod idle;
mod issues;
mod onboarding;
mod publication;
mod pull_request;
mod repos;
mod run_table;
mod startup;
mod ui_state;
mod uploads;

pub use self::{
    attach::{
        FrontendEffects,
        MirrorPublisher,
        dispatch_frontend_effect,
        drive_host_channels,
        hydrate_workspace,
    },
    config::HostConfig,
    driver::{HostChannels, HostEventsTx, HostOut},
    history::history,
    repos::NotAdded,
    run_table::Unshown,
    startup::CUT_OFF,
};
use self::{
    config::*,
    history::*,
    publication::stored_ending,
    pull_request::*,
    repos::*,
    run_table::{LocalSession, RunTable},
};

/// How many past runs history shows.
const HISTORY: u32 = 50;

/// The agent runs start from, reaching models through whatever fills
/// `slots`' `heiko.provider` as each run opens.
fn coder(slots: &Arc<Mutex<heiko_ui_plugin::slots::Fills>>) -> Agent {
    let provider_llm =
        heiko_ui_plugin::provider::ProviderLlm::new(slots.clone());
    Agent::new(provider_llm.clone())
        .name("coder")
        // No cap on turns, as in Codex and pi: compaction keeps a long
        // run going, and the person stops it. Plugins that hold a stop
        // cap themselves: the constitution by its holds, a goal by its
        // continuations.
        .limits(Limits::default().max_continuations(u32::MAX))
        // Driven by what fills `heiko.loop`, else heiko-agent's own loop.
        .with_loop(Arc::new(heiko_ui_plugin::loop_::SlotLoop::new(
            slots.clone(),
        )))
        .with_external_resolver(Arc::new(provider_llm))
}

impl Host {
    fn base_agent(&self) -> Agent {
        self.supplied.clone().unwrap_or_else(|| coder(&self.slots))
    }

    /// Locks the host's repository catalog state.
    fn catalog_state(&self) -> std::sync::MutexGuard<'_, repos::CatalogState> {
        self.catalog_state.lock().expect("not poisoned")
    }

    /// Locks the host's per-run in-memory state table.
    fn run_table(&self) -> std::sync::MutexGuard<'_, RunTable> {
        self.run_table.lock().expect("not poisoned")
    }

    fn session<T>(
        &self,
        run: &RunId,
        get: impl FnOnce(&LocalSession) -> T,
    ) -> Option<T> {
        self.run_table().get(run)?.session.as_ref().map(get)
    }

    /// Load the desktop or server host. Checkouts are acquired on demand.
    pub fn new(config: HostConfig) -> anyhow::Result<(Self, HostWiring)> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("heiko-host")
            .build()?;
        Self::open(runtime, config, None)
    }

    /// A host over an agent built elsewhere: another model, other
    /// plugins, or a scripted model in tests. It lists no repository
    /// until one is cloned, or given with [`Self::with_repository`].
    pub fn with_agent(
        runtime: Runtime,
        agent: Agent,
        store: Store,
        config: HostConfig,
    ) -> anyhow::Result<(Self, HostWiring)> {
        Self::open(
            runtime,
            config,
            Some(Provided {
                agent,
                store,
                background: true,
            }),
        )
    }

    /// Like [`Self::with_agent`], but omits periodic background plugin jobs
    /// (such as `heiko-memory` import / `heiko-github` / `heiko-schedule`
    /// ticks) so stateful tests stay hermetic and fast.
    pub fn with_agent_no_jobs(
        runtime: Runtime,
        agent: Agent,
        store: Store,
        config: HostConfig,
    ) -> anyhow::Result<(Self, HostWiring)> {
        Self::open(
            runtime,
            config,
            Some(Provided {
                agent,
                store,
                background: false,
            }),
        )
    }

    /// Cancels attached workspace background loops so their `Arc<Host>`
    /// references are dropped when a window or test harness tears down.
    pub fn detach(&self) {
        self.detach_token.cancel();
    }

    /// Cancels every live run on this host so background run
    /// tasks and their plugin threads exit promptly during teardown.
    pub fn cancel_all(&self) {
        let runs: Vec<RunId> = self
            .run_table()
            .iter()
            .filter(|(_, e)| e.turn.control().is_some())
            .map(|(id, _)| id.clone())
            .collect();
        for run in runs {
            self.cancel(&run);
        }
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "construct the host before its event loop starts (ADR 0028)"
    )]
    fn open(
        runtime: Runtime,
        config: HostConfig,
        provided: Option<Provided>,
    ) -> anyhow::Result<(Self, HostWiring)> {
        use anyhow::Context;
        let (list, mut settings, crdt, mut ui_state) =
            runtime.block_on(async {
                tokio::try_join!(
                    Repositories::load(&config.repository_list),
                    StoredSettings::load(&config),
                    Self::load_crdt(&config),
                    Self::load_ui_state(&config)
                )
            })?;
        // Apply saved device edits before selecting a store or any other slot.
        crdt.state.project_ui(&mut ui_state);
        crdt.state.project_model_settings(&mut settings.models);
        let mut catalog = repos::CatalogState::new(list);
        let (supplied, store, background) = match provided {
            Some(Provided {
                agent,
                store,
                background,
            }) => (Some(agent), store, background),
            None => {
                catalog.list_managed(&config)?;
                if let Some(parent) = config.store.parent() {
                    heiko_ai::files::create_private_dir(parent)?;
                }
                let store = runtime.block_on(crate::hosted::open_store(
                    &config.store,
                    &ui_state,
                ))?;
                (None, store, true)
            }
        };
        let interrupted = runtime
            .block_on(store.interrupt_running())
            .context("Cannot recover interrupted sessions")?;
        let (events, receiver) = mpsc::unbounded_channel();
        let (pushes, pushed) = mpsc::unbounded_channel();
        let (asks, asked) = mpsc::unbounded_channel();
        let (mirror, mirrored) = crate::mirror::Mirror::new();
        // Runs the last heiko left running were cut off as it closed: this
        // one runs none of them.
        let plugin_jobs =
            background.then(|| Self::plugin_jobs(&runtime, &config, &pushes));
        let mut host = Self {
            runtime: OwnedRuntime::new(runtime),
            supplied,
            provider_override: Arc::default(),
            given: Services::default(),
            outside_tools: heiko_ui_plugin::OutsideTools::default(),
            outside_resources: heiko_ui_plugin::OutsideResources::default(),
            store,
            settings: Arc::new(Mutex::new(settings)),
            config,
            catalog_state: Arc::new(Mutex::new(catalog)),
            run_table: Arc::default(),
            unshown_count: std::sync::atomic::AtomicUsize::new(0),
            jobs: Arc::default(),
            plugin_jobs,
            detach_token: tokio_util::sync::CancellationToken::new(),
            settled: Arc::default(),
            events,
            hosted: Vec::new(),
            slots: Arc::default(),
            forge_override: None,
            settings_saving: Saving::default(),
            ui_state: Mutex::new(ui_state),
            ui_saving: Saving::default(),
            crdt: Mutex::new(crdt),
            crdt_saving: Saving::default(),
            keep_push_dirty: Arc::default(),
            keep_push_wanted: Arc::default(),
            pr_poll_fast: std::time::Duration::from_secs(15),
            pr_poll_idle: std::time::Duration::from_secs(60),
            catalog_wanted: Arc::default(),
            catalog_seq: std::sync::atomic::AtomicU64::new(0),
            catalog_done: std::sync::atomic::AtomicU64::new(0),
            catalog_feed: tokio::sync::watch::Sender::new(None),
            pushes,
            asks,
            mirror,
            interrupted,
            launching: driver::Launching::default(),
            request_ids: Mutex::default(),
        };
        host.host_plugins();
        let wiring = HostWiring {
            events: receiver,
            pushed,
            asked,
            mirrored,
        };
        Ok((host, wiring))
    }

    /// Claims delivery of `request`, returning false when the host already received it.
    pub(crate) fn claim_request(
        &self,
        request: heiko_ui_state::RequestId,
    ) -> bool {
        self.request_ids
            .lock()
            .expect("not poisoned")
            .insert(request)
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

    /// The primary provider: first ready provider, else first registered.
    pub(crate) fn provider(
        &self,
    ) -> Option<Arc<dyn heiko_ui_plugin::provider::Provider>> {
        let providers = self.providers();
        providers
            .iter()
            .find(|(_, provider)| provider.is_ready())
            .or_else(|| providers.first())
            .map(|(_, provider)| provider.clone())
    }

    /// The ready provider that owns `model`, falling back to [`Self::provider`].
    pub(crate) fn provider_for(
        &self,
        model: &str,
    ) -> Option<Arc<dyn heiko_ui_plugin::provider::Provider>> {
        let providers = self.providers();
        if !model.is_empty()
            && let Some((_, provider)) = providers
                .iter()
                .find(|(_, p)| p.is_ready() && p.owns_model(model))
        {
            return Some(provider.clone());
        }
        providers
            .iter()
            .find(|(_, provider)| provider.is_ready())
            .or_else(|| providers.first())
            .map(|(_, provider)| provider.clone())
    }

    /// Whether `model` executes through an external CLI agent runtime
    /// (e.g. Claude Code, Antigravity CLI) rather than heiko's in-process
    /// LLM + tool loop.
    pub(crate) fn is_external_model(&self, model: &str) -> bool {
        !model.is_empty()
            && self.providers().iter().any(|(_, provider)| {
                provider.is_ready()
                    && provider.owns_model(model)
                    && provider.external_agent().is_some()
            })
    }

    /// The model runs use when nothing else is chosen: the one the
    /// person said (`--model`), else the composer choice among the
    /// provider's models.
    pub(crate) fn default_model(&self) -> String {
        match self.config.model.clone() {
            Some(model) => model,
            None => self.models().composer_choice().model,
        }
    }

    /// Default [`ModelChoice`] used when starting a run without an explicit
    /// UI picker selection (e.g. plugin-initiated chats or headless mode).
    pub(crate) fn default_choice(&self) -> ModelChoice {
        let mut choice = self.models().composer_choice();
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
        self.provider().is_some_and(|provider| provider.is_ready())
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

    /// Pin the selected forge for one operation.
    pub(crate) fn forge(
        &self,
    ) -> Option<Arc<dyn heiko_ui_plugin::forge::Forge>> {
        self.forge_override.clone().or_else(|| {
            let source = self
                .slots
                .lock()
                .expect("not poisoned")
                .get(&heiko_ui_plugin::forge::FORGE)?;
            source()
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

    /// `plugin`'s records for `run`, as stored.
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

    /// Wait for any finishing hooks and the final store write. A turn
    /// still handling a request can accept steering immediately.
    async fn settle(&self, run: &RunId) {
        loop {
            // Register the waiter before inspecting `self.runs` so a
            // removal right after the check cannot miss the wakeup.
            let notified = self.settled.notified();
            let run_ending = self
                .run_table()
                .get(run)
                .is_some_and(|entry| entry.turn.is_ending());
            if run_ending {
                notified.await;
                continue;
            }
            return;
        }
    }

    /// Whether the host is still doing something it was asked, or that
    /// a run's end set off: for example, a repository update.
    pub fn busy(&self) -> bool {
        self.jobs.load(std::sync::atomic::Ordering::SeqCst) > 0
    }

    /// Counts a job as begun, until the guard is dropped.
    pub(crate) fn job(&self) -> Job {
        self.jobs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Job(self.jobs.clone())
    }

    /// Reserve an idle session before starting a turn or publishing.
    /// During an external status poll a busy session can simply retry.
    fn try_claim(&self, run: &RunId) -> Option<Claim> {
        let number = going::number();
        self.run_table()
            .entry(run)
            .turn
            .claim(number)
            .then(|| Claim {
                run_table: self.run_table.clone(),
                run: run.clone(),
                number,
            })
    }

    async fn claim_open(&self, run: &RunId) -> anyhow::Result<Claim> {
        // RunEnd can arrive before the previous turn finishes teardown.
        self.settle(run).await;
        let claim = self
            .try_claim(run)
            .ok_or_else(|| anyhow::anyhow!("The run is still going"))?;
        self.refuse_ended(run).await?;
        Ok(claim)
    }

    pub fn is_running(&self, run: &RunId) -> bool {
        self.run_table()
            .get(run)
            .is_some_and(|entry| entry.turn.control().is_some())
    }

    /// Private files for sessions without a checkout.
    pub(super) fn runs_dir(&self) -> PathBuf {
        self.config.runs_dir()
    }

    /// The workspace `run` works in, if it started in this session.
    pub async fn workspace(&self, run: &RunId) -> Option<PathBuf> {
        self.session(run, |local| local.workspace.clone())
    }

    /// What the workspace shows beyond runs: the agent's plugins and the
    /// store.
    pub async fn catalog(&self) -> Catalog {
        let mut plugins = vec![PluginInfo {
            name: "workspace".into(),
            description: "Gives each run an isolated workspace and a commit \
                          per turn."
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
        let (checkouts, list, maintenance) = {
            let cat = self.catalog_state();
            (
                cat.checkouts.clone(),
                cat.list.clone(),
                cat.maintenance.clone(),
            )
        };
        let mut repos = Vec::with_capacity(list.entries().len());
        for listed in list.entries() {
            let mut repo = listed.describe();
            if listed.registered() {
                if let Some(repository) =
                    checkouts.get(&listed.id).and_then(|cell| cell.get())
                {
                    repo.trunk = repository.trunk_name().await.ok();
                }
                repo.open_prs = self.open_pr_count(listed);
            }
            repos.push(repo);
        }
        let cx = self.host_cx();
        let stored =
            self.settings.lock().expect("not poisoned").plugins.clone();
        let (registered, plugin_data, settings) =
            crate::hosted::catalog(&self.hosted, &cx, stored).await;
        plugins.extend(registered);
        let mut owners = crate::catalog::OwnerCatalog::new(cx.owners());
        if let Some(views) = cx
            .services
            .get::<Arc<dyn heiko_ui_plugin::luau::OwnerViews>>()
        {
            for (id, owner) in owners.iter_mut() {
                owner.data = views.load(id).await;
            }
        }
        // The person: their account on the forge, else their user on
        // this machine.
        let forge = self.forge();
        let signed_in = match &forge {
            Some(forge) => forge.signed_in().await,
            None => None,
        };
        let person = signed_in
            .clone()
            .or_else(|| std::env::var("USER").ok())
            .or_else(|| std::env::var("LOGNAME").ok())
            .unwrap_or_default();
        Catalog {
            person,
            plugin_data,
            settings,
            plugins,
            owners: Some(owners),
            repos,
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
            forge: forge.map(|forge| forge.name().to_owned()),
            slots: self.slot_infos(),
            maintenance,
            models: self.models(),
            jobs: self
                .plugin_jobs
                .as_ref()
                .map(|jobs| jobs.running())
                .unwrap_or_default(),
        }
    }

    /// Both fresh and resumed sessions use the same model, artifact
    /// store and plugin pipeline. Only checkout acquisition needs VCS.
    async fn agent_for_run(
        &self,
        choice: &ModelChoice,
        target: &entering::Target,
        id: &RunId,
        issue: Option<IssueId>,
    ) -> anyhow::Result<entering::Built> {
        if self.supplied.is_none() && !self.signed_in() {
            anyhow::bail!(
                "heiko has no model plan to run on. Sign in to a provider on \
                 the Models screen and try again."
            );
        }
        let registered = self.registered(target);
        let entering::Resources {
            dir,
            mut services,
            plugins,
        } = target.open(self, id).await?;
        let artifacts_dir = id.artifact_dir(&self.config.shared_dir());
        let artifacts = tokio::task::spawn_blocking(move || {
            heiko_artifacts::Bytes::new(
                artifacts_dir,
                heiko_artifacts::Quotas::default(),
            )
        })
        .await??;
        let is_external = self.is_external_model(&choice.model);
        anyhow::ensure!(
            !is_external || target.owner.actor().is_none(),
            "An autonomous session needs an in-process model"
        );
        let instructions = registered.instructions(is_external);
        let wake = {
            let (events, session) = (self.events.clone(), id.clone());
            heiko_ui_plugin::RunWake(Arc::new(move |wake| {
                let _ = events
                    .send(SessionEvent::ToolCompleted(session.clone(), wake));
            }))
        };
        services = services
            .offer(
                names::WORKSPACE_DIR,
                heiko_ui_plugin::WorkspaceDir(dir.clone()),
            )
            .offer(names::ARTIFACTS, artifacts.clone())
            .offer(names::RUN_WAKE, wake);
        if is_external {
            services = services
                .offer(names::EXTERNAL_AGENT, heiko_ui_plugin::ExternalRun);
        }
        let mut run = registered.run(choice, services);
        let models = self.models();
        let window = models
            .find(&choice.model)
            .map(|option| option.context)
            .or_else(|| find(&choice.model).map(|model| model.context_window));
        let tracking = self.tracking(&mut run, issue.as_ref());
        let plan = SessionPlan {
            choice: choice.clone(),
            access: models.provider_label_for(&choice.model).to_owned(),
            workspace: dir.display().to_string(),
            window,
        };
        let tag = RunTag {
            issue: issue.clone(),
            activation: target.activation(plan.clone()),
            tracking: tracking.clone(),
        };
        let agent = for_model(
            self.base_agent().instructions(instructions),
            choice,
            window,
        )
        .plugin(tag)
        .working_dir(dir.clone());
        let agent = if is_external {
            agent
        } else {
            agent
                .context_mirror_dir(self.config.shared_dir().join("context"))
                .symbolic_io(heiko_agent::symbolic_io::SymbolicIoConfig::new(
                    artifacts,
                ))
        };
        let agent = registered.with_tools(agent, &run, plugins).await?;
        Ok(entering::Built {
            tracking,
            agent,
            run,
            workspace: dir,
            issue,
            plan,
        })
    }

    /// Start a session in a single isolated checkout.
    pub async fn start(
        &self,
        prompt: impl Into<Prompt>,
        choice: &ModelChoice,
        repo: &str,
    ) -> anyhow::Result<RunView> {
        self.start_on(prompt, choice, repo, None).await
    }

    /// Acquire at most one checkout for an agent. This never changes the
    /// owner of a session, an existing chat or the repository itself.
    pub async fn start_as(
        &self,
        prompt: impl Into<Prompt>,
        choice: &ModelChoice,
        id: heiko_ui_plugin::agents::AgentId,
        checkout: Option<&RepoId>,
        issue: Option<IssueId>,
    ) -> anyhow::Result<RunView> {
        self.start_scoped(prompt, choice, &OwnerId::Agent(id), checkout, issue)
            .await
    }

    pub async fn start_scoped(
        &self,
        prompt: impl Into<Prompt>,
        choice: &ModelChoice,
        owner: &OwnerId,
        checkout: Option<&RepoId>,
        issue: Option<IssueId>,
    ) -> anyhow::Result<RunView> {
        let checkout =
            checkout.map(|id| self.acquire(*owner, id)).transpose()?;
        let target = self.target(*owner, checkout, None)?;
        let assignment = match issue {
            Some(issue) => Some(self.open_issue(*owner, issue).await?),
            None => None,
        };
        self.start_session(prompt.into(), choice, target.reserve(assignment))
            .await
    }

    fn target(
        &self,
        owner: OwnerId,
        checkout: Option<Listed>,
        via: Option<heiko_ui_plugin::agents::Hop>,
    ) -> anyhow::Result<entering::Target> {
        Ok(match owner {
            OwnerId::Agent(id) => {
                entering::Target::agent(self.identity(id)?, checkout, via)
            }
            OwnerId::Personal => entering::Target::personal(checkout),
        })
    }

    /// Reopen the exact resources recorded for this session. A missing
    /// checkout must never turn a checkout session into a directory.
    async fn reopen(
        &self,
        run: &RunId,
        origin: &SessionOrigin,
        via: Option<heiko_ui_plugin::agents::Hop>,
    ) -> anyhow::Result<entering::Target> {
        if let Some(id) = origin.inbox()
            && self.agent_control()?.inbox(id).await?.as_ref() == Some(run)
        {
            return Ok(entering::Target::inbox(self.identity(id)?, via, None));
        }
        let checkout = origin
            .checkout
            .as_ref()
            .map(|id| self.checkout_by_id(id))
            .transpose()?;
        self.target(origin.owner, checkout, via)
    }

    /// Acquire a checkout only for the repository requested.
    pub async fn start_on(
        &self,
        prompt: impl Into<Prompt>,
        choice: &ModelChoice,
        repo: &str,
        issue: Option<IssueId>,
    ) -> anyhow::Result<RunView> {
        let prompt = prompt.into();
        let repo = self
            .listed(repo)
            .filter(|listed| listed.registered())
            .ok_or_else(|| anyhow::anyhow!("No repository {repo}"))?;
        self.start_scoped(
            prompt,
            choice,
            &OwnerId::Personal,
            Some(&repo.id),
            issue,
        )
        .await
    }

    async fn start_session(
        &self,
        prompt: Prompt,
        choice: &ModelChoice,
        opening: entering::Reserved,
    ) -> anyhow::Result<RunView> {
        let entering::Reserved {
            target,
            session,
            assignment,
        } = opening;
        let issue = assignment.as_ref().map(|claim| claim.id.clone());
        uploads::keep_uploads(&self.uploads_dir(), &prompt.images).await;
        let choice = &self.models().fit(choice.clone());
        let built = self
            .agent_for_run(choice, &target, session.id(), issue)
            .await?;
        let running = target.admitted(self, || {
            session.start(&built.agent, prompt.clone(), &self.store)
        })?;
        {
            let mut rt = self.run_table();
            rt.entry(&running.id()).unshown = Some(Vec::new());
            self.unshown_count
                .store(rt.unshown_len(), std::sync::atomic::Ordering::Release);
        }
        let (id, started) = self.track(running, &built, choice, None);
        if let Err(error) = started.stored().await {
            self.take_unshown(&id);
            return Err(error);
        }
        if let Err(error) = built.tracking.notify(&id).await {
            // The input is durable. The first turn or its replay can repair the projection.
            eprintln!(
                "{}'s tracker could not record its assignment: {error}",
                id.0
            );
        }
        Ok(built.view(id, &prompt))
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
        let prompt = prompt.into();
        uploads::keep_uploads(&self.uploads_dir(), &prompt.images).await;
        let claim = self.claim_open(run).await?;
        let record = HostRecord::load(&self.store, &run.0).await?;
        // Only a new human request starts an independent chain. Restart
        // notices and background tool results continue the accepted work.
        let via = match prompt.source() {
            heiko_ai::message::InputSource::Person => None,
            _ => record.via,
        };
        let target = self.reopen(run, &record.origin, via).await?;
        // Full chat and paired clients may send a personal composer choice.
        // Only the agent's saved Inbox follows its current settings.
        let assigned;
        let choice = if target.owner.is_inbox() {
            assigned =
                self.conversation_choice(record.origin.owner, Some(run))?;
            &assigned
        } else {
            choice
        };
        self.activate(claim, target, record.issue, prompt, choice)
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
        self.resume(run, Prompt::heiko(prompt), choice).await
    }

    /// Serialize the receipt lookup with acceptance. Even a closed chat
    /// can acknowledge its last delivery after the host restarts.
    async fn receive(
        &self,
        turn: heiko_ui_plugin::Turn,
    ) -> anyhow::Result<heiko_ui_plugin::Waking> {
        use heiko_ui_plugin::Waking;
        let run = RunId(turn.run.as_str().into());
        self.settle(&run).await;
        let Some(claim) = self.try_claim(&run) else {
            return Ok(Waking::Busy);
        };
        let Some(row) = self.store.run(&run.0).await? else {
            return Ok(Waking::Gone);
        };
        let record = HostRecord::for_run(&self.store, &row).await?;
        if record.received(turn.actor.id, turn.request)? {
            return Ok(Waking::Started);
        }
        if stored_ending(&row)?.is_some() {
            return Ok(Waking::Gone);
        }
        let target = entering::Target::inbox(
            self.identity(turn.actor.id)?,
            turn.actor.via,
            Some(turn.request),
        );
        let choice = ModelChoice::new(turn.model, Effort::Exact(turn.effort));
        self.activate(
            claim,
            target,
            record.issue,
            Prompt::from(turn.input),
            &choice,
        )
        .await?;
        Ok(Waking::Started)
    }

    async fn activate(
        &self,
        claim: Claim,
        target: entering::Target,
        issue: Option<IssueId>,
        prompt: Prompt,
        choice: &ModelChoice,
    ) -> anyhow::Result<()> {
        let run = &claim.run;
        if target.checkout().is_some()
            && let OwnerId::Agent(id) = target.owner.id()
        {
            self.agent_control()?
                .before_checkout_resume(id, run)
                .await?;
        }
        self.stop_compacting(run).await;
        let choice = &self.models().fit(choice.clone());
        let built = self.agent_for_run(choice, &target, run, issue).await?;
        let input = Input::from(&prompt);
        let resumed = built.agent.resume(run).start(prompt, &self.store);
        let (_, started) = self.track(resumed, &built, choice, Some(input));
        started.stored().await
    }

    pub(crate) async fn title_of(&self, run: &RunId) -> anyhow::Result<String> {
        let written = self
            .store
            .run(&run.0)
            .await?
            .and_then(|record| record.title);
        match written {
            Some(title) => Ok(title),
            None => {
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
        built: &entering::Built,
        choice: &ModelChoice,
        resume: Option<Input>,
    ) -> (RunId, Started) {
        let id = run.id();
        let turn = going::number();
        self.run_table().entry(&id).turn.start(turn, run.control());
        let model = choice.clone();
        let session = LocalSession {
            checkout: built.run.checkout.as_ref().map(|repo| repo.id.clone()),
            workspace: built.workspace.clone(),
            choice: choice.clone(),
        };
        let resume = resume.map(|input| {
            Box::new(Resumption {
                run: id.clone(),
                plan: built.plan.clone(),
                input,
            })
        });
        let events = self.events.clone();
        let pushes = self.pushes.clone();
        let run_table = self.run_table.clone();
        let settled = self.settled.clone();
        let uploads = self.uploads_dir();
        let (stored, on_stored) = tokio::sync::oneshot::channel();
        self.runtime.spawn(async move {
            let id = run.id();
            let first = run.events().next().await;
            if let Some(start @ RunEvent::RunStart { .. }) = first {
                {
                    let mut table = run_table.lock().expect("not poisoned");
                    let entry = table.entry(&id);
                    entry.turn.stored(turn);
                    entry.session = Some(session);
                    entry.follow_up.finish_starting();
                }
                // One FIFO orders the previous end, the accepted input and
                // the new stream, including automatically resumed turns.
                if let Some(resume) = resume {
                    let _ = events.send(SessionEvent::Resumed(resume));
                }
                let _ = events.send(SessionEvent::Run(start));
                let _ = stored.send(Ok(()));
                let mut ended = false;
                let end = || {
                    let mut table = run_table.lock().expect("not poisoned");
                    let entry = table.entry(&id);
                    let unread = entry.turn.end(turn);
                    entry.follow_up.prepend(unread.into_iter().map(|prompt| {
                        driver::Say::client(prompt, model.clone())
                    }));
                };
                {
                    let mut stream = run.events();
                    while let Some(event) = stream.next().await {
                        let mut images = Vec::new();
                        match &event {
                            RunEvent::RunEnd { .. } => {
                                ended = true;
                                end();
                            }
                            RunEvent::Steered { .. } => {
                                if let Some(prompt) = run_table
                                    .lock()
                                    .expect("not poisoned")
                                    .entry(&id)
                                    .turn
                                    .read(turn)
                                {
                                    images = prompt.images;
                                }
                            }
                            RunEvent::TurnEnd { usage, .. } => {
                                Host::turn_ended(&run_table, &id, usage)
                            }
                            _ => {}
                        }
                        if events.send(SessionEvent::Run(event)).is_err() {
                            break;
                        }
                        if !images.is_empty() {
                            uploads::keep_uploads(&uploads, &images).await;
                            let _ = events.send(SessionEvent::Pictures(
                                id.clone(),
                                images.iter().map(Picture::of).collect(),
                            ));
                        }
                    }
                }
                match run.outcome().await {
                    Ok(outcome) => {
                        for (plugin, body) in outcome.finish_reports {
                            let _ =
                                pushes.send(heiko_ui_plugin::Push::Record {
                                    run: id.clone(),
                                    plugin: plugin.to_string(),
                                    body,
                                });
                        }
                        Host::run_ended(&run_table, &id, outcome.request);
                    }
                    Err(error) if !ended => {
                        end();
                        let _ =
                            events.send(SessionEvent::Run(RunEvent::RunEnd {
                                run: id.clone(),
                                stop: heiko_agent::event::StopReason::Error(
                                    error.to_string(),
                                ),
                                cost: 0.0,
                            }));
                    }
                    Err(error) => {
                        eprintln!("heiko-ui: run {} failed: {error}", id.0)
                    }
                }
            } else {
                let why = run
                    .outcome()
                    .await
                    .err()
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| {
                        "The session never stored its first message".into()
                    });
                run_table
                    .lock()
                    .expect("not poisoned")
                    .entry(&id)
                    .turn
                    .finish(turn);
                settled.notify_waiters();
                let _ = stored.send(Err(why));
                return;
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
        (id, Started(on_stored))
    }

    /// The model `run` last ran on.
    pub fn choice_of(&self, run: &RunId) -> ModelChoice {
        self.session(run, |local| local.choice.clone())
            .unwrap_or_else(|| {
                ModelChoice::new(self.default_model(), Effort::default())
            })
    }

    pub async fn wakeable(&self, run: &RunId) -> anyhow::Result<bool> {
        let Some(record) = self.store.run(&run.0).await? else {
            return Ok(false);
        };
        Ok(record.origin.is_some() && stored_ending(&record)?.is_none())
    }

    pub async fn ending_of(
        &self,
        run: &RunId,
    ) -> anyhow::Result<Option<Ending>> {
        match self.store.run(&run.0).await? {
            Some(record) => stored_ending(&record),
            None => Ok(None),
        }
    }

    async fn refuse_ended(&self, run: &RunId) -> anyhow::Result<()> {
        if self.ending_of(run).await?.is_some() {
            anyhow::bail!("This change is closed. Start a new run.");
        }
        Ok(())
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

    /// Stops an active run.
    pub fn cancel(&self, run: &RunId) {
        if let Some(control) =
            self.run_table().get(run).and_then(|e| e.turn.control())
        {
            control.cancel();
        }
    }
}

/// Who has a run of this session ([`going::Turn`]).
type Turn = going::Turn<RunControl>;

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

/// Ordered events from one host. A review points at the latest durable state.
#[derive(Debug)]
pub enum SessionEvent {
    Run(RunEvent),
    Resumed(Box<Resumption>),
    Review(RunId),
    ToolCompleted(RunId, heiko_ui_plugin::Wake),
    Pictures(RunId, Vec<Picture>),
}

pub type SessionEvents = mpsc::UnboundedReceiver<SessionEvent>;

/// One-shot receiver halves created alongside a [`Host`] and consumed once
/// when the host's event loop starts ([`Host::drive`],
/// [`Host::attach_headless`], or [`crate::serve::serve`]).
///
/// Keeping these receivers out of [`Host`] makes missing-receiver fallbacks
/// and double-attach states unrepresentable at compile time.
pub struct HostWiring {
    events: SessionEvents,
    pushed: mpsc::UnboundedReceiver<heiko_ui_plugin::Push>,
    asked: mpsc::UnboundedReceiver<conversations::Ask>,
    mirrored: crate::mirror::Mirrored,
}

impl HostWiring {
    /// Borrows the underlying [`SessionEvents`] stream for tests that poll
    /// session events directly without starting [`Host::drive`].
    pub fn events_mut(&mut self) -> &mut SessionEvents {
        &mut self.events
    }

    /// Attempts to receive the next [`SessionEvent`] without blocking.
    pub fn try_recv(
        &mut self,
    ) -> Result<SessionEvent, mpsc::error::TryRecvError> {
        self.events.try_recv()
    }
}

struct Started(tokio::sync::oneshot::Receiver<Result<(), String>>);

impl Started {
    async fn stored(self) -> anyhow::Result<()> {
        self.0
            .await?
            .map_err(|why| anyhow::anyhow!("The chat did not start: {why}"))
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

    #[test]
    fn concurrent_session_reservations_never_reuse_a_workspace() {
        let mut names = std::collections::HashSet::new();
        for _ in 0..1000 {
            let session = NewSession::reserve();
            let name = session.id().storage_key();
            let restored = RunId(session.id().0.to_string().into());
            assert_eq!(restored.storage_key(), name);
            assert!(names.insert(name));
        }
        for id in ["", "..", "../../outside", "/absolute/path", "a\\b", "x\0y"]
        {
            let key = RunId(id.into()).storage_key();
            assert!(key.starts_with("s-"));
            assert!(key[2..].bytes().all(|byte| byte.is_ascii_hexdigit()));
        }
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

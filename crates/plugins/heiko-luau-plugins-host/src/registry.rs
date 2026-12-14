//! The plugins the host has active, read from the plugins repository's
//! trunk (ADR 0027).
//!
//! The registry watches trunk. When it moves, each plugin's folder at
//! the new commit is loaded and tested, and activates by itself unless
//! its tests fail or it reaches further than the version the person
//! allowed; then the version before stays active, and the Plugins
//! screen says why. A run takes the plugins active before each of its
//! model requests, so a change reaches runs already going.
//!
//! A run in the plugins repository has its own workspace's versions
//! too ([`Registry::in_workspace`]): a plugin it wrote or changed works
//! for it as soon as that version's tests pass, before it lands, and for
//! every other run once it lands on trunk.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, RwLock},
    time::Duration,
};

pub use heiko_luau_plugins::{
    REPO,
    repository::{ROOT, first_files},
};
use heiko_ui_plugin::{
    HostCx,
    PluginHost,
    vcs::{Open, Repository, Vcs},
};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::{
    Declaration,
    Entry,
    Overview,
    Standing,
    agent::Active,
    runtime::{Files, Loaded, load},
};

pub mod agent_effects;
pub mod client_authority;
pub mod client_edit_base;
pub mod client_graph;
mod client_installed;
pub mod client_operations;
mod client_patch;
mod client_publication;
pub mod client_records;
pub mod external_effects;
pub mod outputs_effects;
mod title_policy;

pub use client_publication::ClientPublication;
pub use title_policy::{TitlePolicy, UnavailableTitlePolicy};

/// How often trunk is read for a change.
const POLL: Duration = Duration::from_secs(2);

/// The version of a plugin the person allowed: what it declared.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Allowed {
    digest: String,
    declaration: Declaration,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    presentation: Option<BTreeMap<String, heiko_ui_client::resolve::PublicPin>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_archive: Option<String>,
}

/// The host's Luau plugins. Clones share them.
#[derive(Clone)]
pub struct Registry(Arc<Shared>);

struct Shared {
    root: PathBuf,
    /// Repository operations provided via `heiko.vcs` (ADR 0069).
    vcs: std::sync::OnceLock<Arc<dyn Vcs>>,
    /// Where what the person allowed is kept.
    allowed_path: PathBuf,
    /// Where the plugins the person disabled are kept (ADR 0066).
    disabled_path: PathBuf,
    /// Held while trunk's plugins are read again or one is allowed: each
    /// reads what was allowed and writes it, so one never loses the
    /// other's.
    allowing: tokio::sync::Mutex<()>,
    /// The mailbox of each plugin in each run going on, by run and plugin
    /// (ADR 0056): where an interface's action goes.
    live: std::sync::Mutex<
        std::collections::HashMap<
            (String, String),
            std::sync::Weak<crate::mailbox::Mailbox>,
        >,
    >,
    /// The mailbox of each plugin in each run not going on that an action
    /// came to (ADR 0056), the latest last: made from the run's model as
    /// the first comes, then the model every later action of it goes on,
    /// whatever an interface folded meanwhile. The [`IDLE`] latest are
    /// kept; one is let go as its run goes on again.
    idle: std::sync::Mutex<Vec<(RunPlugin, Arc<Idle>)>>,
    state: RwLock<State>,
    client_service_policy: RwLock<client_authority::Policy>,
    agent_creation_revision:
        RwLock<heiko_ui_client::operation::create::confirmation::GrantRevision>,
    external_effects: OnceLock<external_effects::Effects>,
    bundled_agent_form: OnceLock<(
        String,
        heiko_ui_client::operation::create::confirmation::GrantRevision,
    )>,
    bundled_issue_edit: OnceLock<Option<heiko_ui_client::resolve::PublicPin>>,
    shared_client_graphs: RwLock<BTreeMap<String, client_graph::SharedEntry>>,
    client_archive: std::sync::Mutex<Option<heiko_ui_client::bundle::Verified>>,
    title_policy: RwLock<Option<String>>,
    title_policy_settings: Option<heiko_ui_plugin::SavedSettings>,
    /// Versions read from runs' workspaces, by their files' digest: how
    /// loading and testing them went, which their files alone decide.
    /// Each is loaded and tested once; what it may reach is weighed
    /// against what is allowed as it is each time.
    tried: std::sync::Mutex<BTreeMap<String, Tried>>,
    /// Asks the interface to draw the catalog again.
    refresh: Box<dyn Fn() + Send + Sync>,
    /// The person's settings, as they are now.
    settings: Box<dyn Fn() -> heiko_luau_plugins::LuauSettings + Send + Sync>,
    /// The Luau plugins heiko comes with, loaded.
    built_in: Vec<Loaded>,
    /// Built-in plugins shipped disabled by default before `disabled.json`
    /// is written.
    default_disabled: BTreeSet<String>,
    /// heiko's configuration directory, where each plugin's secrets are.
    config: Option<PathBuf>,
    /// The host's runtime, for hooks called from outside it.
    runtime: Option<tokio::runtime::Handle>,
    /// The person's model, for `infer` in hooks outside any run.
    model: Option<heiko_ui_plugin::Model>,
    /// The host's decider, for `decide` in hooks outside any run (ADR 0067).
    decide: Option<Arc<dyn heiko_decide::Decider>>,
    /// Each plugin's store in each project.
    stores: Arc<crate::store::Stores>,
    /// Each plugin's full-text search index in each project.
    searches: Arc<crate::search::SearchIndexes>,
    /// Where each plugin's blobs are kept (`ctx.blobs`).
    blobs: PathBuf,
    /// The person's skills folder, as the host has it (`uses.files`'
    /// `skills`, ADR 0050 gap K).
    skills: Option<PathBuf>,
    /// Override for the person's home folder (`~/` paths in `uses.files`),
    /// when configured on the host (e.g. `HostConfig.home`).
    home: Option<PathBuf>,
    /// Heiko's shared data directory, as the host has it (`HostCx::dir`):
    /// a tempdir in tests so plugins never write into `~/.local/share/heiko`.
    data: Option<PathBuf>,
    /// Known repository directories (`uses.files`' `repository`, ADR 0050
    /// gap L), the repositories heiko currently lists and the projects
    /// they are in (ADR 0075), updated together.
    repos: RwLock<RepoSnapshot>,
    /// What runs' tools ask the person to allow, waiting for an answer.
    allows: crate::chats::Allows,
    /// The forms runs' tools ask the person, waiting for the answers.
    forms: crate::forms::Forms,
    /// The host's chats, which what the person allows starts or steers.
    chats: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
    /// Autonomous-agent runtime control bridge (`heiko.agents`, ADR 0071).
    agents:
        std::sync::OnceLock<Arc<dyn heiko_ui_plugin::agents::AgentsControl>>,
    /// Background watcher and job-ticker tasks aborted when the registry drops.
    background: BackgroundTasks,
    /// Monotonic counter bumped whenever any plugin's SQLite store commits a
    /// write or plugin state changes, invalidating cached `project_data` views.
    project_data_gen: Arc<std::sync::atomic::AtomicU64>,
}

#[derive(Default)]
struct RepoSnapshot {
    /// heiko's directory for each repository it was told of, by name.
    known: Vec<(String, PathBuf)>,
    /// The repositories heiko lists, of every project.
    listed: Vec<heiko_ui_plugin::RepoCtx>,
    /// The projects it was told of, each with its repositories: what a
    /// project's id is resolved to.
    projects: Vec<heiko_ui_plugin::ProjectCtx>,
}

/// A weak handle to a [`Registry`] for background tasks that should stop
/// when the registry is dropped.
pub(crate) struct WeakRegistry(std::sync::Weak<Shared>);

impl WeakRegistry {
    pub(crate) fn upgrade(&self) -> Option<Registry> {
        self.0.upgrade().map(Registry)
    }
}

#[derive(Default)]
struct BackgroundTasks(std::sync::Mutex<Vec<tokio::task::AbortHandle>>);

impl BackgroundTasks {
    fn push(&self, handle: tokio::task::AbortHandle) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(handle);
    }
}

impl Drop for BackgroundTasks {
    fn drop(&mut self) {
        for handle in std::mem::take(
            &mut *self.0.lock().unwrap_or_else(|e| e.into_inner()),
        ) {
            handle.abort();
        }
    }
}

/// How loading and testing a workspace's version went.
#[derive(Clone)]
enum Tried {
    /// It does not load, or its tests fail.
    Broken,
    Passed(Box<Loaded>),
}

/// A version of trunk's that is not active.
#[derive(Clone)]
enum Held {
    /// It reaches further than the person allowed: they may allow it.
    Waiting(Loaded),
    /// Its tests fail: nothing allows it.
    Failing(Loaded),
}

impl Held {
    fn loaded(&self) -> &Loaded {
        match self {
            Self::Waiting(loaded) | Self::Failing(loaded) => loaded,
        }
    }
}

#[derive(Default)]
struct State {
    overview: Overview,
    active: Vec<Active>,
    /// Versions not active, by plugin: waiting for the person, or
    /// failing their tests.
    waiting: BTreeMap<String, Held>,
    presentations: BTreeMap<String, client_installed::Presentation>,
    waiting_presentations: BTreeMap<String, client_installed::Presentation>,
    /// Each plugin's files on trunk, by their digest, whatever its
    /// standing: what a workspace's plugins are told apart from.
    trunk: BTreeMap<String, String>,
    /// The Luau plugins heiko comes with, loaded.
    built_in: Vec<(Entry, Active)>,
    /// Plugins the person disabled, by name (ADR 0066).
    disabled: BTreeSet<String>,
    /// Whether `disabled` reflects a confirmed preference state (fresh install
    /// `NotFound`, a valid `disabled.json` read, or a durable save). When false
    /// alongside `preferences_error`, startup fails closed instead of
    /// reactivating plugins from defaults.
    disabled_confirmed: bool,
    /// Recovery status surfaced when `disabled.json` is unreadable or
    /// malformed; cleared once preferences are read or saved cleanly.
    preferences_error: Option<String>,
    /// What each active plugin's `app` kept, by plugin, and when it was
    /// read (ADR 0050, gap K).
    app: Option<(
        std::time::Instant,
        BTreeMap<String, heiko_luau_plugins::AppView>,
    )>,
    /// Cached `project_data` per project id, keyed by store-write generation,
    /// timestamp (`APP_EVERY` TTL for external file changes), and effective
    /// Luau settings so catalog rebuilds unrelated to plugin stores avoid
    /// re-running Luau VMs.
    project_data: BTreeMap<
        String,
        (
            u64,
            std::time::Instant,
            heiko_luau_plugins::LuauSettings,
            heiko_luau_plugins::ProjectValues,
        ),
    >,
}

/// How long what `app` kept is drawn before it is read again.
const APP_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// One of a plugin's actions to carry out ([`Registry::action`]): on the
/// `state` the plugin has in `run`, which belongs to the project with
/// the id `project` and works in its repositories with the ids `repos`
/// (its home first), under the person's `settings` for it.
#[derive(Clone)]
pub struct ActionCall<'a> {
    pub plugin: &'a str,
    pub action: &'a str,
    pub args: &'a serde_json::Value,
    pub run: &'a str,
    pub project: Option<&'a str>,
    pub repos: &'a [String],
    pub state: &'a serde_json::Value,
    pub settings: Option<&'a serde_json::Value>,
    /// What it asks of the chats goes to.
    pub chats: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
    /// The host's decider, for a plugin that uses it.
    pub decide: Option<Arc<dyn heiko_decide::Decider>>,
    /// Whether the run is going on, and a decider key saved, as the
    /// interface that asked sees them: `ctx.run.live` and `ctx.run.decide`.
    pub live: bool,
    pub keyed: bool,
}

impl PluginHost for Registry {
    async fn new(cx: &HostCx) -> anyhow::Result<Self> {
        // The skill runs read to write a plugin, as this build has it.
        let skills = cx.dir.join(heiko_ui_plugin::SHIPPED_SKILLS);
        tokio::task::spawn_blocking(move || crate::skill::install(&skills))
            .await??;
        let refresher = cx.refresher();
        let saved =
            cx.services.get::<heiko_ui_plugin::SavedSettings>().cloned();
        let mut registry = Self::at(
            cx.dir.join(ROOT),
            cx.plugin_dir(crate::NAME).join("allowed.json"),
            move || refresher(),
        );
        Arc::get_mut(&mut registry.0)
            .expect("registry is still local")
            .title_policy_settings = saved.clone();
        let registry = registry
            .with_settings(move || {
                saved
                    .as_ref()
                    .and_then(|saved| saved.read(crate::NAME, None))
                    .and_then(|value| serde_json::from_value(value).ok())
                    .unwrap_or_default()
            })
            .with_built_in(
                crate::built_in::loaded()
                    .await
                    .map_err(anyhow::Error::msg)?,
            )
            .with_default_disabled(
                crate::built_in::default_disabled()
                    .await
                    .map_err(anyhow::Error::msg)?,
            )
            .with_chats(cx.conversations());
        let registry = match cx.config_dir() {
            Some(config) => registry.with_config(config.to_owned()),
            None => registry,
        }
        .with_runtime(cx.runtime.clone());
        let registry = match cx.services.get::<heiko_ui_plugin::Model>() {
            Some(model) => registry.with_model(model.clone()),
            None => registry,
        };
        let registry = match cx
            .services
            .get::<Arc<dyn heiko_decide::Decider>>()
            .cloned()
        {
            Some(decide) => registry.with_decide(decide),
            None => registry,
        };
        // What draws from a store draws again once a hook wrote it.
        let changer = cx.refresher();
        let project_data_gen = registry.0.project_data_gen.clone();
        let registry = registry.with_stores(Arc::new(
            crate::store::Stores::at(cx.plugin_dir(crate::NAME).join("stores"))
                .with_changed(Arc::new(move || {
                    project_data_gen
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    changer();
                })),
        ));
        let registry =
            registry.with_searches(Arc::new(crate::search::SearchIndexes::at(
                cx.plugin_dir(crate::NAME).join("search"),
            )));
        let registry =
            registry.with_blobs(cx.plugin_dir(crate::NAME).join("blobs"));
        let registry = registry
            .with_skills(
                cx.services
                    .get::<heiko_ui_plugin::SkillsDir>()
                    .map(|dir| dir.0.clone()),
            )
            .with_home(cx.home().map(std::path::Path::to_path_buf))
            .with_data(cx.dir.clone());
        let registry = match cx.services.get::<Arc<dyn Vcs>>().cloned() {
            Some(vcs) => registry.with_vcs(vcs),
            None => registry,
        };
        registry.load_built_in().await;
        let weak = Arc::downgrade(&registry.0);
        let task = cx.runtime.spawn(async move {
            Registry::watch_weak(weak).await;
        });
        registry.track_task(task.abort_handle());
        Ok(registry)
    }
}

impl Registry {
    /// A registry of the plugins repository at `root`, keeping what the
    /// person allowed at `allowed`; `refresh` redraws the catalog.
    /// Empty until it reads trunk via the bound [`Vcs`] service.
    pub fn at(
        root: PathBuf,
        allowed: PathBuf,
        refresh: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let disabled_path = allowed.with_file_name("disabled.json");
        let project_data_gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let bump = project_data_gen.clone();
        Self(Arc::new(Shared {
            root,
            vcs: std::sync::OnceLock::new(),
            allowed_path: allowed,
            disabled_path,
            allowing: tokio::sync::Mutex::new(()),
            live: Default::default(),
            idle: Default::default(),
            state: RwLock::default(),
            client_service_policy: RwLock::default(),
            agent_creation_revision: RwLock::default(),
            external_effects: OnceLock::new(),
            bundled_agent_form: OnceLock::new(),
            bundled_issue_edit: OnceLock::new(),
            shared_client_graphs: RwLock::default(),
            client_archive: std::sync::Mutex::default(),
            title_policy: RwLock::default(),
            title_policy_settings: None,
            tried: std::sync::Mutex::default(),
            built_in: Vec::new(),
            default_disabled: BTreeSet::new(),
            refresh: Box::new(refresh),
            settings: Box::new(Default::default),
            config: None,
            runtime: None,
            model: None,
            decide: None,
            stores: Arc::new(crate::store::Stores::memory().with_changed(
                Arc::new(move || {
                    bump.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }),
            )),
            searches: Arc::new(crate::search::SearchIndexes::in_memory()),
            blobs: std::env::temp_dir().join("heiko-luau-blobs"),
            skills: None,
            home: None,
            data: None,
            repos: RwLock::default(),
            allows: crate::chats::Allows::default(),
            forms: crate::forms::Forms::default(),
            chats: None,
            agents: std::sync::OnceLock::new(),
            background: BackgroundTasks::default(),
            project_data_gen,
        }))
    }

    /// Registers a background task to be aborted when this registry drops.
    pub(crate) fn track_task(&self, handle: tokio::task::AbortHandle) {
        self.0.background.push(handle);
    }

    /// A weak handle for background loops so they do not keep the registry
    /// alive past host drop.
    pub(crate) fn downgrade(&self) -> WeakRegistry {
        WeakRegistry(Arc::downgrade(&self.0))
    }

    /// The registry, starting and steering the host's `chats`.
    pub fn with_chats(
        self,
        chats: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
    ) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("the chats are given before the registry is shared");
        Self(Arc::new(Shared { chats, ..shared }))
    }

    /// Sets heiko's shared data directory (`HostCx::dir`).
    pub fn with_data(self, data: PathBuf) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("the data dir is given before the registry is shared");
        Self(Arc::new(Shared {
            data: Some(data),
            ..shared
        }))
    }

    pub(crate) fn data_dir(&self) -> Option<PathBuf> {
        self.0.data.clone()
    }

    fn record_known_repositories(
        known: &mut Vec<(String, PathBuf)>,
        repos: &[heiko_ui_plugin::RepoCtx],
    ) {
        for repo in repos {
            match known.iter_mut().find(|(name, _)| name == &repo.name) {
                Some(found) => found.1 = repo.dir.clone(),
                None => known.push((repo.name.clone(), repo.dir.clone())),
            }
        }
    }

    /// Takes `project` as it is now, with its repositories and heiko's
    /// directory for each: what a hook of the project reads as
    /// `env.project` and `env.run.repos`, and reaches as its `repository`
    /// folders. A run's host and a project's `project_data` tell it of
    /// theirs before the host lists them all.
    pub fn knows_project(&self, project: &heiko_ui_plugin::ProjectCtx) {
        let mut snapshot = self.0.repos.write().expect("not poisoned");
        Self::record_known_repositories(&mut snapshot.known, &project.repos);
        match snapshot
            .projects
            .iter_mut()
            .find(|known| known.id == project.id)
        {
            Some(known) => *known = project.clone(),
            None => snapshot.projects.push(project.clone()),
        }
    }

    /// Takes `projects` as the projects heiko lists, each with its
    /// repositories: what a project's id is resolved to, what
    /// `ctx.files.repositories` gives (every repository, with its
    /// project's id), and heiko's directory for each.
    pub fn lists_projects(&self, projects: &[heiko_ui_plugin::ProjectCtx]) {
        let mut snapshot = self.0.repos.write().expect("not poisoned");
        let listed: Vec<heiko_ui_plugin::RepoCtx> = projects
            .iter()
            .flat_map(|project| project.repos.iter().cloned())
            .collect();
        Self::record_known_repositories(&mut snapshot.known, &listed);
        snapshot.listed = listed;
        snapshot.projects = projects.to_vec();
    }

    /// The project with the id `id`, as the registry was last told of it.
    pub fn project_ctx(&self, id: &str) -> Option<heiko_ui_plugin::ProjectCtx> {
        self.0
            .repos
            .read()
            .expect("not poisoned")
            .projects
            .iter()
            .find(|project| project.id.0 == id)
            .cloned()
    }

    /// The project with the id `id` as a hook reads it: as the registry
    /// was told of it, else under its id with no repositories.
    pub(crate) fn project_at(&self, id: &str) -> crate::place::ProjectAt {
        self.project_ctx(id).map_or_else(
            || crate::place::ProjectAt::unlisted(id),
            |project| crate::place::ProjectAt::from(&project),
        )
    }

    /// The repositories heiko lists, of every project.
    pub fn listed(&self) -> Vec<heiko_ui_plugin::RepoCtx> {
        self.0.repos.read().expect("not poisoned").listed.clone()
    }

    /// What `ctx.files` reaches of `declaration`'s folders in a hook
    /// outside a run, in the project with the id `project` when it is in
    /// one: none when `uses.files` names none. Its `repository` folders
    /// are the project's first repository's, and reached in its others
    /// too.
    pub fn files_for(
        &self,
        declaration: &heiko_luau_plugins::Declaration,
        project: Option<&str>,
    ) -> Option<crate::files::Files> {
        self.files_at(declaration, project, None)
    }

    /// [`Self::files_for`], its `repository` folders those of the
    /// project's repository with the id `home` when it has one: the home
    /// of the run an action is carried out on.
    fn files_at(
        &self,
        declaration: &heiko_luau_plugins::Declaration,
        project: Option<&str>,
        home: Option<&str>,
    ) -> Option<crate::files::Files> {
        if declaration.uses.files.is_empty() {
            return None;
        }
        let snapshot = self.0.repos.read().expect("not poisoned");
        let mut repos: Vec<&heiko_ui_plugin::RepoCtx> = project
            .and_then(|id| {
                snapshot.projects.iter().find(|known| known.id.0 == id)
            })
            .map(|project| project.repos.iter().collect())
            .unwrap_or_default();
        if let Some(at) = home
            .and_then(|home| repos.iter().position(|repo| &*repo.id.0 == home))
        {
            let home = repos.remove(at);
            repos.insert(0, home);
        }
        // By name, the repositories a hook finds: its project's own, or
        // outside any project every one heiko knows.
        let by_name = match project {
            Some(_) => repos
                .iter()
                .map(|repo| (repo.name.clone(), repo.dir.clone()))
                .collect(),
            None => snapshot.known.clone(),
        };
        let mut dirs = repos
            .into_iter()
            .map(|repo| repo.dir.clone())
            .collect::<Vec<_>>()
            .into_iter();
        let repository = dirs.next();
        // Its blobs in the project, for an action or a page that saves one.
        let blobs = project.map(|project| {
            crate::files::blobs_dir(&self.0.blobs, &declaration.name, project)
        });
        let files =
            crate::files::Files::new(&declaration.uses.files, None, blobs)
                .writing(&declaration.uses.writes)
                .with_package(crate::runtime::package_dir(&declaration.name))
                .with_skills(self.0.skills.clone())
                .with_home(self.0.home.clone())
                .with_repository(repository)
                .with_siblings(dirs.collect())
                .with_repositories(by_name)
                .with_listed(&snapshot.listed)
                .with_changed(self.files_changed());
        drop(snapshot);
        Some(match &self.0.data {
            Some(data) => files.with_data(data.clone()),
            None => files,
        })
    }

    /// Callback that invalidates cached `project_data` and `app_views` whenever a
    /// plugin mutates files under `uses.writes`.
    pub fn files_changed(&self) -> Arc<dyn Fn() + Send + Sync> {
        let weak = Arc::downgrade(&self.0);
        Arc::new(move || {
            if let Some(shared) = weak.upgrade() {
                shared
                    .project_data_gen
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                shared.state.write().expect("not poisoned").app = None;
            }
        })
    }

    /// `reach`, with `ctx.files` too when `declaration`'s `uses.files`
    /// names folders, in the project with the id `project` when the hook
    /// is in one.
    pub fn with_files(
        &self,
        declaration: &heiko_luau_plugins::Declaration,
        project: Option<&str>,
        reach: Arc<dyn crate::runtime::Reach>,
    ) -> Arc<dyn crate::runtime::Reach> {
        self.with_files_at(declaration, project, None, reach)
    }

    fn with_files_at(
        &self,
        declaration: &heiko_luau_plugins::Declaration,
        project: Option<&str>,
        home: Option<&str>,
        reach: Arc<dyn crate::runtime::Reach>,
    ) -> Arc<dyn crate::runtime::Reach> {
        match self.files_at(declaration, project, home) {
            Some(files) => Arc::new(crate::runtime::WithFiles {
                reach,
                files: Arc::new(files),
            }),
            None => reach,
        }
    }

    /// The host's chats, when it has them.
    pub fn chats(&self) -> Option<Arc<dyn heiko_ui_plugin::Conversations>> {
        self.0.chats.clone()
    }

    /// The registry, keeping each plugin's stores in `stores`.
    pub fn with_stores(self, stores: Arc<crate::store::Stores>) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("the stores are given before the registry is shared");
        Self(Arc::new(Shared { stores, ..shared }))
    }

    /// The registry, keeping each plugin's full-text search indexes in `searches`.
    pub fn with_searches(
        self,
        searches: Arc<crate::search::SearchIndexes>,
    ) -> Self {
        let shared = Arc::into_inner(self.0).expect(
            "the search indexes are given before the registry is shared",
        );
        Self(Arc::new(Shared { searches, ..shared }))
    }

    pub fn with_external_effects(
        self,
        handler: Arc<dyn external_effects::Handler>,
    ) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("the external effect handler is given before the registry is shared");
        Self(Arc::new(Shared {
            external_effects: OnceLock::from(external_effects::Effects::new(
                handler,
            )),
            ..shared
        }))
    }

    fn external_effects(&self) -> Option<&external_effects::Effects> {
        if let Some(effects) = self.0.external_effects.get() {
            return Some(effects);
        }
        self.0.agents.get()?;
        Some(self.0.external_effects.get_or_init(|| {
            external_effects::Effects::new(Arc::new(
                agent_effects::AgentEffects(Arc::downgrade(&self.0)),
            ))
        }))
    }

    pub async fn recover_external_effects(
        &self,
        host: &str,
    ) -> Result<(), heiko_ui_plugin::client_services::Error> {
        if let Some(effects) = self.external_effects() {
            effects.recover_host(self, host).await?;
        }
        Ok(())
    }

    /// Each plugin's store in each project.
    pub fn stores(&self) -> Arc<crate::store::Stores> {
        self.0.stores.clone()
    }

    /// Each plugin's full-text search index in each project.
    pub fn searches(&self) -> Arc<crate::search::SearchIndexes> {
        self.0.searches.clone()
    }

    /// The registry, keeping each plugin's blobs under `dir`
    /// (`ctx.blobs`).
    pub fn with_skills(self, dir: Option<PathBuf>) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("the skills folder is given before the registry is shared");
        Self(Arc::new(Shared {
            skills: dir,
            ..shared
        }))
    }

    pub fn with_home(self, dir: Option<PathBuf>) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("the home folder is given before the registry is shared");
        Self(Arc::new(Shared {
            home: dir,
            ..shared
        }))
    }

    pub fn home(&self) -> Option<PathBuf> {
        self.0.home.clone()
    }

    pub fn with_blobs(self, dir: PathBuf) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("the blobs are given before the registry is shared");
        Self(Arc::new(Shared {
            blobs: dir,
            ..shared
        }))
    }

    /// Where each plugin's blobs are, by plugin and project.
    pub fn blobs(&self) -> PathBuf {
        self.0.blobs.clone()
    }

    /// What runs' tools ask the person to allow, waiting for an answer.
    pub fn allows(&self) -> crate::chats::Allows {
        self.0.allows.clone()
    }

    /// The forms runs' tools ask the person, waiting for the answers.
    pub fn forms(&self) -> crate::forms::Forms {
        self.0.forms.clone()
    }

    /// Binds the autonomous-agent runtime control bridge once available (`resume`).
    pub fn bind_agents(
        &self,
        agents: Arc<dyn heiko_ui_plugin::agents::AgentsControl>,
    ) {
        let _ = self.0.agents.set(agents);
    }

    /// The bound autonomous-agent runtime control bridge, if any.
    pub fn agents(
        &self,
    ) -> Option<Arc<dyn heiko_ui_plugin::agents::AgentsControl>> {
        self.0.agents.get().cloned()
    }

    /// `plugin`'s store in the project with the id `project`, or of the
    /// app with none, when its declaration uses one.
    pub async fn store_of(
        &self,
        declaration: &crate::Declaration,
        project: Option<&str>,
    ) -> Option<crate::runtime::StoreRef> {
        if !declaration.uses.store {
            return None;
        }
        let project = project.unwrap_or(crate::store::APP);
        let store = self.0.stores.of(&declaration.name, project).await.ok()?;
        Some(crate::runtime::StoreRef(store))
    }

    /// `plugin`'s search index in the project with the id `project`, or of the
    /// app with none, when its declaration uses one.
    pub fn search_of(
        &self,
        declaration: &crate::Declaration,
        project: Option<&str>,
    ) -> Option<crate::runtime::SearchRef> {
        if !declaration.uses.search {
            return None;
        }
        let project = project.unwrap_or(crate::store::APP);
        let index = self.0.searches.of(&declaration.name, project).ok()?;
        Some(crate::runtime::SearchRef(index))
    }

    /// The registry, asking `model` for `infer` in hooks outside any run.
    pub fn with_model(self, model: heiko_ui_plugin::Model) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("the model is given before the registry is shared");
        Self(Arc::new(Shared {
            model: Some(model),
            ..shared
        }))
    }

    /// The person's model as the Luau plugin `plugin` asks it outside
    /// any run, booked to it.
    pub fn model_of(
        &self,
        plugin: &str,
    ) -> Option<heiko_ui_plugin::PluginModel> {
        let model = self.0.model.as_ref()?;
        model.signed_in().then(|| model.of(plugin))
    }

    /// Live models offered by all signed-in providers; empty when no
    /// host model is wired.
    pub(crate) fn live_models(
        &self,
    ) -> Vec<heiko_ui_plugin::provider::ModelOption> {
        self.0
            .model
            .as_ref()
            .map(|model| model.models())
            .unwrap_or_default()
    }

    /// The `models` table passed into Luau hook environments, backed by
    /// live providers with a static fallback when none are signed in.
    pub(crate) fn models_env(&self) -> serde_json::Value {
        crate::runtime::models_value_or_plan(&self.live_models())
    }

    /// Reasoning efforts supported by `model`, checking live providers
    /// first and falling back to the static OpenAI table.
    pub(crate) fn efforts_for(
        &self,
        model: &str,
    ) -> Vec<heiko_ai::llm::ReasoningEffort> {
        let live = self.live_models();
        if let Some(found) = live.iter().find(|option| option.id == model) {
            return found.efforts.clone();
        }
        heiko_ai::model::efforts(model)
    }

    /// The registry, asking `decide` for `decide` in hooks outside any run
    /// (ADR 0067).
    pub fn with_decide(self, decide: Arc<dyn heiko_decide::Decider>) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("the decider is given before the registry is shared");
        Self(Arc::new(Shared {
            decide: Some(decide),
            ..shared
        }))
    }

    /// The host's decider, when configured.
    pub fn decide(&self) -> Option<Arc<dyn heiko_decide::Decider>> {
        self.0.decide.clone()
    }

    /// Uniform `Reach` for any hook of `active` outside a run (ADR 0067):
    /// provides `infer`, `decide`, `chats`, and `files` strictly according to
    /// `active.loaded.declaration.uses.*`.
    pub fn reach(
        &self,
        active: &Active,
        project: Option<&str>,
        decide: Option<Arc<dyn heiko_decide::Decider>>,
        fallback_model: Option<&str>,
    ) -> Arc<dyn crate::runtime::Reach> {
        self.action_reach(
            active,
            project,
            None,
            decide,
            fallback_model,
            None,
            None,
            None,
        )
    }

    /// Where a hook of the project with the id `project` starts chats
    /// when it names no other place: in that project, in its repository
    /// with the id `home` (a run's), else its first.
    fn place_of(
        &self,
        project: Option<&str>,
        home: Option<&str>,
    ) -> crate::place::Place {
        let Some(project) = project else {
            return crate::place::Place::default();
        };
        let at = self.project_at(project);
        let home = home
            .and_then(|home| at.repos.iter().find(|repo| repo.id == home))
            .map(|repo| repo.name.clone());
        let mut place = crate::place::Place::of_project(at);
        if home.is_some() {
            place.home = home;
        }
        place
    }

    /// [`Self::reach`] for an action: `home` is the id of the repository
    /// the run it is carried out on started in, when it is one's.
    #[allow(clippy::too_many_arguments)]
    fn action_reach(
        &self,
        active: &Active,
        project: Option<&str>,
        home: Option<&str>,
        decide: Option<Arc<dyn heiko_decide::Decider>>,
        fallback_model: Option<&str>,
        chats: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
        forms: Option<(crate::forms::Forms, String, String)>,
        interface: Option<crate::slots::InterfaceSink>,
    ) -> Arc<dyn crate::runtime::Reach> {
        let base = crate::slots::ModelReach::full(
            self,
            active,
            self.place_of(project, home),
            fallback_model,
            decide,
            chats,
            forms,
            interface,
        );
        self.with_files_at(&active.loaded.declaration, project, home, base)
    }

    /// The registry, calling hooks asked from outside the host's runtime
    /// on `runtime`.
    pub fn with_runtime(self, runtime: tokio::runtime::Handle) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("the runtime is given before the registry is shared");
        Self(Arc::new(Shared {
            runtime: Some(runtime),
            ..shared
        }))
    }

    /// The host's runtime, once given, else the one this runs on.
    pub fn runtime(&self) -> Option<tokio::runtime::Handle> {
        self.0
            .runtime
            .clone()
            .or_else(|| tokio::runtime::Handle::try_current().ok())
    }

    /// The registry, with the Luau plugins heiko comes with, `built_in`:
    /// active once [`Self::load_built_in`] took them.
    pub fn with_built_in(self, built_in: Vec<Loaded>) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("built-in plugins are given before the registry is shared");
        Self(Arc::new(Shared { built_in, ..shared }))
    }

    /// Built-in plugins shipped disabled by default until `disabled.json`
    /// is persisted by a user toggle.
    pub fn with_default_disabled(
        self,
        default_disabled: BTreeSet<String>,
    ) -> Self {
        let shared = Arc::into_inner(self.0).expect(
            "default-disabled plugins are given before the registry is shared",
        );
        Self(Arc::new(Shared {
            default_disabled,
            ..shared
        }))
    }

    /// Recovery status if `disabled.json` could not be read or parsed on the
    /// last load/reload; `None` when preferences are healthy or freshly absent.
    pub fn preferences_error(&self) -> Option<String> {
        self.0
            .state
            .read()
            .expect("not poisoned")
            .preferences_error
            .clone()
    }

    /// Makes the Luau plugins heiko comes with active (unless disabled).
    pub async fn load_built_in(&self) {
        let _allowing = self.0.allowing.lock().await;
        let prefs = read_disabled(&self.0.disabled_path).await;
        let loaded = self
            .0
            .built_in
            .iter()
            .map(|plugin| {
                let declaration = plugin.declaration.clone();
                let settings = declaration.default_settings();
                let entry = Entry {
                    name: declaration.name.clone(),
                    description: declaration.description.clone(),
                    version: plugin.files.manifest.version.clone(),
                    approval_digest: None,
                    standing: Standing::Active,
                    declaration: Some(declaration),
                    tests: Vec::new(),
                    keeps_earlier: false,
                    built_in: true,
                    overrides_built_in: false,
                    app: None,
                };
                (
                    entry,
                    Active {
                        loaded: plugin.clone(),
                        settings,
                    },
                )
            })
            .collect();
        let mut state = self.0.state.write().expect("not poisoned");
        let (disabled, confirmed, prefs_error) = resolve_disabled_prefs(
            prefs,
            &self.0.default_disabled,
            &state.disabled,
            state.disabled_confirmed,
        );
        state.built_in = loaded;
        state.disabled = disabled;
        state.disabled_confirmed = confirmed;
        state.preferences_error = prefs_error.clone();
        state.overview.error = prefs_error;
        state.app = None;
        state.project_data.clear();
        merge_built_in(&mut state);
        drop(state);
        (self.0.refresh)();
    }

    /// The registry, keeping each plugin's secrets in heiko's configuration
    /// directory `config`.
    pub fn with_config(self, config: PathBuf) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("the directory is given before the registry is shared");
        Self(Arc::new(Shared {
            config: Some(config),
            ..shared
        }))
    }

    /// Where `plugin`'s secrets are kept, when the host keeps any.
    pub fn secrets_of(&self, plugin: &str) -> Option<PathBuf> {
        let config = self.0.config.as_deref()?;
        Some(crate::runtime::secrets_of(config, plugin))
    }

    /// Keeps `value` as `plugin`'s secret `name`, one its active version
    /// declares.
    pub async fn set_secret(
        &self,
        plugin: &str,
        name: &str,
        value: &str,
    ) -> anyhow::Result<()> {
        let declared = {
            let state = self.0.state.read().expect("not poisoned");
            state.active.iter().any(|active| {
                active.loaded.declaration.name == plugin
                    && active
                        .loaded
                        .declaration
                        .uses
                        .secrets
                        .iter()
                        .any(|s| s == name)
            })
        };
        anyhow::ensure!(declared, "{plugin} does not use the secret `{name}`");
        let path = self
            .secrets_of(plugin)
            .ok_or_else(|| anyhow::anyhow!("this host keeps no secrets"))?;
        heiko_net::secrets::SecretStore::new(path)
            .set(name, value)
            .await?;
        // What `app` keeps may say who is signed in: read it again.
        {
            let mut state = self.0.state.write().expect("not poisoned");
            state.app = None;
            state.project_data.clear();
        }
        (self.0.refresh)();
        Ok(())
    }

    /// The registry, reading the person's settings with `settings`.
    pub fn with_settings(
        self,
        settings: impl Fn() -> heiko_luau_plugins::LuauSettings
        + Send
        + Sync
        + 'static,
    ) -> Self {
        let shared = Arc::into_inner(self.0)
            .expect("settings are given before the registry is shared");
        Self(Arc::new(Shared {
            settings: Box::new(settings),
            ..shared
        }))
    }

    /// The active plugin that fills `slot`, with the person's settings
    /// for it: the first by name.
    pub async fn filler(&self, slot: &str) -> Option<Active> {
        self.filler_now(slot)
    }

    /// [`Self::filler`] without waiting.
    pub fn filler_now(&self, slot: &str) -> Option<Active> {
        let active = {
            let state = self.0.state.read().expect("not poisoned");
            state
                .active
                .iter()
                .find(|active| {
                    active.loaded.declaration.fills.iter().any(|s| s == slot)
                })
                .cloned()?
        };
        Some(self.with_effective_settings(active, &(self.0.settings)()))
    }

    /// A hook's context in the project with the id `project`, outside
    /// any run: `env.run` is `{ project, repos }` with all the project's
    /// repositories in its order, `env.project` the project, and with
    /// them the person's settings for `active` and its store there.
    async fn project_context(
        &self,
        active: &Active,
        project: &str,
    ) -> crate::runtime::Context {
        let at = self.project_at(project);
        crate::runtime::Context {
            run: at.run(),
            project: at.value(),
            now: crate::agent::now(),
            settings: active.settings.clone(),
            state: serde_json::json!({}),
            secrets: self.secrets_of(&active.loaded.declaration.name),
            store: self
                .store_of(&active.loaded.declaration, Some(project))
                .await,
            app_store: self.store_of(&active.loaded.declaration, None).await,
            search: self.search_of(&active.loaded.declaration, Some(project)),
            app_search: self.search_of(&active.loaded.declaration, None),
            job: None,
        }
    }

    /// The overview, with what each active plugin with an `app` keeps of
    /// the whole app, the commands it lists and the page it draws of it
    /// (ADR 0050, gap K): read again at most once a second.
    pub async fn app_overview(&self) -> Overview {
        let mut overview = self.overview().await;
        let views = self.app_views().await;
        for entry in &mut overview.plugins {
            entry.app = views.get(&entry.name).cloned();
        }
        overview
    }

    async fn app_views(&self) -> BTreeMap<String, heiko_luau_plugins::AppView> {
        {
            let state = self.0.state.read().expect("not poisoned");
            if let Some((at, views)) = &state.app
                && at.elapsed() < APP_EVERY
            {
                return views.clone();
            }
        }
        let settings = (self.0.settings)();
        let plugins: Vec<Active> = {
            let state = self.0.state.read().expect("not poisoned");
            state
                .active
                .iter()
                .filter(|active| active.loaded.declaration.hooks.app)
                .cloned()
                .collect()
        };
        let mut views = BTreeMap::new();
        for active in plugins {
            let name = active.loaded.declaration.name.clone();
            let active = self.with_effective_settings(active, &settings);
            views.insert(name, self.app_view(&active).await);
        }
        self.0.state.write().expect("not poisoned").app =
            Some((std::time::Instant::now(), views.clone()));
        views
    }

    /// What `active`'s `app` keeps, with its tools' folders read, and what
    /// it lists and draws of it.
    async fn app_view(&self, active: &Active) -> heiko_luau_plugins::AppView {
        let declaration = &active.loaded.declaration;
        let files = self.files_for(declaration, None).unwrap_or_else(|| {
            let files =
                crate::files::Files::new(&declaration.uses.files, None, None)
                    .with_home(self.0.home.clone());
            match &self.0.data {
                Some(data) => files.with_data(data.clone()),
                None => files,
            }
        });
        let context = self.app_context(active).await;
        let reach = self.reach(active, None, None, None);
        app_view_with(active, files.root_paths(), reach, &context).await
    }

    /// What an `app` hook of `active`'s runs in: no run, no project.
    async fn app_context(&self, active: &Active) -> crate::runtime::Context {
        let declaration = &active.loaded.declaration;
        let app_store = self.store_of(declaration, None).await;
        let app_search = self.search_of(declaration, None);
        crate::runtime::Context {
            run: serde_json::json!({ "kind": "app" }),
            project: serde_json::Value::Null,
            now: crate::agent::now(),
            settings: active.settings.clone(),
            state: serde_json::json!({}),
            secrets: self.secrets_of(&declaration.name),
            store: app_store.clone(),
            app_store,
            search: app_search.clone(),
            app_search,
            job: None,
        }
    }

    /// Carries out `plugin`'s `actions[action]` with `args` from its page of
    /// the app (ADR 0050 gap K, ADR 0067); the page is drawn again after.
    pub async fn app_action(
        &self,
        plugin: &str,
        action: &str,
        args: serde_json::Value,
        chats: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
        decide: Option<Arc<dyn heiko_decide::Decider>>,
    ) -> anyhow::Result<serde_json::Value> {
        let (value, _) = self
            .app_action_with_interface(plugin, action, args, chats, decide)
            .await?;
        Ok(value)
    }

    /// Like [`Self::app_action`], also returning any interface action
    /// requested via `heiko.cmd.interface` (ADR 0067).
    pub async fn app_action_with_interface(
        &self,
        plugin: &str,
        action: &str,
        args: serde_json::Value,
        chats: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
        decide: Option<Arc<dyn heiko_decide::Decider>>,
    ) -> anyhow::Result<(serde_json::Value, Option<serde_json::Value>)> {
        self.scoped_action_with_interface(
            plugin, None, action, args, chats, decide,
        )
        .await
    }

    async fn scoped_action_with_interface(
        &self,
        plugin: &str,
        project: Option<&str>,
        action: &str,
        args: serde_json::Value,
        chats: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
        decide: Option<Arc<dyn heiko_decide::Decider>>,
    ) -> anyhow::Result<(serde_json::Value, Option<serde_json::Value>)> {
        let active = self
            .plugin(plugin)
            .await
            .ok_or_else(|| anyhow::anyhow!("{plugin} is not active"))?;
        let built_in = self.is_built_in(plugin);
        let mut context = match project {
            Some(project) => self.project_context(&active, project).await,
            None => self.app_context(&active).await,
        };
        if let Some(run) = context.run.as_object_mut() {
            run.insert(
                "decide".into(),
                serde_json::json!(decide.is_some() || self.decide().is_some()),
            );
        }
        let recorded = Arc::new(std::sync::Mutex::new(None));
        let sink = crate::slots::InterfaceSink {
            declaration: active.loaded.declaration.clone(),
            built_in,
            recorded: recorded.clone(),
        };
        let reach = self.action_reach(
            &active,
            project,
            None,
            decide,
            None,
            chats,
            None,
            Some(sink),
        );
        let outcome = active
            .loaded
            .call(
                &crate::runtime::Hook::Action(action.to_owned()),
                args,
                &context,
                reach,
                CancellationToken::new(),
            )
            .await;
        {
            let mut state = self.0.state.write().expect("not poisoned");
            state.app = None;
            match project {
                Some(project) => {
                    state.project_data.remove(project);
                }
                None => state.project_data.clear(),
            }
        }
        match outcome.error {
            Some(error) => anyhow::bail!("{plugin}'s {action}: {error}"),
            None => {
                let interface =
                    recorded.lock().unwrap_or_else(|e| e.into_inner()).take();
                Ok((outcome.value, interface))
            }
        }
    }

    /// What each active plugin keeps of the project with the id
    /// `project` (`project_data`), by plugin. One whose hook fails gives
    /// nothing, and says why.
    pub async fn project_data(
        &self,
        project: &str,
    ) -> heiko_luau_plugins::ProjectValues {
        let gen_before = self
            .0
            .project_data_gen
            .load(std::sync::atomic::Ordering::SeqCst);
        let settings = (self.0.settings)();
        let plugins: Vec<Active> = {
            let state = self.0.state.read().expect("not poisoned");
            if let Some((cached_gen, at, cached_settings, cached)) =
                state.project_data.get(project)
                && *cached_gen == gen_before
                && at.elapsed() < APP_EVERY
                && *cached_settings == settings
            {
                return cached.clone();
            }
            state
                .active
                .iter()
                .filter(|active| active.loaded.declaration.hooks.project_data)
                .cloned()
                .collect()
        };
        let mut values = BTreeMap::new();
        for active in plugins {
            let name = active.loaded.declaration.name.clone();
            let active = self.with_effective_settings(active, &settings);
            let context = self.project_context(&active, project).await;
            let reach = self.reach(&active, Some(project), None, None);
            let outcome = active
                .loaded
                .call(
                    &crate::runtime::Hook::ProjectData,
                    serde_json::Value::Null,
                    &context,
                    reach,
                    CancellationToken::new(),
                )
                .await;
            match outcome.error {
                None => {
                    values.insert(name, outcome.value);
                }
                Some(error) => {
                    eprintln!("{name}'s project_data in {project}: {error}")
                }
            }
        }
        let result = heiko_luau_plugins::ProjectValues(values);
        if self
            .0
            .project_data_gen
            .load(std::sync::atomic::Ordering::SeqCst)
            == gen_before
        {
            self.0
                .state
                .write()
                .expect("not poisoned")
                .project_data
                .insert(
                    project.to_owned(),
                    (
                        gen_before,
                        std::time::Instant::now(),
                        settings,
                        result.clone(),
                    ),
                );
        }
        result
    }

    /// heiko started, having found `runs` cut off: each active plugin's
    /// `recover` lets go of what it held for them, in each project of
    /// `projects` (ids), on its store there.
    pub async fn recover(&self, projects: &[String], runs: &[String]) {
        let settings = (self.0.settings)();
        let plugins: Vec<Active> = {
            let state = self.0.state.read().expect("not poisoned");
            state
                .active
                .iter()
                .filter(|active| active.loaded.declaration.hooks.recover)
                .cloned()
                .collect()
        };
        for active in plugins {
            let name = active.loaded.declaration.name.clone();
            let active = self.with_effective_settings(active, &settings);
            // Every project it keeps a store in, listed now or not
            // yet, as heiko starts before it lists them.
            let mut all: Vec<String> = projects.to_vec();
            for kept in self.0.stores.projects_of(&name).await {
                if !all.contains(&kept) {
                    all.push(kept);
                }
            }
            for project in &all {
                let context = self.project_context(&active, project).await;
                let outcome = active
                    .loaded
                    .call(
                        &crate::runtime::Hook::Recover,
                        serde_json::json!({ "runs": runs }),
                        &context,
                        self.reach(&active, Some(project), None, None),
                        CancellationToken::new(),
                    )
                    .await;
                if let Some(error) = outcome.error {
                    eprintln!("{name}'s recover in {project}: {error}");
                }
            }
        }
        self.0
            .project_data_gen
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.0
            .state
            .write()
            .expect("not poisoned")
            .project_data
            .clear();
    }

    /// A run of the project with the id `project` started (ADR 0075):
    /// each active plugin's `run_started` hears `started` (`{ run,
    /// issue?, parent?, text, repo }`) on its store there, in order,
    /// until one answers the id of the run's issue. None when none does.
    pub async fn run_started(
        &self,
        project: &str,
        mut started: serde_json::Value,
    ) -> Option<String> {
        // A field with no value is left out: the hook reads it as nil.
        if let Some(fields) = started.as_object_mut() {
            fields.retain(|_, value| !value.is_null());
        }
        let hook = crate::runtime::Hook::RunStarted;
        let mut issue = None;
        for active in self.with_project_hook(&hook) {
            let answer = self
                .project_hook(&active, project, &hook, started.clone())
                .await;
            issue = answer
                .as_ref()
                .and_then(serde_json::Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
            if issue.is_some() {
                break;
            }
        }
        self.project_changed(project);
        issue
    }

    /// A run of the project with the id `project` landed: each active
    /// plugin's `run_landed` hears `landed` (`{ run, repos }`) on its
    /// store there.
    pub async fn run_landed(&self, project: &str, landed: serde_json::Value) {
        let hook = crate::runtime::Hook::RunLanded;
        for active in self.with_project_hook(&hook) {
            self.project_hook(&active, project, &hook, landed.clone())
                .await;
        }
        self.project_changed(project);
    }

    /// The active plugins that declare `hook`, with the person's
    /// settings, in order.
    fn with_project_hook(&self, hook: &crate::runtime::Hook) -> Vec<Active> {
        let settings = (self.0.settings)();
        let plugins: Vec<Active> = {
            let state = self.0.state.read().expect("not poisoned");
            state
                .active
                .iter()
                .filter(|active| hook.declared_in(&active.loaded.declaration))
                .cloned()
                .collect()
        };
        plugins
            .into_iter()
            .map(|active| self.with_effective_settings(active, &settings))
            .collect()
    }

    /// What `active`'s `hook` answers `input` in the project with the id
    /// `project`, outside any run. One that fails answers nothing, and
    /// says why.
    async fn project_hook(
        &self,
        active: &Active,
        project: &str,
        hook: &crate::runtime::Hook,
        input: serde_json::Value,
    ) -> Option<serde_json::Value> {
        let context = self.project_context(active, project).await;
        let outcome = active
            .loaded
            .call(
                hook,
                input,
                &context,
                self.reach(active, Some(project), None, None),
                CancellationToken::new(),
            )
            .await;
        match outcome.error {
            None => Some(outcome.value),
            Some(error) => {
                let name = &active.loaded.declaration.name;
                eprintln!(
                    "{name}'s {} in {project}: {error}",
                    hook.path().join(".")
                );
                None
            }
        }
    }

    /// What the plugins keep of the project with the id `project`
    /// changed: its `project_data` is read again.
    fn project_changed(&self, project: &str) {
        self.0
            .project_data_gen
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.0
            .state
            .write()
            .expect("not poisoned")
            .project_data
            .remove(project);
    }

    /// Draws `plugin`'s page `page` of `params` as a fetched tree: of the
    /// project whose id `project` is among them, its actions carried out
    /// there, or
    /// of the app without one (ADR 0050, gap L). `decide` says whether a decider
    /// key is saved, as `ctx.run.decide`; `drafts`, what the inputs its
    /// `drafts` names hold, as `params.drafts`.
    pub async fn page(
        &self,
        plugin: &str,
        page: &str,
        params: &BTreeMap<String, String>,
        decide: bool,
        drafts: &BTreeMap<String, String>,
    ) -> serde_json::Value {
        let failed = |why: String| {
            let tree = heiko_ui_plugin::tree::Node::row([
                heiko_ui_plugin::tree::Node::Status {
                    state: heiko_ui_plugin::tree::State::Stopped,
                    count: None,
                    label: None,
                },
                heiko_ui_plugin::tree::Node::text(format!(
                    "Its page failed: {why}"
                )),
            ]);
            serde_json::json!({ "tree": tree.value() })
        };
        let Some(active) = self.plugin(plugin).await else {
            return failed(format!("{plugin} is not active"));
        };
        let project = params
            .get(heiko_luau_plugins::ui::PROJECT_PARAM)
            .filter(|project| !project.is_empty());
        let mut context = match project {
            Some(project) => self.project_context(&active, project).await,
            None => self.app_context(&active).await,
        };
        context.run["decide"] = serde_json::json!(decide);
        let mut input = serde_json::json!(params);
        if !drafts.is_empty() {
            input["drafts"] = serde_json::json!(drafts);
        }
        let reach =
            self.reach(&active, project.map(String::as_str), None, None);
        let outcome = active
            .loaded
            .call(
                &crate::runtime::Hook::Page(page.to_owned()),
                input,
                &context,
                reach,
                CancellationToken::new(),
            )
            .await;
        match outcome.error {
            Some(error) => failed(error),
            None => {
                let tree = match project {
                    Some(project) => heiko_luau_plugins::ui::embed_project(
                        &outcome.value,
                        plugin,
                        project,
                    ),
                    None => heiko_luau_plugins::ui::embed_app(
                        &outcome.value,
                        plugin,
                    ),
                };
                serde_json::json!({ "tree": tree.value() })
            }
        }
    }

    /// `plugin`'s step of first-run setup with the repositories `picked`
    /// so far, as `ctx.run.picked`: its body, as a fetched tree (ADR 0050,
    /// gap L).
    pub async fn setup(
        &self,
        plugin: &str,
        picked: &[serde_json::Value],
    ) -> serde_json::Value {
        let failed = |why: String| {
            let tree = heiko_ui_plugin::tree::Node::row([
                heiko_ui_plugin::tree::Node::Status {
                    state: heiko_ui_plugin::tree::State::Stopped,
                    count: None,
                    label: None,
                },
                heiko_ui_plugin::tree::Node::text(format!(
                    "Its step failed: {why}"
                )),
            ]);
            serde_json::json!({ "tree": tree.value() })
        };
        let Some(active) = self.plugin(plugin).await else {
            return failed(format!("{plugin} is not active"));
        };
        let declaration = &active.loaded.declaration;
        if !declaration.hooks.setup {
            return failed(format!("{plugin} has no setup"));
        }
        let app = match self.app_views().await.get(plugin) {
            Some(view) => view.value.clone(),
            None => serde_json::Value::Null,
        };
        let mut context = self.app_context(&active).await;
        context.run["picked"] = serde_json::json!(picked);
        let reach = self.reach(&active, None, None, None);
        let outcome = active
            .loaded
            .call(
                &crate::runtime::Hook::AppSetup,
                app,
                &context,
                reach,
                CancellationToken::new(),
            )
            .await;
        match outcome.error {
            Some(error) => failed(error),
            None => {
                let tree = heiko_luau_plugins::ui::embed_app(
                    &outcome.value["body"],
                    plugin,
                );
                serde_json::json!({ "tree": tree.value() })
            }
        }
    }

    /// Carries out `plugin`'s `actions[action]` with `args` from one of
    /// its pages of the project with the id `project`: on its store
    /// there, with no run's state (ADR 0067).
    pub async fn project_action(
        &self,
        plugin: &str,
        project: &str,
        action: &str,
        args: serde_json::Value,
        chats: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
        decide: Option<Arc<dyn heiko_decide::Decider>>,
    ) -> anyhow::Result<serde_json::Value> {
        let (value, _) = self
            .project_action_with_interface(
                plugin, project, action, args, chats, decide,
            )
            .await?;
        Ok(value)
    }

    /// Like [`Self::project_action`], also returning any interface action
    /// requested via `heiko.cmd.interface` (ADR 0067).
    pub async fn project_action_with_interface(
        &self,
        plugin: &str,
        project: &str,
        action: &str,
        args: serde_json::Value,
        chats: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
        decide: Option<Arc<dyn heiko_decide::Decider>>,
    ) -> anyhow::Result<(serde_json::Value, Option<serde_json::Value>)> {
        self.scoped_action_with_interface(
            plugin,
            Some(project),
            action,
            args,
            chats,
            decide,
        )
        .await
    }

    fn with_effective_settings(
        &self,
        mut active: Active,
        settings: &heiko_luau_plugins::LuauSettings,
    ) -> Active {
        active.settings = heiko_luau_plugins::settings::effective(
            &active.loaded.declaration,
            settings.plugins.get(&active.loaded.declaration.name),
        )
        .0;
        active
    }

    /// The active version of `plugin`, with the person's settings for it.
    pub async fn plugin(&self, plugin: &str) -> Option<Active> {
        let active = {
            let state = self.0.state.read().expect("not poisoned");
            state
                .active
                .iter()
                .find(|active| active.loaded.declaration.name == plugin)
                .cloned()?
        };
        Some(self.with_effective_settings(active, &(self.0.settings)()))
    }

    /// The plugins every new run gets.
    pub async fn active(&self) -> Vec<Active> {
        self.0.state.read().expect("not poisoned").active.clone()
    }

    /// The plugins a run whose workspace is `dir`, in the plugins
    /// repository, has active: trunk's, each in its version in `dir`
    /// instead when that version loads, passes its tests and reaches no
    /// further than the person allowed; else trunk's stays for user
    /// plugins, while an approved built-in override fails closed (ADR 0066).
    /// A disabled plugin never runs, and an unapproved built-in folder
    /// cannot shadow the shipped built-in. A plugin `dir` lacks keeps
    /// trunk's version: removing one takes effect when the removal lands.
    pub async fn in_workspace(&self, dir: &Path) -> Vec<Active> {
        let mut active = self.active().await;
        let disabled = match read_disabled(&self.0.disabled_path).await {
            DisabledPrefs::Missing => self.0.default_disabled.clone(),
            DisabledPrefs::Loaded(set) => set,
            DisabledPrefs::Failed(_) => {
                let state = self.0.state.read().expect("not poisoned");
                if state.disabled_confirmed {
                    state.disabled.clone()
                } else {
                    return Vec::new();
                }
            }
        };
        active.retain(|item| !disabled.contains(&item.loaded.declaration.name));
        let dir = dir.to_owned();
        let folders = tokio::task::spawn_blocking(move || plugin_folders(&dir))
            .await
            .unwrap_or_default();
        if folders.is_empty() {
            return active;
        }
        let built_in: Vec<&str> = self
            .0
            .built_in
            .iter()
            .map(|built_in| built_in.declaration.name.as_str())
            .collect();
        let allowed = read_allowed(&self.0.allowed_path).await;
        for (name, files) in folders {
            if disabled.contains(&name) {
                continue;
            }
            let is_built_in = built_in.contains(&name.as_str());
            if is_built_in && !allowed.contains_key(&name) {
                continue;
            }
            let digest = files.digest();
            let at = active
                .iter()
                .position(|active| active.loaded.declaration.name == name);
            if at.is_some_and(|at| active[at].loaded.digest == digest) {
                continue;
            }
            let Some(loaded) =
                self.try_version(&name, files, &allowed, is_built_in).await
            else {
                if is_built_in && let Some(at) = at {
                    active.remove(at);
                }
                continue;
            };
            let settings = loaded.declaration.default_settings();
            let version = Active { loaded, settings };
            match at {
                Some(at) => active[at] = version,
                None if is_built_in => {
                    insert_built_in_order(&mut active, &built_in, version);
                }
                None => active.push(version),
            }
        }
        active
    }

    /// Whether what `dir`, a workspace of the plugins repository,
    /// changes in its plugins may land on trunk as it is: each plugin
    /// whose files differ from trunk's loads, passes its tests and
    /// reaches no further than the person allowed (ADR 0034, ADR 0066).
    /// One that is the same as trunk's does not count, even when trunk's
    /// fails.
    pub async fn ready(&self, dir: &Path) -> bool {
        let trunk = self.0.state.read().expect("not poisoned").trunk.clone();
        let dir = dir.to_owned();
        let folders = tokio::task::spawn_blocking(move || plugin_folders(&dir))
            .await
            .unwrap_or_default();
        let built_in: Vec<&str> = self
            .0
            .built_in
            .iter()
            .map(|built_in| built_in.declaration.name.as_str())
            .collect();
        let allowed = read_allowed(&self.0.allowed_path).await;
        for (name, files) in folders {
            if trunk.get(&name) == Some(&files.digest()) {
                continue;
            }
            let is_built_in = built_in.contains(&name.as_str());
            if self
                .try_version(&name, files, &allowed, is_built_in)
                .await
                .is_none()
            {
                return false;
            }
        }
        true
    }

    /// `name` in `files`, when it may be active: it loads, its tests
    /// pass, and it reaches no further than `allowed` lets it.
    async fn try_version(
        &self,
        name: &str,
        files: Files,
        allowed: &BTreeMap<String, Allowed>,
        is_built_in: bool,
    ) -> Option<Loaded> {
        const MAX_TRIED: usize = 64;
        let digest = files.digest();
        let cached = self
            .0
            .tried
            .lock()
            .expect("not poisoned")
            .get(&digest)
            .cloned();
        let tried = match cached {
            Some(known) => known,
            None => {
                // Load and test outside the `tried` mutex so concurrent
                // lookups for other digests do not stall behind one plugin's
                // test suite.
                let known = match load(name, files).await {
                    Ok(loaded) => {
                        let tests = loaded.test(CancellationToken::new()).await;
                        if tests.iter().all(|test| test.passed) {
                            Tried::Passed(Box::new(loaded))
                        } else {
                            Tried::Broken
                        }
                    }
                    Err(_) => Tried::Broken,
                };
                let mut tried = self.0.tried.lock().expect("not poisoned");
                if tried.len() >= MAX_TRIED && !tried.contains_key(&digest) {
                    tried.pop_first();
                }
                tried.insert(digest, known.clone());
                known
            }
        };
        let Tried::Passed(loaded) = tried else {
            return None;
        };
        let grown = grown_for(name, &loaded, allowed, is_built_in);
        grown.is_empty().then_some(*loaded)
    }

    /// The repository as last read, for the Plugins screen.
    pub async fn overview(&self) -> Overview {
        self.0.state.read().expect("not poisoned").overview.clone()
    }

    /// Reads trunk every [`POLL`], and reloads when it moved. Runs for
    /// Binds the [`Vcs`] service used to open, read, and commit the
    /// plugins repository (called in `HostHalf::resume`, ADR 0069).
    pub fn bind_vcs(&self, vcs: Arc<dyn Vcs>) {
        let _ = self.0.vcs.set(vcs);
    }

    /// Builder attaching [`Vcs`] for standalone callers and tests.
    pub fn with_vcs(self, vcs: Arc<dyn Vcs>) -> Self {
        let _ = self.0.vcs.set(vcs);
        self
    }

    /// Reads trunk every [`POLL`] once [`Vcs`] is bound, reloading when
    /// it moves. Runs for the host's life.
    async fn watch_weak(weak: std::sync::Weak<Shared>) {
        let mut repo: Option<Arc<dyn Repository>> = None;
        loop {
            {
                let Some(shared) = weak.upgrade() else {
                    break;
                };
                let registry = Self(shared);
                if repo.is_none()
                    && let Some(vcs) = registry.0.vcs.get()
                {
                    repo =
                        vcs.open(&registry.0.root, Open::Existing).await.ok();
                }
                if let Some(open) = &repo {
                    let read =
                        open.trunk().await.map_err(|error| error.to_string());
                    let (moved, shown) = {
                        let mut state =
                            registry.0.state.write().expect("not poisoned");
                        let overview = &mut state.overview;
                        let before = overview.error.clone();
                        let moved = overview
                            .trunk_read(read.as_deref().map_err(Clone::clone));
                        (moved, overview.error != before)
                    };
                    if moved && let Ok(trunk) = &read {
                        registry.reload(open.as_ref(), trunk).await;
                    } else if shown {
                        (registry.0.refresh)();
                    }
                }
            }
            tokio::time::sleep(POLL).await;
        }
    }

    fn client_data(&self) -> &Path {
        self.0
            .data
            .as_deref()
            .or_else(|| self.0.root.parent())
            .unwrap_or(&self.0.root)
    }

    /// Loads and tests every plugin at `trunk`, activates what may
    /// activate, and redraws the catalog.
    pub async fn reload(&self, repo: &dyn Repository, trunk: &str) {
        let _allowing = self.0.allowing.lock().await;
        self.reload_inner(repo, trunk).await;
    }

    /// Loads and tests trunk's plugins while the caller holds `allowing`.
    async fn reload_inner(&self, repo: &dyn Repository, trunk: &str) {
        let read = repo.files_under(trunk, "").await;
        let files = match read {
            Ok(files) => files,
            Err(error) => {
                self.0.state.write().expect("not poisoned").overview.error =
                    Some(error.to_string());
                (self.0.refresh)();
                return;
            }
        };
        // Each top-level folder with files is a plugin.
        let mut folders: BTreeMap<String, Vec<(String, Vec<u8>)>> =
            BTreeMap::new();
        for (path, bytes) in files {
            if let Some((folder, rest)) = path.split_once('/') {
                folders
                    .entry(folder.to_owned())
                    .or_default()
                    .push((rest.to_owned(), bytes));
            }
        }
        let path = self.0.allowed_path.clone();
        let mut allowed = read_allowed(&path).await;
        let prefs = read_disabled(&self.0.disabled_path).await;
        let (
            before,
            before_presentations,
            prev_disabled,
            prev_confirmed,
            loaded_built_in,
        ) = {
            let held = self.0.state.read().expect("not poisoned");
            let before = held
                .active
                .iter()
                .map(|active| {
                    (active.loaded.declaration.name.clone(), active.clone())
                })
                .collect::<BTreeMap<String, Active>>();
            (
                before,
                held.presentations.clone(),
                held.disabled.clone(),
                held.disabled_confirmed,
                held.built_in.clone(),
            )
        };
        let (disabled, disabled_confirmed, preferences_error) =
            resolve_disabled_prefs(
                prefs,
                &self.0.default_disabled,
                &prev_disabled,
                prev_confirmed,
            );
        let prefs_unconfirmed =
            !disabled_confirmed && preferences_error.is_some();
        let mut state = State {
            overview: Overview {
                commit: Some(trunk.to_owned()),
                error: preferences_error.clone(),
                ..Overview::default()
            },
            disabled: disabled.clone(),
            disabled_confirmed,
            preferences_error,
            built_in: loaded_built_in,
            ..State::default()
        };
        let built_in: Vec<&str> = self
            .0
            .built_in
            .iter()
            .map(|built_in| built_in.declaration.name.as_str())
            .collect();
        let mut layout_sources = Vec::new();
        for (name, paths) in folders {
            let is_built_in = built_in.contains(&name.as_str());
            if prefs_unconfirmed || disabled.contains(&name) {
                let (description, version) =
                    match Files::from_paths(&paths, crate::runtime::PLUGIN) {
                        Ok(files) => {
                            state.trunk.insert(name.clone(), files.digest());
                            (
                                files.manifest.description.clone(),
                                files.manifest.version.clone(),
                            )
                        }
                        Err(_) => (String::new(), String::new()),
                    };
                state.overview.plugins.push(Entry {
                    name,
                    description,
                    version,
                    approval_digest: None,
                    standing: Standing::Disabled,
                    declaration: None,
                    tests: Vec::new(),
                    keeps_earlier: false,
                    built_in: is_built_in,
                    overrides_built_in: is_built_in,
                    app: None,
                });
                continue;
            }
            // A built-in override fails closed: if it breaks, fails tests,
            // or waits for approval, neither the shipped built-in nor an
            // earlier version runs silently (ADR 0066).
            let earlier = if is_built_in {
                None
            } else {
                before.get(&name).cloned()
            };
            let loaded = match Files::from_paths(&paths, crate::runtime::PLUGIN)
            {
                Ok(files) => {
                    state.trunk.insert(name.clone(), files.digest());
                    if files
                        .client
                        .as_ref()
                        .is_some_and(|client| !client.has_host)
                    {
                        layout_sources.push((name, paths, files, is_built_in));
                        continue;
                    }
                    load(&name, files).await
                }
                Err(error) => Err(error),
            };
            let loaded = match loaded {
                Ok(loaded) => loaded,
                Err(error) => {
                    state.overview.plugins.push(Entry {
                        name: name.clone(),
                        description: String::new(),
                        version: String::new(),
                        approval_digest: None,
                        standing: Standing::Broken { error },
                        declaration: None,
                        tests: Vec::new(),
                        keeps_earlier: earlier.is_some(),
                        built_in: is_built_in,
                        overrides_built_in: is_built_in,
                        app: None,
                    });
                    if !is_built_in
                        && let Some(presentation) =
                            before_presentations.get(&name)
                    {
                        state.presentations.insert(name, presentation.clone());
                    }
                    state.active.extend(earlier);
                    continue;
                }
            };
            let tests = loaded.test(CancellationToken::new()).await;
            let declaration = loaded.declaration.clone();
            let grown = grown_for(&name, &loaded, &allowed, is_built_in);
            let standing = if tests.iter().any(|test| !test.passed) {
                Standing::Failing
            } else if !grown.is_empty() {
                Standing::Waiting { grown }
            } else {
                Standing::Active
            };
            let active = matches!(standing, Standing::Active);
            let failing = matches!(standing, Standing::Failing);
            state.overview.plugins.push(Entry {
                name: name.clone(),
                description: declaration.description.clone(),
                version: loaded.files.manifest.version.clone(),
                approval_digest: matches!(&standing, Standing::Waiting { .. })
                    .then(|| loaded.digest.clone()),
                standing,
                declaration: Some(declaration.clone()),
                tests,
                keeps_earlier: !active && earlier.is_some(),
                built_in: is_built_in,
                overrides_built_in: is_built_in,
                app: None,
            });
            if active {
                allowed.insert(
                    name,
                    Allowed {
                        digest: loaded.digest.clone(),
                        declaration,
                        presentation: None,
                        client_archive: None,
                    },
                );
                let settings = loaded.declaration.default_settings();
                state.active.push(Active { loaded, settings });
            } else {
                let held = if failing {
                    Held::Failing(loaded)
                } else {
                    Held::Waiting(loaded)
                };
                state.waiting.insert(name, held);
                state.active.extend(earlier);
            }
        }
        let selected = self
            .0
            .client_service_policy
            .read()
            .expect("not poisoned")
            .selected_providers
            .clone();
        // Resolve against the same eligible providers an installed read sees.
        // Presentation-only sources already claim their trunk names but do
        // not start an actor or add services during the following pass.
        merge_built_in(&mut state);
        let providers = client_installed::inventory(&state, &selected);
        for (name, paths, files, is_built_in) in layout_sources {
            let data = self.client_data();
            let tested =
                crate::packages::passed_client_install(data, &paths).await;
            let candidate = if files.manifest.name != name {
                Err("the client package name differs from its installed folder"
                    .to_owned())
            } else if !tested {
                Err("install this exact client source with heiko-plugin install to verify its tests".to_owned())
            } else {
                client_installed::prepare(
                    files.clone(),
                    &paths,
                    &providers,
                    &selected,
                )
            };
            let previous = if is_built_in {
                None
            } else if let Some(existing) = before_presentations.get(&name) {
                Some(existing.clone())
            } else if let Some(approved) = allowed.get(&name) {
                client_installed::Presentation::restore(data, &name, approved)
                    .await
            } else {
                None
            };
            let mut keeps_earlier = false;
            let standing = match candidate {
                Ok(candidate) => {
                    let grown = client_installed::new_reach(
                        &candidate,
                        allowed.get(&name),
                        is_built_in,
                    );
                    if grown.is_empty() {
                        match candidate.keep(data).await {
                            Ok(()) => {
                                let ceiling = allowed
                                    .get(&name)
                                    .and_then(|approved| {
                                        approved.presentation.clone()
                                    })
                                    .unwrap_or_else(|| candidate.pins.clone());
                                allowed.insert(
                                    name.clone(),
                                    Allowed {
                                        digest: candidate.digest.clone(),
                                        declaration: Declaration::default(),
                                        presentation: Some(ceiling),
                                        client_archive: Some(
                                            candidate
                                                .archive
                                                .digest()
                                                .to_owned(),
                                        ),
                                    },
                                );
                                state
                                    .presentations
                                    .insert(name.clone(), candidate);
                                Standing::Active
                            }
                            Err(error) => {
                                keeps_earlier = previous.is_some();
                                Standing::Broken {
                                    error: format!(
                                        "could not preserve the approved layout: {error}"
                                    ),
                                }
                            }
                        }
                    } else {
                        state
                            .waiting_presentations
                            .insert(name.clone(), candidate);
                        keeps_earlier = previous.is_some();
                        Standing::Waiting { grown }
                    }
                }
                Err(error) => {
                    keeps_earlier = previous.is_some();
                    Standing::Broken { error }
                }
            };
            if keeps_earlier && let Some(previous) = previous {
                state.presentations.insert(name.clone(), previous);
            }
            state.overview.plugins.push(Entry {
                name: name.clone(),
                description: files.manifest.description,
                version: files.manifest.version,
                approval_digest: state
                    .waiting_presentations
                    .get(&name)
                    .map(|candidate| candidate.archive.digest().to_owned()),
                standing,
                declaration: None,
                tests: Vec::new(),
                keeps_earlier,
                built_in: is_built_in,
                overrides_built_in: is_built_in,
                app: None,
            });
        }
        write_allowed(&path, &allowed).await;
        let mut held = self.0.state.write().expect("not poisoned");
        state.app = None;
        state.project_data.clear();
        merge_built_in(&mut state);
        *held = state;
        drop(held);
        (self.0.refresh)();
    }

    /// Draws `plugin`'s settings page of `settings`: the version waiting
    /// for the person, else the active one.
    pub async fn settings_page(
        &self,
        plugin: &str,
        settings: serde_json::Value,
    ) -> crate::SettingsPage {
        let loaded = {
            let state = self.0.state.read().expect("not poisoned");
            state
                .waiting
                .get(plugin)
                .map(|held| held.loaded().clone())
                .or_else(|| {
                    state
                        .active
                        .iter()
                        .find(|active| active.loaded.declaration.name == plugin)
                        .map(|active| active.loaded.clone())
                })
        };
        let page = match loaded {
            None => Err(format!("{plugin} is not loaded")),
            Some(loaded) => {
                let context = crate::runtime::Context {
                    settings: settings.clone(),
                    secrets: self.secrets_of(plugin),
                    ..Default::default()
                };
                let outcome = loaded
                    .call(
                        &crate::runtime::Hook::SettingsView,
                        settings.clone(),
                        &context,
                        std::sync::Arc::new(crate::runtime::NoReach),
                        CancellationToken::new(),
                    )
                    .await;
                match outcome.error {
                    Some(error) => Err(error),
                    None => Ok(outcome.value),
                }
            }
        };
        crate::SettingsPage {
            plugin: plugin.to_owned(),
            settings,
            page,
        }
    }

    /// Holds `mailbox` as `plugin`'s in the run `run`, going on, for the
    /// actions interfaces carry out on it while it lives.
    pub fn hold_live(
        &self,
        run: &str,
        plugin: &str,
        mailbox: &Arc<crate::mailbox::Mailbox>,
    ) {
        let key = (run.to_owned(), plugin.to_owned());
        // Its model, as the run goes on, is the run's: what was kept of it
        // idle is not any more.
        self.0
            .idle
            .lock()
            .expect("not poisoned")
            .retain(|(held, _)| *held != key);
        let mut live = self.0.live.lock().expect("not poisoned");
        live.retain(|_, held| held.strong_count() > 0);
        live.insert(key, Arc::downgrade(mailbox));
    }

    /// `plugin`'s mailbox in the run `run`, while the run goes on.
    fn live(
        &self,
        run: &str,
        plugin: &str,
    ) -> Option<Arc<crate::mailbox::Mailbox>> {
        self.0
            .live
            .lock()
            .expect("not poisoned")
            .get(&(run.to_owned(), plugin.to_owned()))
            .and_then(std::sync::Weak::upgrade)
    }

    /// Synchronizes an externally stored `Record::State` (such as an offline
    /// or UI goal edit arriving while a run is live) into any live mailbox
    /// for `(run, plugin)` and invalidates any cached idle mailbox.
    pub async fn sync_state(
        &self,
        run: &str,
        plugin: &str,
        state: serde_json::Value,
    ) {
        let key = (run.to_owned(), plugin.to_owned());
        self.0
            .idle
            .lock()
            .expect("not poisoned")
            .retain(|(held, _)| *held != key);
        if let Some(mailbox) = self.live(run, plugin) {
            let _ = mailbox.replace_model(state).await;
        }
    }

    /// `plugin`'s mailbox in the run `run`, not going on: the one an action
    /// under way holds, or one made from `model`, which an interface
    /// folded from the run's records. Rebuilt off the Tokio runtime when the
    /// plugin's digest changes.
    async fn idle(
        &self,
        run: &str,
        plugin: &str,
        loaded: &crate::runtime::Loaded,
        model: &serde_json::Value,
    ) -> Result<Arc<Idle>, String> {
        let key = (run.to_owned(), plugin.to_owned());
        let stale = {
            let mut idle =
                self.0.idle.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = idle.iter().position(|(held, _)| *held == key) {
                if idle[at].1.digest == loaded.digest {
                    let kept = idle.remove(at);
                    let held = kept.1.clone();
                    idle.push(kept);
                    return Ok(held);
                }
                Some(idle.remove(at).1)
            } else {
                None
            }
        };
        let fallback = match model {
            serde_json::Value::Null => serde_json::json!({}),
            model => model.clone(),
        };
        let seed = match stale {
            Some(prev) => prev.mailbox.model().await.unwrap_or(fallback),
            None => fallback,
        };
        let modules = loaded.modules.clone();
        let name = loaded.declaration.name.clone();
        let actor = tokio::task::spawn_blocking(move || {
            crate::actor::Actor::new(&modules, "plugin", &seed)
                .map(|actor| actor.named(&name))
        })
        .await
        .map_err(|error| format!("the plugin's VM stopped: {error}"))??;
        let logs = Arc::new(crate::mailbox::KeepLogs::default());
        let made = Arc::new(Idle {
            digest: loaded.digest.clone(),
            mailbox: crate::mailbox::Mailbox::new(actor, logs.clone()),
            logs,
        });
        let mut idle = self.0.idle.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = idle.iter().position(|(held, _)| *held == key) {
            if idle[at].1.digest == loaded.digest {
                let kept = idle.remove(at);
                let held = kept.1.clone();
                idle.push(kept);
                return Ok(held);
            }
            idle.remove(at);
        }
        idle.push((key, made.clone()));
        if idle.len() > IDLE {
            idle.remove(0);
        }
        Ok(made)
    }

    /// Carries out `action` of `plugin`'s active version with `args`, on
    /// the `state` it has in `run`, under the person's `settings`, then
    /// draws its view from the state it left (ADR 0045). An action that
    /// fails leaves the state as it was, and says why.
    pub async fn action(&self, call: ActionCall<'_>) -> crate::ActionDone {
        use crate::runtime::{Context, Hook};
        let ActionCall {
            plugin,
            action,
            args,
            run,
            project,
            repos,
            state,
            settings,
            chats,
            decide,
            live,
            keyed,
        } = call;

        let hook = Hook::Action(action.to_owned());
        let mut done = crate::ActionDone {
            plugin: plugin.to_owned(),
            run: run.to_owned(),
            state: state.clone(),
            changed: false,
            view: None,
            logs: Vec::new(),
            error: None,
            interface: None,
        };
        let loaded = {
            let state = self.0.state.read().expect("not poisoned");
            state
                .active
                .iter()
                .find(|active| active.loaded.declaration.name == plugin)
                .map(|active| active.loaded.clone())
        };
        let Some(loaded) = loaded else {
            done.error = Some((
                format!("actions.{action}"),
                format!("{plugin} is not active"),
            ));
            return done;
        };
        if !hook.declared_in(&loaded.declaration) {
            done.error = Some((
                format!("actions.{action}"),
                format!("{plugin} has no action {action}"),
            ));
            return done;
        }
        // The run's project, and of its repositories those the run works
        // in, its home first.
        let at = project.map(|project| self.project_at(project));
        let mut info =
            serde_json::json!({ "id": run, "live": live, "decide": keyed });
        if let Some(at) = &at {
            info["project"] = serde_json::json!(at.id);
            let works_in: Vec<&crate::place::RepoAt> = repos
                .iter()
                .filter_map(|id| at.repos.iter().find(|repo| &repo.id == id))
                .collect();
            info["repos"] = serde_json::json!(works_in);
        }
        let context = Context {
            run: info,
            project: at
                .as_ref()
                .map_or(serde_json::Value::Null, |at| at.value()),
            now: crate::agent::now(),
            settings: heiko_luau_plugins::settings::effective(
                &loaded.declaration,
                settings,
            )
            .0,
            state: state.clone(),
            secrets: self.secrets_of(plugin),
            store: self.store_of(&loaded.declaration, project).await,
            app_store: self.store_of(&loaded.declaration, None).await,
            search: self.search_of(&loaded.declaration, project),
            app_search: self.search_of(&loaded.declaration, None),
            job: None,
        };
        let built_in = self.is_built_in(plugin);
        let recorded = Arc::new(std::sync::Mutex::new(None));
        let sink = crate::slots::InterfaceSink {
            declaration: loaded.declaration.clone(),
            built_in,
            recorded: recorded.clone(),
        };
        let active_for_reach = Active {
            loaded: loaded.clone(),
            settings: context.settings.clone(),
        };
        let reach = self.action_reach(
            &active_for_reach,
            project,
            repos.first().map(String::as_str),
            decide.clone(),
            None,
            chats,
            Some((self.forms(), plugin.to_owned(), run.to_owned())),
            Some(sink),
        );
        // On a run going on, the action is a message to the run's own
        // mailbox (ADR 0056): it changes the one model, between the steps
        // of the hooks under way, and the run keeps what it did.
        // The action is a message to the run's mailbox (ADR 0056): the
        // run's own while it goes on, which keeps what it did; else the
        // host's, through which every action of the run then goes.
        let live = self.live(run, plugin);
        let idle = match &live {
            Some(_) => None,
            None => match self.idle(run, plugin, &loaded, state).await {
                Ok(idle) => Some(idle),
                Err(error) => {
                    done.error = Some((format!("actions.{action}"), error));
                    return done;
                }
            },
        };
        let mailbox = live
            .as_deref()
            .or(idle.as_deref().map(|idle| &idle.mailbox))
            .expect("one of the two");
        let executor = crate::runtime::Executor::new(&loaded, &context, reach);
        let env = context.action_env(self.models_env());
        let (ended, kept) = mailbox
            .call_kept(
                hook.path(),
                args.clone(),
                env.clone(),
                &executor,
                hook.limit_for(&loaded.declaration),
                &CancellationToken::new(),
                None,
            )
            .await;
        // What this action kept: another may be taken right after it.
        let model = match kept {
            Some(model) => model,
            None => mailbox.model().await.unwrap_or_else(|_| state.clone()),
        };
        let (value, error) = match ended {
            crate::actor::Ended::Value { value } => (value, None),
            crate::actor::Ended::Error { error } => {
                (serde_json::Value::Null, Some(error))
            }
        };
        let outcome = crate::runtime::Outcome {
            value,
            state: model,
            logs: idle
                .as_ref()
                .map(|idle| idle.logs.take())
                .unwrap_or_default(),
            error,
            raised: true,
            wall: std::time::Duration::ZERO,
        };
        done.logs = outcome.logs;
        if let Some(error) = outcome.error {
            done.error = Some((format!("actions.{action}"), error));
            return done;
        }
        // What the run's mailbox did, the run keeps; the interface keeps
        // the model of a run not going on, whole.
        done.changed = live.is_none() && outcome.state != *state;
        done.state = outcome.state;
        done.interface =
            recorded.lock().unwrap_or_else(|e| e.into_inner()).take();
        if loaded.declaration.hooks.view && live.is_none() {
            // Fresh `env` right before drawing `view()` so `env.now` reflects
            // the time after any awaited commands completed (ADR 0067).
            let mut draw_env = context.env(self.models_env());
            draw_env["now"] = crate::agent::now();
            match mailbox
                .draw(
                    &Hook::View.path(),
                    None,
                    &draw_env,
                    Hook::View.limit_for(&loaded.declaration),
                )
                .await
            {
                Err(error) => done.error = Some(("view".into(), error)),
                Ok(value) => done.view = Some(value),
            }
        }
        done
    }

    /// The person allows `plugin`'s waiting version, which they saw ask
    /// for `shown`: it activates, and what it reaches becomes what that
    /// plugin may reach. A version that fails its tests, or that asks for
    /// something else now (trunk moved since the page was drawn), is not
    /// allowed.
    pub async fn allow(
        &self,
        plugin: &str,
        shown: &[String],
    ) -> anyhow::Result<()> {
        self.allow_build(plugin, None, shown).await
    }

    pub async fn allow_reviewed(
        &self,
        plugin: &str,
        digest: &str,
        shown: &[String],
    ) -> anyhow::Result<()> {
        self.allow_build(plugin, Some(digest), shown).await
    }

    async fn allow_build(
        &self,
        plugin: &str,
        digest: Option<&str>,
        shown: &[String],
    ) -> anyhow::Result<()> {
        let _allowing = self.0.allowing.lock().await;
        if let Some(digest) = digest {
            let state = self.0.state.read().expect("not poisoned");
            anyhow::ensure!(
                !digest.is_empty()
                    && state.overview.plugins.iter().any(|entry| {
                        entry.name == plugin
                            && matches!(
                                entry.standing,
                                Standing::Waiting { .. }
                            )
                            && entry.approval_digest.as_deref() == Some(digest)
                    }),
                "{plugin}'s waiting build changed. Review the current build."
            );
        }
        let presentation = {
            let state = self.0.state.read().expect("not poisoned");
            state
                .waiting_presentations
                .get(plugin)
                .map(|candidate| {
                    let current =
                        state.overview.plugins.iter().find_map(|entry| {
                            match &entry.standing {
                                Standing::Waiting { grown }
                                    if entry.name == plugin =>
                                {
                                    Some(grown.as_slice())
                                }
                                _ => None,
                            }
                        });
                    anyhow::ensure!(
                        current == Some(shown),
                        "{plugin}'s waiting version changed"
                    );
                    Ok::<_, anyhow::Error>(candidate.clone())
                })
                .transpose()?
        };
        if let Some(candidate) = presentation {
            candidate.keep(self.client_data()).await?;
            let path = self.0.allowed_path.clone();
            let mut allowed = read_allowed(&path).await;
            allowed.insert(
                plugin.to_owned(),
                Allowed {
                    digest: candidate.digest.clone(),
                    declaration: Declaration::default(),
                    presentation: Some(candidate.pins.clone()),
                    client_archive: Some(candidate.archive.digest().to_owned()),
                },
            );
            write_allowed(&path, &allowed).await;
            anyhow::ensure!(
                read_allowed(&path)
                    .await
                    .get(plugin)
                    .is_some_and(|approval| approval.client_archive.as_deref()
                        == Some(candidate.archive.digest())),
                "could not save the client layout approval"
            );
            {
                let mut state = self.0.state.write().expect("not poisoned");
                state.waiting_presentations.remove(plugin);
                state
                    .active
                    .retain(|active| active.loaded.declaration.name != plugin);
                state.presentations.insert(plugin.to_owned(), candidate);
                for entry in &mut state.overview.plugins {
                    if entry.name == plugin {
                        entry.standing = Standing::Active;
                        entry.approval_digest = None;
                        entry.keeps_earlier = false;
                    }
                }
                state.app = None;
                state.project_data.clear();
            }
            (self.0.refresh)();
            return Ok(());
        }
        let loaded = {
            let state = self.0.state.read().expect("not poisoned");
            let asks = state.overview.plugins.iter().find_map(|entry| {
                match &entry.standing {
                    Standing::Waiting { grown } if entry.name == plugin => {
                        Some(grown.clone())
                    }
                    _ => None,
                }
            });
            if asks.as_deref().is_some_and(|asks| asks != shown) {
                anyhow::bail!(
                    "{plugin}'s waiting version asks for more than was shown: \
                     look at it again"
                );
            }
            match state.waiting.get(plugin) {
                Some(Held::Waiting(loaded)) => loaded.clone(),
                Some(Held::Failing(_)) => {
                    anyhow::bail!("{plugin}'s waiting version fails its tests");
                }
                None => anyhow::bail!("{plugin} has no version waiting"),
            }
        };
        let path = self.0.allowed_path.clone();
        let mut allowed = read_allowed(&path).await;
        allowed.insert(
            plugin.to_owned(),
            Allowed {
                digest: loaded.digest.clone(),
                declaration: loaded.declaration.clone(),
                presentation: None,
                client_archive: None,
            },
        );
        write_allowed(&path, &allowed).await;
        {
            let mut state = self.0.state.write().expect("not poisoned");
            state.waiting.remove(plugin);
            state
                .active
                .retain(|active| active.loaded.declaration.name != plugin);
            let settings = loaded.declaration.default_settings();
            state.active.push(Active { loaded, settings });
            for entry in &mut state.overview.plugins {
                if entry.name == plugin {
                    entry.standing = Standing::Active;
                    entry.approval_digest = None;
                    entry.keeps_earlier = false;
                }
            }
            state.app = None;
            state.project_data.clear();
            merge_built_in(&mut state);
        }
        if let Some(vcs) = self.0.vcs.get()
            && let Ok(repo) = vcs.open(&self.0.root, Open::Existing).await
            && let Ok(trunk) = repo.trunk().await
        {
            self.reload_inner(repo.as_ref(), &trunk).await;
        } else {
            (self.0.refresh)();
        }
        Ok(())
    }

    /// Disables or re-enables `plugin` (built-in or user), persisting the
    /// choice in `disabled.json` before publishing the updated active plugins
    /// (ADR 0066). Returns an error and leaves the last confirmed preferences
    /// intact if reading existing preferences or writing the update fails.
    pub async fn set_enabled(
        &self,
        plugin: &str,
        enabled: bool,
    ) -> anyhow::Result<()> {
        let _allowing = self.0.allowing.lock().await;
        let mut disabled = match read_disabled(&self.0.disabled_path).await {
            DisabledPrefs::Missing => self.0.default_disabled.clone(),
            DisabledPrefs::Loaded(set) => set,
            DisabledPrefs::Failed(error) => anyhow::bail!("{error}"),
        };
        if enabled {
            disabled.remove(plugin);
        } else {
            disabled.insert(plugin.to_owned());
        }
        write_disabled(&self.0.disabled_path, &disabled).await?;
        let open = match self.0.vcs.get() {
            Some(vcs) => vcs.open(&self.0.root, Open::Existing).await.ok(),
            None => None,
        };
        let trunk = match &open {
            Some(repo) => repo.trunk().await.ok(),
            None => None,
        };
        if let (Some(repo), Some(trunk)) = (&open, trunk.as_deref()) {
            self.reload_inner(repo.as_ref(), trunk).await;
        } else {
            let mut state = self.0.state.write().expect("not poisoned");
            state.disabled = disabled;
            state.disabled_confirmed = true;
            if state.overview.error == state.preferences_error {
                state.overview.error = None;
            }
            state.preferences_error = None;
            state.app = None;
            state.project_data.clear();
            merge_built_in(&mut state);
            drop(state);
            (self.0.refresh)();
        }
        Ok(())
    }

    /// Copies the shipped built-in `plugin` into `heiko-plugins` on trunk
    /// and seeds its approval entry so edits without new capabilities
    /// activate once tests pass (ADR 0066).
    pub async fn fork_built_in(&self, plugin: &str) -> anyhow::Result<()> {
        let _allowing = self.0.allowing.lock().await;
        let vcs = self
            .0
            .vcs
            .get()
            .ok_or_else(|| anyhow::anyhow!("no VCS service bound"))?;
        let shipped = self
            .0
            .built_in
            .iter()
            .find(|loaded| loaded.declaration.name == plugin)
            .cloned()
            .ok_or_else(|| {
                anyhow::anyhow!("{plugin} is not a built-in plugin")
            })?;
        let name = plugin.to_owned();
        let paths = match tokio::task::spawn_blocking(move || {
            crate::built_in::package_paths(&name)
        })
        .await?
        {
            Ok(paths) => paths,
            Err(_) => shipped.files.to_paths(),
        };
        let repo = vcs.open(&self.0.root, Open::OrInit(first_files())).await?;
        let desc = format!("Fork built-in {plugin}");
        let trunk = repo.commit_folder_on_trunk(plugin, &paths, &desc).await?;
        let mut allowed = read_allowed(&self.0.allowed_path).await;
        allowed.insert(
            plugin.to_owned(),
            Allowed {
                digest: shipped.digest.clone(),
                declaration: shipped.declaration.clone(),
                presentation: None,
                client_archive: None,
            },
        );
        write_allowed(&self.0.allowed_path, &allowed).await;
        self.reload_inner(repo.as_ref(), &trunk).await;
        Ok(())
    }

    /// Removes a built-in override from `heiko-plugins` on trunk, clears
    /// its approval entry, and restores the shipped built-in (ADR 0066).
    pub async fn revert_built_in(&self, plugin: &str) -> anyhow::Result<()> {
        let _allowing = self.0.allowing.lock().await;
        let vcs = self
            .0
            .vcs
            .get()
            .ok_or_else(|| anyhow::anyhow!("no VCS service bound"))?;
        let is_built_in = self
            .0
            .built_in
            .iter()
            .any(|loaded| loaded.declaration.name == plugin);
        anyhow::ensure!(is_built_in, "{plugin} is not a built-in plugin");
        let repo = vcs.open(&self.0.root, Open::Existing).await?;
        let desc = format!("Revert {plugin} to built-in");
        let trunk = repo.commit_folder_on_trunk(plugin, &[], &desc).await?;
        let mut allowed = read_allowed(&self.0.allowed_path).await;
        allowed.remove(plugin);
        write_allowed(&self.0.allowed_path, &allowed).await;
        self.reload_inner(repo.as_ref(), &trunk).await;
        Ok(())
    }

    fn is_built_in(&self, plugin: &str) -> bool {
        self.0
            .built_in
            .iter()
            .any(|loaded| loaded.declaration.name == plugin)
    }
}

/// The plugin folders in a workspace `dir`: each top-level folder with a
/// `heiko.toml`, as its files.
fn plugin_folders(dir: &Path) -> Vec<(String, Files)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut folders: Vec<(String, Files)> = entries
        .flatten()
        .filter(|entry| entry.path().join(crate::runtime::MANIFEST).is_file())
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            if name.starts_with('.') {
                return None;
            }
            Some((
                name,
                Files::read(&entry.path(), crate::runtime::PLUGIN).ok()?,
            ))
        })
        .collect();
    folders.sort_by(|a, b| a.0.cmp(&b.0));
    folders
}

async fn read_allowed(path: &Path) -> BTreeMap<String, Allowed> {
    tokio::fs::read_to_string(path)
        .await
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

async fn write_allowed(path: &Path, allowed: &BTreeMap<String, Allowed>) {
    let text = serde_json::to_string_pretty(allowed).unwrap_or_default();
    if let Err(error) =
        heiko_ai::files::write_private_async(path, text.as_bytes()).await
    {
        eprintln!("{}: cannot keep what was allowed: {error}", crate::NAME);
    }
}

enum DisabledPrefs {
    Missing,
    Loaded(BTreeSet<String>),
    Failed(String),
}

fn resolve_disabled_prefs(
    prefs: DisabledPrefs,
    default_disabled: &BTreeSet<String>,
    prev_disabled: &BTreeSet<String>,
    prev_confirmed: bool,
) -> (BTreeSet<String>, bool, Option<String>) {
    match prefs {
        DisabledPrefs::Missing => (default_disabled.clone(), true, None),
        DisabledPrefs::Loaded(set) => (set, true, None),
        DisabledPrefs::Failed(error) => {
            if prev_confirmed {
                (prev_disabled.clone(), true, Some(error))
            } else {
                (BTreeSet::new(), false, Some(error))
            }
        }
    }
}

async fn read_disabled(path: &Path) -> DisabledPrefs {
    match tokio::fs::read_to_string(path).await {
        Ok(text) => match serde_json::from_str::<BTreeSet<String>>(&text) {
            Ok(set) => DisabledPrefs::Loaded(set),
            Err(error) => DisabledPrefs::Failed(format!(
                "Could not parse plugin preferences at {}: {error}",
                path.display()
            )),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            DisabledPrefs::Missing
        }
        Err(error) => DisabledPrefs::Failed(format!(
            "Could not read plugin preferences at {}: {error}",
            path.display()
        )),
    }
}

async fn write_disabled(
    path: &Path,
    disabled: &BTreeSet<String>,
) -> anyhow::Result<()> {
    let text = serde_json::to_string_pretty(disabled).map_err(|error| {
        anyhow::anyhow!("cannot serialize disabled plugins: {error}")
    })?;
    heiko_ai::files::write_private_async(path, text.as_bytes())
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "cannot save plugin preferences to {}: {error}",
                path.display()
            )
        })
}

/// Capabilities `loaded` adds beyond `allowed`. Overriding a built-in
/// without an existing approval entry always asks the person first, even
/// when the override declares no capabilities (ADR 0066).
fn grown_for(
    name: &str,
    loaded: &Loaded,
    allowed: &BTreeMap<String, Allowed>,
    is_built_in: bool,
) -> Vec<String> {
    match allowed.get(name) {
        Some(allowed) if allowed.digest == loaded.digest => Vec::new(),
        Some(allowed) => loaded.declaration.grown_from(&allowed.declaration),
        None => {
            let mut grown = Vec::new();
            if is_built_in {
                grown.push(format!("overriding the built-in `{name}`"));
            }
            grown
                .extend(loaded.declaration.grown_from(&Declaration::default()));
            grown
        }
    }
}

/// Inserts an active built-in override at its shipped slot order in `active`.
fn insert_built_in_order(
    active: &mut Vec<Active>,
    built_in: &[&str],
    version: Active,
) {
    let target = built_in
        .iter()
        .position(|name| *name == version.loaded.declaration.name)
        .unwrap_or(built_in.len());
    let at = active
        .iter()
        .position(|item| {
            built_in
                .iter()
                .position(|name| *name == item.loaded.declaration.name)
                .is_none_or(|pos| pos > target)
        })
        .unwrap_or(active.len());
    active.insert(at, version);
}

/// Merges built-in plugins and trunk overrides in canonical order: built-ins
/// first (in `built-in.toml` order), then user plugins. Overrides replace
/// their built-in in-place and fail closed (if Waiting, Failing, Broken, or
/// Disabled, the shipped built-in is not substituted) (ADR 0066).
fn merge_built_in(state: &mut State) {
    let mut trunk_overrides: BTreeMap<String, Entry> = BTreeMap::new();
    let mut user_entries: Vec<Entry> = Vec::new();
    for entry in std::mem::take(&mut state.overview.plugins) {
        if entry.overrides_built_in {
            trunk_overrides.insert(entry.name.clone(), entry);
        } else if !entry.built_in {
            user_entries.push(entry);
        }
    }
    let mut existing_active: BTreeMap<String, Active> =
        std::mem::take(&mut state.active)
            .into_iter()
            .map(|item| (item.loaded.declaration.name.clone(), item))
            .collect();
    let mut new_plugins = Vec::new();
    let mut new_active = Vec::new();
    let prefs_unconfirmed =
        !state.disabled_confirmed && state.preferences_error.is_some();
    for (shipped_entry, shipped_active) in &state.built_in {
        let name = &shipped_entry.name;
        let is_disabled = prefs_unconfirmed || state.disabled.contains(name);
        if let Some(mut entry) = trunk_overrides.remove(name) {
            if is_disabled {
                entry.standing = Standing::Disabled;
                entry.keeps_earlier = false;
            } else if matches!(entry.standing, Standing::Active)
                && let Some(active) = existing_active.remove(name)
            {
                new_active.push(active);
            }
            new_plugins.push(entry);
        } else if !state.trunk.contains_key(name) {
            // A staged presentation override can claim this name before
            // its overview entry has been evaluated.
            let mut entry = shipped_entry.clone();
            if is_disabled {
                entry.standing = Standing::Disabled;
            } else {
                entry.standing = Standing::Active;
                new_active.push(shipped_active.clone());
            }
            new_plugins.push(entry);
        }
    }
    for mut entry in user_entries {
        if prefs_unconfirmed || state.disabled.contains(&entry.name) {
            entry.standing = Standing::Disabled;
            entry.keeps_earlier = false;
        } else if let Some(active) = existing_active.remove(&entry.name) {
            new_active.push(active);
        }
        new_plugins.push(entry);
    }
    state.overview.plugins = new_plugins;
    state.active = new_active;
}

/// What `active`'s `app` keeps in `context`, its tools' folders read
/// through `files`, and the commands it lists and the page it draws of it
/// (ADR 0050, gap K): what the demo draws.
pub async fn app_view(
    active: &Active,
    files: crate::files::Files,
    context: &crate::runtime::Context,
) -> heiko_luau_plugins::AppView {
    use crate::runtime::{NoReach, Reach, WithFiles};
    let declaration = &active.loaded.declaration;
    let roots = files.root_paths();
    let reach: Arc<dyn Reach> = if declaration.uses.files.is_empty() {
        Arc::new(NoReach)
    } else {
        Arc::new(WithFiles {
            reach: Arc::new(NoReach),
            files: Arc::new(files),
        })
    };
    app_view_with(active, roots, reach, context).await
}

async fn app_view_with(
    active: &Active,
    roots: Vec<String>,
    reach: Arc<dyn crate::runtime::Reach>,
    context: &crate::runtime::Context,
) -> heiko_luau_plugins::AppView {
    use crate::runtime::Hook;
    let declaration = &active.loaded.declaration;
    let call = |hook: Hook, input: serde_json::Value| {
        let reach = reach.clone();
        async move {
            active
                .loaded
                .call(&hook, input, context, reach, CancellationToken::new())
                .await
        }
    };
    let kept = call(Hook::App, serde_json::Value::Null).await;
    let mut view = heiko_luau_plugins::AppView {
        value: kept.value,
        roots,
        error: kept.error,
        ..Default::default()
    };
    if view.error.is_some() {
        return view;
    }
    if declaration.listed_commands {
        let listed = call(Hook::ListCommands, view.value.clone()).await;
        match listed.error {
            None => {
                view.commands =
                    serde_json::from_value(listed.value).unwrap_or_default();
            }
            Some(error) => view.error = Some(format!("commands.list: {error}")),
        }
    }
    if declaration.hooks.page {
        let page = call(Hook::AppPage, view.value.clone()).await;
        match page.error {
            None => view.page = Some(page.value),
            Some(error) => view.error = Some(format!("page: {error}")),
        }
    }
    for (on, hook) in [
        (declaration.hooks.setup, Hook::AppSetup),
        (declaration.hooks.models, Hook::AppModels),
    ] {
        if !on {
            continue;
        }
        let setup = matches!(hook, Hook::AppSetup);
        let drawn = call(hook, view.value.clone()).await;
        match drawn.error {
            None if setup => view.setup = Some(drawn.value),
            None => view.models = Some(drawn.value),
            Some(error) => {
                let place = if setup { "setup" } else { "models" };
                view.error = Some(format!("{place}: {error}"));
            }
        }
    }
    view
}

/// A run and a plugin of it, by name.
type RunPlugin = (String, String);

/// How many runs not going on keep their mailbox.
const IDLE: usize = 64;

/// A run not going on: its plugin's mailbox, its loaded digest, and the lines
/// its actions log.
struct Idle {
    digest: String,
    mailbox: crate::mailbox::Mailbox,
    logs: Arc<crate::mailbox::KeepLogs>,
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::sync::Arc;

    use heiko_luau_plugins::ui::LuauPluginsUi;
    use heiko_ui_plugin::{
        HostCx,
        PluginHost,
        Services,
        SkillsDir,
        UiPlugin,
        services::names,
    };

    use super::Registry;

    #[tokio::test]
    async fn registry_open_receives_declared_skills_dir_service() {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let skills_dir = dir.path().join("skills");

        let declaration = LuauPluginsUi.declaration();
        assert!(
            declaration
                .reach
                .services
                .iter()
                .any(|service| service == names::SKILLS_DIR),
            "heiko-luau-plugins must declare {}",
            names::SKILLS_DIR
        );

        let services = Services::default()
            .offer(names::SKILLS_DIR, SkillsDir(skills_dir.clone()))
            .scoped(LuauPluginsUi.name(), &declaration.reach.services);
        let cx = HostCx::new(
            store,
            tokio::runtime::Handle::current(),
            services,
            dir.path().to_path_buf(),
            Vec::new(),
            Arc::new(|_| {}),
        );

        let registry = Registry::new(&cx).await.unwrap();
        assert_eq!(registry.0.skills.as_deref(), Some(skills_dir.as_path()));
    }
}

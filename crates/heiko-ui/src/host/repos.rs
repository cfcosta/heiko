//! The host's repositories: importing and opening their checkouts, their
//! main chats, and tagging each run with how it started.

use super::*;

/// Records how a run started: the repository it works on, so history
/// lists the run under it, and its plan, so history shows it; then the
/// issue it works on, once it has one (ADR 0075).
pub(super) struct RunTag(
    pub(super) HostRecord,
    pub(super) Option<super::issues::Finding>,
);

#[async_trait]
impl Plugin for RunTag {
    fn name(&self) -> &str {
        HOST_RECORD
    }

    async fn start(
        &self,
        plan: &mut RunPlan,
        _ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        // Stored with the run's message: no run is without its place,
        // whenever heiko closes (ADR 0076: a top-level run has no parent
        // to tell it).
        let done = match serde_json::to_value(&self.0) {
            Ok(record) => {
                plan.record_with_input(record);
                true
            }
            Err(_) => false,
        };
        let (named, asker) = match self.1.clone() {
            Some(finding) => (finding.named, Some(finding.asker)),
            None => (None, None),
        };
        Ok(Box::new(TagOnce {
            record: self.0.clone(),
            done,
            named,
            asker,
        }))
    }
}

pub(super) struct TagOnce {
    pub(super) record: HostRecord,
    pub(super) done: bool,
    /// What the host says of the run's issue as it starts, until it said
    /// it.
    pub(super) named: Option<super::issues::Named>,
    /// What asks the plugins for the run's issue as each of its steps
    /// ends, while it has none.
    pub(super) asker: Option<super::issues::Asker>,
}

#[async_trait]
impl PluginRun for TagOnce {
    async fn on_event(&mut self, event: &RunEvent, ctx: &PluginCtx) {
        self.record_issue(event, ctx).await;
        // At its first turn: the run is stored by then.
        let RunEvent::TurnStart { run, .. } = event else {
            return;
        };
        if self.done || run != &ctx.run {
            return;
        }
        self.done = ctx.record(&self.record).await.is_ok();
    }
}

impl TagOnce {
    /// Records the run's issue at the first event after the host knows
    /// it: the run stores it itself, so what it knows of its own entries
    /// stays whole. The host asks the plugins once the run's first turn
    /// started, so no event waits for the answer but the run's end. A
    /// run that has none then asks the plugins again as each of its
    /// steps ends, and as it ends, until its agent opened one (ADR
    /// 0075).
    async fn record_issue(&mut self, event: &RunEvent, ctx: &PluginCtx) {
        if let Some(named) = &mut self.named {
            let ends = matches!(
                event,
                RunEvent::RunEnd { run, .. } if run == &ctx.run
            );
            let decided = match ends {
                true => named.wait().await,
                false => named.now(),
            };
            let Some(issue) = decided else {
                return;
            };
            self.named = None;
            if let Some(issue) = issue {
                self.asker = None;
                Self::tell(issue, ctx).await;
                return;
            }
        }
        let Some(asker) = &self.asker else {
            return;
        };
        let step_ends = matches!(
            event,
            RunEvent::TurnEnd { run, .. } | RunEvent::RunEnd { run, .. }
                if run == &ctx.run
        );
        if !step_ends {
            return;
        }
        if let Some(issue) = asker.ask(&ctx.run).await {
            self.asker = None;
            Self::tell(issue, ctx).await;
        }
    }

    /// Records `issue` with the run, and reports it: every interface's
    /// view of the run takes it at once.
    async fn tell(issue: String, ctx: &PluginCtx) {
        let record = heiko_ui_plugin::IssueRecord { issue };
        if let Err(error) = ctx.try_publish(&record).await {
            eprintln!("{}'s issue was not recorded: {error}", ctx.run.0);
        }
    }
}

/// How a stored run started, if it recorded it, with every repository
/// it works in by now.
pub(super) async fn stored_start(
    store: &Store,
    run: &str,
) -> Option<HostRecord> {
    let entries = store.plugin_entries(run, HOST_RECORD).await.ok()?;
    HostRecord::of(entries.iter().map(|(_, body)| body.as_str()))
}

/// The repository a stored run recorded as its home, if it did.
pub(super) async fn stored_repo(store: &Store, run: &str) -> Option<RepoId> {
    stored_start(store, run)
        .await
        .and_then(|record| record.repos.into_iter().next())
}

/// Every stored run's start tag ([`HostRecord`]), keyed by run id, with
/// every repository each run recorded across its turns.
pub(super) async fn stored_tags(
    store: &Store,
) -> anyhow::Result<HashMap<String, HostRecord>> {
    let mut bodies: HashMap<String, Vec<String>> = HashMap::new();
    for (run, body) in store.plugin_entries_everywhere(HOST_RECORD).await? {
        bodies.entry(run).or_default().push(body);
    }
    Ok(bodies
        .into_iter()
        .filter_map(|(run, bodies)| {
            let tag = HostRecord::of(bodies.iter().map(String::as_str))?;
            Some((run, tag))
        })
        .collect())
}

/// A stable 32-bit FNV-1a hash, for directory names.
pub(super) fn fnv(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// The checkout runs work in, which may still be importing. Anything
/// that needs it awaits [`CheckoutSlot::wait`].
pub(super) struct CheckoutSlot {
    state: tokio::sync::watch::Sender<CheckoutState>,
}

#[derive(Clone)]
pub(super) enum CheckoutState {
    Importing,
    Ready(Arc<dyn Repository>),
    /// The clone could not be imported, for this reason; runs
    /// cannot start in it.
    Failed(String),
}

impl CheckoutSlot {
    pub(super) fn new(state: CheckoutState) -> Arc<Self> {
        Arc::new(Self {
            state: tokio::sync::watch::Sender::new(state),
        })
    }

    pub(super) fn set(&self, state: CheckoutState) {
        self.state.send_replace(state);
    }

    pub(super) fn peek(&self) -> CheckoutState {
        self.state.borrow().clone()
    }

    /// The repository if it is imported now, without waiting.
    pub(super) fn ready(&self) -> Option<Arc<dyn Repository>> {
        match &*self.state.borrow() {
            CheckoutState::Ready(repository) => Some(repository.clone()),
            _ => None,
        }
    }

    /// The repository, once the import is over; `None` if it failed.
    pub(super) async fn wait(&self) -> Option<Arc<dyn Repository>> {
        let mut state = self.state.subscribe();
        let state = state
            .wait_for(|state| !matches!(state, CheckoutState::Importing))
            .await
            .ok()?;
        match &*state {
            CheckoutState::Ready(repository) => Some(repository.clone()),
            _ => None,
        }
    }
}

/// All repository/project catalog state guarded by one lock so `repos`,
/// `list`, `updating`, and `last_update` never observe torn snapshots or
/// lock-ordering conflicts.
#[derive(Default)]
pub(super) struct CatalogState {
    /// The repositories of this session, in the list's order. Removed
    /// ones stay here, unlisted, for their runs.
    pub(super) repos: Vec<RepoSlot>,
    pub(super) list: ProjectList,
    /// Repositories taking in new commits now.
    pub(super) updating: Vec<String>,
    /// What the latest update found.
    pub(super) last_update: Option<String>,
}

/// Proof that the caller holds a repository's lifecycle lock
/// (`RepoState::starting`), serializing run starts, landings, drops, and
/// sweeps on that repository.
pub(super) struct RepoPermit<'a> {
    _guard: tokio::sync::MutexGuard<'a, ()>,
}

/// What one repository serializes (ADR 0028): its own multi-step work,
/// so work in another repository never waits on it.
#[derive(Default)]
pub(super) struct RepoState {
    /// Held while a run starts, a landing rewrites the stack, a run is
    /// dropped, or a sweep reads who owns what: a main chat's turn must
    /// not start on a stack a landing is rewriting, and a run cannot be
    /// landed and dropped concurrently.
    starting: Arc<tokio::sync::Mutex<()>>,
    /// Held while a main chat's landing queue changes or drains.
    pub(super) draining: tokio::sync::Mutex<()>,
    /// Latest landing forecast generation for this repository (lock-free).
    pub(super) forecast_seq: std::sync::atomic::AtomicU64,
    /// Sub-agents of this repository's runs, initialized once on first use.
    pub(super) sub_agents: std::sync::OnceLock<SubAgents>,
}

impl RepoState {
    /// Acquires the repository's lifecycle permit.
    pub(super) async fn lock_lifecycle(&self) -> RepoPermit<'_> {
        RepoPermit {
            _guard: self.starting.lock().await,
        }
    }

    /// Acquires an owned lifecycle guard on this repository (`OwnedMutexGuard`)
    /// for multi-repository operations that hold sorted locks together.
    pub(super) async fn lock_lifecycle_owned(
        &self,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        self.starting.clone().lock_owned().await
    }
}

/// Deduplicates and sorts `repo_ids` in deterministic [`RepoId`] order so
/// multi-repository lock acquisitions never AB/BA deadlock.
pub(super) fn sorted_unique_repo_ids(repo_ids: &[RepoId]) -> Vec<RepoId> {
    let mut ordered = repo_ids.to_vec();
    ordered.sort();
    ordered.dedup();
    ordered
}

/// A listed repository: its clone, and the checkout runs in it work in.
#[derive(Clone)]
pub(super) struct RepoSlot {
    pub(super) id: RepoId,
    pub(super) name: String,
    /// Where it is fetched from: the forge's URL for a clone from there,
    /// and for a local repository whose pushes go there.
    pub(super) remote: Option<String>,
    pub(super) path: PathBuf,
    /// Resolved checkout directory (cached once at slot creation so reading
    /// slots under `self.repos` never runs blocking `canonicalize`).
    pub(super) checkout_dir: PathBuf,
    /// A local repository, worked in the person's folder (ADR 0043).
    pub(super) local: Option<Local>,
    pub(super) checkout: Arc<CheckoutSlot>,
}

impl RepoSlot {
    /// The repository's checkout, as the kernel asks it, once imported.
    pub(super) async fn repository(
        &self,
    ) -> anyhow::Result<Arc<dyn Repository>> {
        self.checkout
            .wait()
            .await
            .ok_or_else(|| match self.checkout.peek() {
                CheckoutState::Failed(why) => {
                    anyhow::anyhow!(
                        "{} could not be imported: {why}",
                        self.name
                    )
                }
                _ => anyhow::anyhow!("{} is not imported", self.name),
            })
    }
}

/// Why a repository's checkout cannot be opened: no plugin fills the
/// `heiko.vcs` slot.
pub(super) fn no_vcs() -> anyhow::Error {
    anyhow::anyhow!(
        "No plugin fills {}: heiko has nothing to open repositories with",
        heiko_ui_plugin::vcs::VCS.name()
    )
}

/// Why nothing can be cloned, pushed or opened a pull request on: no
/// plugin fills the `heiko.forge` slot.
pub(super) fn no_forge() -> anyhow::Error {
    anyhow::anyhow!(
        "No plugin fills {}: heiko has nowhere to clone from, push to or \
         open pull requests on",
        heiko_ui_plugin::forge::FORGE.name()
    )
}

/// Why a folder was not added as a local repository
/// ([`Host::add_local`]).
#[derive(Debug)]
pub enum NotAdded {
    /// Inspecting the folder refused it, saying what to add instead: the
    /// VCS plugin's refusal, to downcast.
    Refused(anyhow::Error),
    /// The folder is listed already, as `name`.
    Listed { folder: PathBuf, name: String },
    /// Setting it up or listing it failed: nothing is listed.
    Failed(anyhow::Error),
}

impl std::fmt::Display for NotAdded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(refusal) => write!(f, "{refusal:#}"),
            Self::Listed { folder, name } => {
                write!(f, "{} is listed already, as {name}", folder.display())
            }
            Self::Failed(error) => write!(f, "{error:#}"),
        }
    }
}

impl std::error::Error for NotAdded {}

/// A name for a new workspace: `slug` (a message's first words), then
/// the time in hex, so it says what it is for and stays unique.
pub(super) fn workspace_name(slug: &str) -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    format!("{slug}-{millis:x}")
}

/// Clones a repository from the forge on the host's runtime, reporting
/// how it goes to onboarding's list, and adds it to the sidebar once
/// done.
pub(super) fn clone_into_heiko(
    host: &Arc<Host>,
    name: &str,
    into: &AddTo,
    existing_project: Option<ProjectId>,
    request: Option<uuid::Uuid>,
    out: &super::driver::OutTx,
) -> tokio::task::JoinHandle<()> {
    let report = {
        let name = name.to_owned();
        move |state, id| {
            let clone = RepoClone {
                name: name.clone(),
                state,
                id,
            };
            match &existing_project {
                Some(project) => SetupUpdate::CloneForProject {
                    project: project.clone(),
                    clone,
                    request,
                },
                None => SetupUpdate::Clone(clone),
            }
        }
    };
    let detail = match host.forge() {
        Some(forge) => format!("fetching from {}", forge.name()),
        None => "fetching".into(),
    };
    super::driver::send_update(
        out,
        HostUpdate::Setup(report(
            CloneState::Cloning { share: 0.3, detail },
            None,
        )),
    );
    let job = {
        let (name, into) = (name.to_owned(), into.clone());
        host.spawn(async move |cloner| {
            let repo = cloner.clone_from_forge_into(&name, &into).await?;
            let project = cloner.project_entry(&repo.project).await;
            anyhow::Ok((project, repo))
        })
    };
    let out = out.clone();
    host.runtime.spawn(async move {
        let cloned = match job.await {
            Ok(result) => result.map_err(|error| format!("{error:#}")),
            Err(error) => Err(error.to_string()),
        };
        let (state, id) = match cloned {
            Ok((project, repo)) => {
                let id = repo.id.clone();
                super::driver::send_update(
                    &out,
                    HostUpdate::Repo {
                        project,
                        repo: Box::new(repo),
                    },
                );
                (CloneState::Ready, Some(id))
            }
            Err(error) => (CloneState::Failed(error), None),
        };
        let update = report(state, id);
        super::driver::send_update(&out, HostUpdate::Setup(update));
    })
}

impl Host {
    /// Opens or copies a repository's checkout on the host's runtime;
    /// the catalog follows once it is done. A local repository opens
    /// where it was set up, laid out as it was listed.
    pub(super) fn spawn_import(&self, slot: &RepoSlot) {
        let checkout = slot.checkout.clone();
        let source = slot.path.to_string_lossy().into_owned();
        let dir = slot.checkout_dir.clone();
        // heiko's own repositories are made here the first time, each with
        // what it starts with; a clone is a checkout from the start.
        let first_files = self
            .config
            .kind_of(&slot.path)
            .map(|(_, kind)| (kind.first_files)());
        let how = if let Some(local) = &slot.local {
            Open::Local {
                folder: local.folder.clone(),
                main_dir: local.main_dir.clone(),
                runs_dir: local.runs_dir.clone(),
            }
        } else if let Some(first_files) = first_files {
            Open::OrInit(first_files)
        } else if dir == slot.path {
            Open::Existing
        } else {
            Open::OrImport(slot.path.clone())
        };
        let catalog = self.catalog_wanted.clone();
        let vcs = self.vcs();
        self.runtime.spawn(async move {
            let opened = match &vcs {
                Some(vcs) => vcs.open(&dir, how).await,
                None => Err(no_vcs()),
            };
            checkout.set(match opened {
                Ok(repository) => CheckoutState::Ready(repository),
                Err(error) => {
                    eprintln!("heiko-ui: cannot import {source}: {error:#}");
                    CheckoutState::Failed(format!("{error:#}"))
                }
            });
            catalog.notify_one();
        });
    }

    /// Lists `repository` as the repository `name`, in place of any
    /// listed under that name, for a host built elsewhere: runs in it get
    /// a workspace each there, as in a clone from the forge.
    pub fn with_repository(
        self,
        name: &str,
        repository: Arc<dyn Repository>,
    ) -> Self {
        let path = repository.root().to_owned();
        let id = {
            let mut cat = self.catalog_state();
            let list = &mut cat.list;
            let before = list.repos.iter().find(|listed| listed.name == name);
            let id = before.map_or_else(new_id, |listed| listed.id.clone());
            // Removed from its project before, it stays removed.
            let hidden = before.is_some_and(|listed| listed.hidden);
            list.repos.retain(|listed| listed.name != name);
            list.repos.push(Listed {
                id: id.clone(),
                name: name.to_owned(),
                path: path.clone(),
                hidden,
                forge: None,
                kind: None,
                local: None,
            });
            // In the project it was in, or one of its own.
            list.settle();
            id
        };
        let checkout_dir = self.config.checkout_dir_of(&path);
        let mut cat = self.catalog_state();
        let repos = &mut cat.repos;
        repos.retain(|slot| slot.name != name);
        repos.push(RepoSlot {
            id,
            name: name.to_owned(),
            remote: None,
            path,
            checkout_dir,
            local: None,
            checkout: CheckoutSlot::new(CheckoutState::Ready(repository)),
        });
        drop(cat);
        // Kept, so the next start lists it under the same id: its runs
        // and its project's records name it by that.
        if let Err(error) = self.setting_up(self.save_list()) {
            eprintln!("heiko-ui: cannot save the list with {name}: {error:#}");
        }
        self
    }

    /// The chat a turn a plugin asks for goes to
    /// ([`heiko_ui_plugin::Conversations::turn`]): `run` while it takes
    /// messages, else a new one in `repo`'s project, with its view for
    /// every interface to list.
    pub(super) async fn conversation_for(
        &self,
        repo: &str,
        run: Option<&str>,
    ) -> anyhow::Result<(RunId, Option<RunView>)> {
        if let Some(run) = run.map(|run| RunId(run.into()))
            && self.wakeable(&run).await?
        {
            return Ok((run, None));
        }
        let view = self.new_conversation(repo).await?;
        Ok((view.id.clone(), Some(view)))
    }

    /// A new chat in `repo`'s project with nothing said in it yet: a run
    /// that starts empty and finished, which the turn that made it
    /// resumes.
    pub async fn new_conversation(
        &self,
        repo: &str,
    ) -> anyhow::Result<RunView> {
        self.new_conversation_with_record(self.record_for(repo))
            .await
    }

    pub(super) async fn new_conversation_with_record(
        &self,
        record: HostRecord,
    ) -> anyhow::Result<RunView> {
        let id = uuid::Uuid::now_v7().to_string();
        self.store
            .create_run(&heiko_store::NewRun {
                id: &id,
                workflow_id: None,
                agent: "coder",
                kind: RunKind::Root,
                model: &self.default_model(),
                turns: 0,
            })
            .await?;
        // Tagged with its repository, as a run's first turn would.
        let tag = Entry::Plugin {
            plugin: HOST_RECORD.to_owned(),
            body: serde_json::to_string(&record)?,
        };
        self.store
            .append_turn(&id, &[tag], TurnUsage::default())
            .await?;
        self.store.finish_run(&id, Status::Done, None, None).await?;
        let record = self
            .store
            .run(&id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No run {id}"))?;
        let mut view =
            super::history::stored_view(&self.store, &record).await?;
        self.fill_context_window(&mut view, &self.models());
        Ok(view)
    }

    /// The locks and per-repo state of repository `id`, made the first time.
    pub(super) fn repo_state(&self, id: &RepoId) -> Arc<RepoState> {
        self.repo_states
            .lock()
            .expect("not poisoned")
            .entry(id.clone())
            .or_default()
            .clone()
    }

    /// Resolves a repository's [`RepoState`] by listed name, falling back to a
    /// synthetic `RepoId` if the name is not currently listed.
    pub(super) fn repo_state_by_name(&self, name: &str) -> Arc<RepoState> {
        let id = self
            .slot(name)
            .map(|slot| slot.id)
            .unwrap_or_else(|| RepoId(name.to_owned()));
        self.repo_state(&id)
    }

    /// The locks of the repository `run` works in.
    pub(super) async fn repo_state_of(
        &self,
        run: &RunId,
    ) -> anyhow::Result<Arc<RepoState>> {
        Ok(self.repo_state(&self.slot_of_run(run).await?.id))
    }

    /// Acquires lifecycle locks across `repo_ids` in deterministic sorted
    /// [`RepoId`] order (deduplicated) so concurrent multi-repository
    /// operations (`sweep`, `land_all_atomic`, megamerge refreshes) never
    /// AB/BA deadlock.
    pub(super) async fn lock_repos_sorted(
        &self,
        repo_ids: &[RepoId],
    ) -> Vec<tokio::sync::OwnedMutexGuard<()>> {
        let ordered = sorted_unique_repo_ids(repo_ids);
        let mut guards = Vec::with_capacity(ordered.len());
        for id in &ordered {
            guards.push(self.repo_state(id).lock_lifecycle_owned().await);
        }
        guards
    }

    pub(super) fn slot(&self, name: &str) -> Option<RepoSlot> {
        self.catalog_state()
            .repos
            .iter()
            .find(|slot| slot.name == name)
            .cloned()
    }

    pub(super) fn slot_by_id(&self, id: &str) -> Option<RepoSlot> {
        self.catalog_state()
            .repos
            .iter()
            .find(|slot| slot.id.0 == id)
            .cloned()
    }

    pub(super) fn listed_repo_ids(&self) -> std::collections::HashSet<String> {
        self.catalog_state()
            .repos
            .iter()
            .map(|slot| slot.id.0.to_string())
            .collect()
    }

    /// The repository `run` works in: as this session started it, or as
    /// the store recorded it.
    pub(super) async fn slot_of_run(
        &self,
        run: &RunId,
    ) -> anyhow::Result<RepoSlot> {
        let name = match self.session_of(run).repo {
            Some(name) => Some(name),
            None => match stored_repo(&self.store, &run.0).await {
                Some(id) => self.name_of(&id),
                None => self.repo_of_parent(run).await,
            },
        };
        name.and_then(|name| self.slot(&name)).ok_or_else(|| {
            anyhow::anyhow!("{} works in no listed repository", run.0)
        })
    }

    /// The repository of the run `run` was forked from or called by, for
    /// a run heiko closed under before its first turn recorded where it
    /// works: a fork or a sub-agent works where its parent does.
    async fn repo_of_parent(&self, run: &RunId) -> Option<String> {
        let record = self.store.run(&run.0).await.ok()??;
        let (RunKind::Fork { parent, .. } | RunKind::Subagent { parent, .. }) =
            record.kind
        else {
            return None;
        };
        let id = stored_repo(&self.store, &parent).await?;
        self.name_of(&id)
    }

    /// The id of the project the repository listed as `repo` is in.
    pub fn project_of(&self, repo: &str) -> Option<ProjectId> {
        self.catalog_state()
            .list
            .project_of_named(repo)
            .map(|project| project.id.clone())
    }

    /// The name of the repository listed with the id `id`.
    pub(super) fn name_of(&self, id: &RepoId) -> Option<String> {
        self.catalog_state()
            .list
            .repo_by_id(id)
            .map(|listed| listed.name.clone())
    }

    /// What a run that starts in the repository `repo` records of where
    /// it works: the project the repository is in now, and the
    /// repository as its home.
    pub(super) fn record_for(&self, repo: &str) -> HostRecord {
        let cat = self.catalog_state();
        let list = &cat.list;
        let Some(listed) = list.repo(repo) else {
            return HostRecord::default();
        };
        HostRecord {
            project: list
                .project_of(&listed.id)
                .map(|project| project.id.clone())
                .unwrap_or_default(),
            repos: vec![listed.id.clone()],
            ..HostRecord::default()
        }
    }

    pub(super) fn record_for_repository(
        &self,
        id: &RepoId,
    ) -> anyhow::Result<HostRecord> {
        let catalog = self.catalog_state();
        anyhow::ensure!(
            catalog.list.repo_by_id(id).is_some(),
            "The repository is no longer listed"
        );
        let project = catalog.list.project_of(id).ok_or_else(|| {
            anyhow::anyhow!("The repository is outside a project")
        })?;
        Ok(HostRecord {
            project: project.id.clone(),
            repos: vec![id.clone()],
            ..HostRecord::default()
        })
    }

    /// Whether a repository is still being imported.
    pub fn is_importing(&self) -> bool {
        self.catalog_state().repos.iter().any(|slot| {
            matches!(slot.checkout.peek(), CheckoutState::Importing)
        })
    }

    /// Lists the clone of `full_name` at `dir`, in the project `into`
    /// says, and starts importing it. Returns it as the sidebar shows it.
    pub(super) async fn list_clone(
        &self,
        dir: &Path,
        full_name: &str,
        into: &AddTo,
    ) -> anyhow::Result<Repo> {
        let dir = tokio::fs::canonicalize(dir)
            .await
            .unwrap_or_else(|_| dir.to_owned());
        let (name, id) = {
            let mut cat = self.catalog_state();
            let list = &mut cat.list;
            if let AddTo::Project(project) = into {
                anyhow::ensure!(
                    list.lists(project),
                    "The destination project is no longer listed"
                );
            }
            let name = list.list(&dir, into);
            if let Some(listed) = list.repo_mut(&name) {
                listed.forge = Some(full_name.to_owned());
            }
            let id = list.id_of(&name);
            (name, id)
        };
        self.save_list().await?;
        if self.slot(&name).is_none() {
            let checkout_dir = self.config.checkout_dir_of_async(&dir).await;
            let slot = RepoSlot {
                id: id.clone(),
                name: name.clone(),
                remote: self.forge().map(|forge| forge.clone_url(full_name)),
                path: dir.clone(),
                checkout_dir,
                local: None,
                checkout: CheckoutSlot::new(CheckoutState::Importing),
            };
            self.spawn_import(&slot);
            self.catalog_state().repos.push(slot);
        }
        let _ = (dir, id);
        self.show_project_of_repo(&name).await;
        if let Some(proj) = self.project_of(&name) {
            self.notify_project_megamerge(&proj);
        }
        self.repo_entry(&name)
    }

    /// The repository listed as `name`, as the catalog has it, without
    /// what is read from its checkout (its main chat, trunk, and what is
    /// not pushed).
    pub(super) fn repo_entry(&self, name: &str) -> anyhow::Result<Repo> {
        let cat = self.catalog_state();
        let list = &cat.list;
        let listed = list
            .repo(name)
            .ok_or_else(|| anyhow::anyhow!("No repository {name}"))?;
        let mut repo =
            Repo::new(&listed.name, listed.path.display().to_string());
        repo.id = listed.id.clone();
        repo.project = list
            .project_of(&listed.id)
            .map(|project| project.id.clone())
            .unwrap_or_default();
        repo.kind = listed.kind.clone();
        repo.forge = listed.forge.clone();
        repo.hidden = listed.hidden;
        Ok(repo)
    }

    /// The project `id` as the catalog has it, with each plugin's data
    /// for it; an empty one when it is not listed.
    pub async fn project_entry(
        &self,
        id: &ProjectId,
    ) -> crate::catalog::Project {
        let listed = self.catalog_state().list.project(id).cloned();
        let Some(listed) = listed else {
            return crate::catalog::Project::default();
        };
        let mut project = crate::catalog::Project::new(
            listed.id.clone(),
            listed.name,
            listed.repos,
        );
        project.hidden = listed.hidden;
        if let Some(ctx) = self.project_ctx(id) {
            project.plugins = self.registered_project_data(&ctx).await;
        }
        project
    }

    /// Lists the project of the repository `name` again when it was
    /// removed: in the list, and in the hidden set every interface
    /// shares.
    async fn show_project_of_repo(&self, name: &str) {
        let project = {
            let mut cat = self.catalog_state();
            let list = &mut cat.list;
            let Some(id) = list.repo(name).map(|listed| listed.id.clone())
            else {
                return;
            };
            list.show_project_of(&id);
            list.project_of(&id).map(|project| project.id.clone())
        };
        if let Some(project) = project {
            let _ = self.show_project_crdt(&project.0);
            if let Err(error) = self.save_crdt().await {
                eprintln!("heiko-ui: cannot save CRDT state: {error:#}");
            }
        }
    }

    /// The repositories the forge's sign-in reaches, for setup to pick
    /// from: the most recently pushed first.
    pub async fn forge_repos(
        &self,
    ) -> anyhow::Result<Vec<heiko_ui_plugin::forge::ForgeRepo>> {
        let forge = self.forge().ok_or_else(no_forge)?;
        forge.repos().await
    }

    /// Clones `full_name` from the forge as
    /// [`Self::clone_from_forge_into`] does, as a project of its own.
    pub async fn clone_from_forge(
        &self,
        full_name: &str,
    ) -> anyhow::Result<Repo> {
        self.clone_from_forge_into(full_name, &AddTo::Own).await
    }

    /// Clones `full_name` (`owner/name`) from the forge with its
    /// sign-in, unless it was cloned before, and lists it in the project
    /// `into` says. Waits for the clone; the import goes on in the
    /// background.
    pub async fn clone_from_forge_into(
        &self,
        full_name: &str,
        into: &AddTo,
    ) -> anyhow::Result<Repo> {
        if let AddTo::Project(project) = into {
            anyhow::ensure!(
                self.catalog_state().list.lists(project),
                "The destination project is no longer listed"
            );
        }
        let forge = self.forge().ok_or_else(no_forge)?;
        let remote = forge.remote(full_name).await?;
        let (owner, name) = full_name
            .split_once('/')
            .filter(|(owner, name)| {
                [owner, name].iter().all(|part| {
                    !part.is_empty()
                        && !part.starts_with('.')
                        && !part.contains('/')
                })
            })
            .ok_or_else(|| anyhow::anyhow!("{full_name} is not owner/name"))?;
        let vcs = self.vcs().ok_or_else(no_vcs)?;
        let dir = self.config.forge_dir(forge.id()).join(owner).join(name);
        if !vcs.is_checkout(&dir) {
            vcs.clone_repository(remote, &dir).await?;
        }
        self.list_clone(&dir, full_name, into).await
    }

    /// Adds the folder `folder` on this computer as a local repository,
    /// worked in where it is (ADR 0043): inspects it, sets it up in place
    /// (`Vcs::setup_local`, all or nothing), and lists it with where its
    /// pushes go. Returns it as the sidebar shows it.
    ///
    /// `progress` hears of each step of the setup before it starts, and
    /// stops the setup by breaking. It runs while the VCS plugin holds the
    /// folder's lock, on a blocking thread: it must be quick,
    /// as sending on a channel is.
    ///
    /// A folder inspecting refuses comes back as [`NotAdded::Refused`],
    /// with what to add instead; one listed already as
    /// [`NotAdded::Listed`]. One the person removed from the list is
    /// listed again as it was. When adding fails, nothing is listed, and
    /// the setup's failure leaves the folder as it was.
    pub async fn add_local(
        &self,
        folder: &Path,
        progress: impl FnMut(
            heiko_ui_plugin::vcs::SetupStep,
        ) -> std::ops::ControlFlow<()>
        + Send
        + 'static,
    ) -> Result<Repo, NotAdded> {
        self.add_local_into(folder, AddTo::Own, progress).await
    }

    /// Adds the local repository at `folder` as [`Self::add_local`]
    /// does, in the project `into` says.
    pub async fn add_local_into(
        &self,
        folder: &Path,
        into: AddTo,
        progress: impl FnMut(
            heiko_ui_plugin::vcs::SetupStep,
        ) -> std::ops::ControlFlow<()>
        + Send
        + 'static,
    ) -> Result<Repo, NotAdded> {
        let _turn = self.adding_local_repo.lock().await;
        let ensure_target =
            |list: &config::ProjectList| -> Result<(), NotAdded> {
                if let AddTo::Project(project) = &into
                    && !list.lists(project)
                {
                    return Err(NotAdded::Failed(anyhow::anyhow!(
                        "The destination project is no longer listed"
                    )));
                }
                Ok(())
            };
        ensure_target(&self.catalog_state().list)?;
        let vcs = self.vcs().ok_or_else(no_vcs);
        let vcs = vcs.map_err(NotAdded::Failed)?;
        let found = vcs.inspect(folder).await.map_err(NotAdded::Refused)?;
        let listed = {
            let cat = self.catalog_state();
            let list = &cat.list;
            list.repos
                .iter()
                .find(|listed| {
                    listed
                        .local
                        .as_ref()
                        .is_some_and(|local| local.folder == found.root)
                })
                // Removed from its project, or its project hidden:
                // adding it again lists it again.
                .map(|listed| (listed.name.clone(), !list.shows(&listed.name)))
        };
        match listed {
            Some((name, false)) => {
                return Err(NotAdded::Listed {
                    folder: found.root,
                    name,
                });
            }
            Some((name, true)) => {
                return self
                    .list_again_into(&name, &into)
                    .await
                    .map_err(NotAdded::Failed);
            }
            None => {}
        }
        let push = self.push_to(&found).await;
        let folder = found.root;
        // If a prior add completed in-place setup under this host's local
        // data directory but failed or crashed before saving the project
        // catalog, adopt that exact setup and ID instead of allocating a
        // duplicate ID and second main workspace.
        let adopted = vcs
            .existing_local_setup(&folder)
            .await
            .ok()
            .flatten()
            .and_then(|existing| {
                let is_main = existing.main_dir.file_name()
                    == Some(std::ffi::OsStr::new("main"));
                let parent = existing.main_dir.parent()?;
                let existing_id =
                    RepoId(parent.file_name()?.to_str()?.to_owned());
                if !is_main
                    || existing_id.0.is_empty()
                    || self.config.local_dir(&existing_id) != parent
                {
                    return None;
                }
                Some((existing_id, existing.main_dir, existing.runs_dir))
            });
        let (id, main_dir, runs_dir, repository) =
            if let Some((existing_id, main_dir, runs_dir)) = adopted {
                let repository = vcs
                    .open(
                        &folder,
                        Open::Local {
                            folder: folder.clone(),
                            main_dir: main_dir.clone(),
                            runs_dir: runs_dir.clone(),
                        },
                    )
                    .await
                    .map_err(NotAdded::Failed)?;
                (existing_id, main_dir, runs_dir, repository)
            } else {
                let id = new_id();
                let dir = self.config.local_dir(&id);
                let runs = dir.join("runs");
                let runs_dir = runs.join(vcs.runs_dir_name(&runs, &folder));
                let main_dir = dir.join("main");
                let repository = vcs
                    .setup_local(
                        &folder,
                        main_dir.clone(),
                        runs_dir.clone(),
                        Box::new(progress),
                    )
                    .await
                    .map_err(NotAdded::Failed)?;
                (id, main_dir, runs_dir, repository)
            };
        let local = Local {
            folder: folder.clone(),
            main_dir,
            runs_dir,
            main_workspace: repository.main_workspace().to_owned(),
            push,
            links: Vec::new(),
        };
        let name = {
            let mut cat = self.catalog_state();
            ensure_target(&cat.list)?;
            cat.list.list_local(id.clone(), local.clone(), &into)
        };
        let checkout_dir = self.config.local_dir(&id);
        let slot = RepoSlot {
            id: id.clone(),
            name: name.clone(),
            remote: self.listed(&name).and_then(|l| self.remote_of(&l)),
            path: folder.clone(),
            checkout_dir,
            local: Some(local),
            checkout: CheckoutSlot::new(CheckoutState::Ready(
                repository.clone(),
            )),
        };
        self.catalog_state().repos.push(slot);
        // Kept, or not listed at all: the next start lists what this
        // one did.
        if let Err(error) = self.save_list().await {
            let mut cat = self.catalog_state();
            cat.list.repos.retain(|listed| listed.name != name);
            cat.list.settle();
            cat.repos.retain(|slot| slot.name != name);
            return Err(NotAdded::Failed(error));
        }
        // Added into a project hidden before, it shows the project
        // again, for every interface too.
        self.show_project_of_repo(&name).await;
        if let Some(proj) = self.project_of(&name) {
            self.notify_project_megamerge(&proj);
        }
        self.catalog_changed();
        let _ = (folder, id, repository);
        self.repo_entry(&name).map_err(NotAdded::Failed)
    }

    /// Lists the repository `name` again, which the person removed from
    /// the list, into `into` (or where it was for [`AddTo::Own`]).
    /// Returns it as the sidebar shows it.
    async fn list_again_into(
        &self,
        name: &str,
        into: &AddTo,
    ) -> anyhow::Result<Repo> {
        let (id, path) = {
            let mut cat = self.catalog_state();
            let list = &mut cat.list;
            if let AddTo::Project(project) = into {
                anyhow::ensure!(
                    list.lists(project),
                    "The destination project is no longer listed"
                );
            }
            let was_shown = list.shows(name);
            let (id, path) = {
                let listed = list
                    .repos
                    .iter_mut()
                    .find(|listed| listed.name == name)
                    .ok_or_else(|| anyhow::anyhow!("No repository {name}"))?;
                listed.hidden = false;
                (listed.id.clone(), listed.path.clone())
            };
            list.relist_into(&id, name, was_shown, into);
            (id, path)
        };
        self.show_project_of_repo(name).await;
        self.save_list().await?;
        if let Some(proj) = self.project_of(name) {
            self.notify_project_megamerge(&proj);
        }
        if self.slot(name).is_none()
            && let Some(listed) = self.listed(name)
        {
            let checkout_dir = if listed.local.is_some() {
                self.config.local_dir(&id)
            } else {
                self.config.checkout_dir_of_async(&path).await
            };
            let slot = RepoSlot {
                id: id.clone(),
                name: name.to_owned(),
                remote: self.remote_of(&listed),
                path: path.clone(),
                checkout_dir,
                local: listed.local.clone(),
                checkout: CheckoutSlot::new(CheckoutState::Importing),
            };
            self.spawn_import(&slot);
            self.catalog_state().repos.push(slot);
        }
        self.catalog_changed();
        let _ = path;
        self.repo_entry(name)
    }

    /// The repository listed as `name`, as the list keeps it.
    pub(super) fn listed(&self, name: &str) -> Option<Listed> {
        self.catalog_state()
            .list
            .repos
            .iter()
            .find(|listed| listed.name == name)
            .cloned()
    }

    /// Where a local repository's pushes go, chosen as it is added (ADR
    /// 0043): its `origin`'s repository on the forge, SSH or HTTPS, when
    /// the forge's sign-in can push there, else nowhere.
    async fn push_to(&self, found: &LocalFolder) -> PushTo {
        let Some(forge) = self.forge() else {
            return PushTo::Nowhere;
        };
        let Some(full_name) = found
            .origin
            .as_ref()
            .and_then(|origin| forge.repository_of(origin))
        else {
            return PushTo::Nowhere;
        };
        match forge.can_push(&full_name).await {
            Ok(true) => PushTo::Forge(full_name),
            Ok(false) => PushTo::Nowhere,
            Err(error) => {
                eprintln!(
                    "heiko-ui: cannot ask {} about {full_name}: {error:#}",
                    forge.name()
                );
                PushTo::Nowhere
            }
        }
    }

    /// Brings new commits from the forge into a repository's checkout.
    /// New runs start from the new trunk; runs going on keep their code.
    /// Signed out, it fetches without a token.
    pub async fn update_repo(&self, name: &str) -> anyhow::Result<Updated> {
        self.update_repo_with_scope(name, None).await
    }

    pub(super) async fn update_repo_with_scope(
        &self,
        name: &str,
        scope: Option<&heiko_ui_state::workspace::RepoOperation>,
    ) -> anyhow::Result<Updated> {
        let slot = {
            let catalog = self.catalog_state();
            if let Some(scope) = scope {
                anyhow::ensure!(
                    catalog.list.admits_repo_operation(name, scope),
                    "Repository has changed"
                );
            }
            catalog.repos.iter().find(|slot| slot.name == name).cloned()
        }
        .ok_or_else(|| anyhow::anyhow!("No repository {name}"))?;
        let repository = slot.repository().await?;
        if let Some(error) = self.local_has_no_remote(name) {
            return Err(error);
        }
        let forge = self.forge().ok_or_else(no_forge)?;
        let full_name = self.forge_of(name).ok_or_else(|| {
            anyhow::anyhow!("{name} was not cloned from {}", forge.name())
        })?;
        // Signed in, fetch with the forge's token (even if the account display
        // name has not been cached yet); signed out, fetch anonymously so
        // public repositories still update.
        let remote = match forge.remote(&full_name).await {
            Ok(remote) => remote,
            Err(_) => Remote {
                url: forge.clone_url(&full_name),
                token: None,
            },
        };
        let updated = repository.update(remote).await?;
        if updated.changed()
            && let Some(proj) = self.project_of(name)
        {
            self.notify_project_megamerge(&proj);
        }
        Ok(updated)
    }

    /// Lists heiko's own repositories of each kind the plugins keep
    /// (`UiPlugin::repo_kinds`), as heiko starts: a kind with one, the
    /// first time (it is made when it is opened); a kind with one per
    /// folder, each folder not listed yet, and those whose folder is
    /// gone forgotten.
    pub(super) async fn list_kinds(&self) {
        use heiko_ui_plugin::kinds::KindList;
        for (_, kind) in crate::hosted::repo_kinds() {
            let dir = self.config.kind_dir(kind.root);
            match kind.list {
                KindList::One { name } => {
                    let mut cat = self.catalog_state();
                    let list = &mut cat.list;
                    let listed = list.repos.iter().any(|listed| {
                        listed.kind.as_deref() == Some(kind.kind)
                            && listed.path == dir
                    });
                    if !listed {
                        list.repos.push(Listed {
                            id: new_id(),
                            name: name.to_owned(),
                            path: dir,
                            hidden: false,
                            forge: None,
                            kind: Some(kind.kind.to_owned()),
                            local: None,
                        });
                    }
                }
                KindList::Each { valid } => {
                    let mut found = Vec::new();
                    if let Ok(mut entries) = tokio::fs::read_dir(&dir).await {
                        while let Ok(Some(entry)) = entries.next_entry().await {
                            let is_dir = entry
                                .file_type()
                                .await
                                .is_ok_and(|file| file.is_dir());
                            let name = entry
                                .file_name()
                                .to_string_lossy()
                                .into_owned();
                            if is_dir && valid(&name) {
                                found.push(entry.path());
                            }
                        }
                    }
                    found.sort();
                    let mut cat = self.catalog_state();
                    let list = &mut cat.list;
                    list.repos.retain(|listed| {
                        listed.kind.as_deref() != Some(kind.kind)
                            || found.contains(&listed.path)
                    });
                    for path in &found {
                        if !list.repos.iter().any(|listed| listed.path == *path)
                        {
                            list.list_as(
                                path,
                                Some(kind.kind.to_owned()),
                                &AddTo::Own,
                            );
                        }
                    }
                }
            }
        }
        // Each of heiko's own repositories is a project of one.
        self.catalog_state().list.settle();
        if let Err(error) = self.save_list().await {
            eprintln!(
                "heiko-ui: cannot list heiko's own repositories: {error:#}"
            );
        }
    }

    /// Makes the repository `name` of `kind`, one a plugin keeps one per
    /// folder (an agent's, ADR 0037), lists it, starts opening its
    /// checkout and makes its main chat. Returns it as the sidebar shows
    /// it.
    pub async fn make_repo(
        &self,
        kind: &str,
        name: &str,
    ) -> anyhow::Result<Repo> {
        use heiko_ui_plugin::kinds::KindList;
        let Some((_, found)) = crate::hosted::repo_kinds()
            .into_iter()
            .find(|(_, known)| known.kind == kind)
        else {
            anyhow::bail!("No plugin keeps repositories of the kind {kind}");
        };
        let KindList::Each { valid } = found.list else {
            anyhow::bail!("There is only one repository of the kind {kind}");
        };
        anyhow::ensure!(
            valid(name),
            "A name is lower-case letters, digits and dashes, starting with \
             a letter: {name} is not"
        );
        let parent = self.config.kind_dir(found.root);
        tokio::fs::create_dir_all(&parent).await?;
        let dir = parent.join(name);
        match tokio::fs::create_dir(&dir).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                anyhow::bail!("There is one named {name} already");
            }
            Err(error) => return Err(error.into()),
        }
        let (name, id) = {
            let mut cat = self.catalog_state();
            let list = &mut cat.list;
            let name = list.list_as(&dir, Some(kind.to_owned()), &AddTo::Own);
            let id = list.id_of(&name);
            (name, id)
        };
        self.save_list().await?;
        let checkout_dir = self.config.checkout_dir_of_async(&dir).await;
        let slot = RepoSlot {
            id: id.clone(),
            name: name.clone(),
            remote: None,
            path: dir.clone(),
            checkout_dir,
            local: None,
            checkout: CheckoutSlot::new(CheckoutState::Importing),
        };
        self.spawn_import(&slot);
        self.catalog_state().repos.push(slot);
        let mut repo = Repo::new(&name, dir.display().to_string());
        repo.id = id;
        repo.kind = Some(kind.to_owned());
        Ok(repo)
    }

    /// Where the listed repository `listed` is fetched from: the forge's
    /// URL for a clone from there, and for a local repository whose
    /// pushes go there.
    pub(super) fn remote_of(&self, listed: &Listed) -> Option<String> {
        let forge = self.forge()?;
        let pushed =
            listed.local.as_ref().and_then(|local| match &local.push {
                PushTo::Forge(full_name) => Some(full_name),
                PushTo::Nowhere => None,
            });
        listed
            .forge
            .as_ref()
            .or(pushed)
            .map(|full_name| forge.clone_url(full_name))
    }

    /// Whether the listed repository `name` is a local one, worked in
    /// the person's folder (ADR 0043), and where its pushes go.
    pub(super) fn local_push_of(&self, name: &str) -> Option<PushTo> {
        self.catalog_state()
            .list
            .repos
            .iter()
            .find(|listed| listed.name == name)
            .and_then(|listed| listed.local.as_ref())
            .map(|local| local.push.clone())
    }

    /// Why `repo` cannot be pushed, fetched or opened pull requests on
    /// from the forge, when it is a local repository: one whose pushes go
    /// nowhere has no remote; one whose pushes go to the forge waits for
    /// pushing and fetching without touching the person's `origin`
    /// (ADR 0043), which clones' paths would rewrite.
    pub(super) fn local_has_no_remote(
        &self,
        repo: &str,
    ) -> Option<anyhow::Error> {
        Some(match self.local_push_of(repo)? {
            PushTo::Nowhere => anyhow::anyhow!(
                "{repo} has no remote: its pushes go nowhere, so there is \
                 nothing to push to, fetch from or open a pull request on"
            ),
            PushTo::Forge(full_name) => anyhow::anyhow!(
                "{repo} is a local repository: heiko does not push it to \
                 {full_name}, fetch it or open pull requests from it yet"
            ),
        })
    }

    /// The full name (`owner/name`) a repository was cloned from, if it
    /// came from the forge.
    pub(super) fn forge_of(&self, name: &str) -> Option<String> {
        self.catalog_state()
            .list
            .repos
            .iter()
            .find(|listed| listed.name == name)
            .and_then(|listed| listed.forge.clone())
    }

    /// Stops listing a project. Its repositories' checkouts and its runs
    /// stay, and History still names it.
    pub async fn hide_project(&self, id: &ProjectId) -> anyhow::Result<()> {
        self.catalog_state().list.hide_project(id, true);
        self.save_list().await
    }

    /// Gives the project another name. Its id, and with it every
    /// plugin's store and settings for it, stays.
    pub async fn rename_project(
        &self,
        id: &ProjectId,
        name: &str,
    ) -> anyhow::Result<()> {
        let renamed = self.catalog_state().list.rename_project(id, name);
        anyhow::ensure!(renamed.is_some(), "No project to name {name}");
        self.save_list().await
    }

    /// Creates a new project with 0 repositories under `name` (ADR 0076).
    pub async fn create_project(
        &self,
        name: &str,
    ) -> anyhow::Result<ProjectId> {
        self.create_project_for_request(name, None).await
    }

    pub(super) async fn create_project_for_request(
        &self,
        name: &str,
        request: Option<uuid::Uuid>,
    ) -> anyhow::Result<ProjectId> {
        let name = name.to_owned();
        self.edit_project_list(move |next| {
            // The UUID is also the persisted project ID, so retransmission
            // returns the same project after a restart or rename.
            if let Some(request) = request {
                let id = ProjectId(request.to_string());
                if next.project(&id).is_some() {
                    return Ok(id);
                }
                next.create_project_at(id, &name)
            } else {
                next.create_project(&name)
            }
            .ok_or_else(|| anyhow::anyhow!("Project name is empty"))
        })
        .await
    }

    async fn edit_project_list<T: Send + 'static>(
        &self,
        edit: impl FnOnce(&mut ProjectList) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let catalog = Arc::clone(&self.catalog_state);
        let saving = self.list_saving.clone();
        let path = self.config.project_list.clone();
        tokio::task::spawn_blocking(move || {
            // Validate and persist under the same locks. A failed write
            // leaves the catalog in the state other clients last saw.
            let _turn = saving.0.blocking_lock();
            let mut catalog = catalog.lock().expect("not poisoned");
            let mut next = catalog.list.clone();
            let result = edit(&mut next)?;
            if next != catalog.list {
                let data = serde_json::to_vec_pretty(&next)?;
                heiko_ai::files::write_private(&path, &data)?;
                catalog.list = next;
            }
            Ok(result)
        })
        .await?
    }

    /// Ensures one listed project exists for [`AddTo::New`] ahead of
    /// parallel repository clones so every repository in the batch joins
    /// that single project and it appears immediately in the catalog.
    pub async fn ensure_new_project(
        &self,
        name: &str,
    ) -> anyhow::Result<ProjectId> {
        let id = self
            .catalog_state()
            .list
            .ensure_new_project(name)
            .ok_or_else(|| anyhow::anyhow!("Project name is empty"))?;
        self.save_list().await?;
        Ok(id)
    }

    /// Removes the repository `name` from its project. Its checkout and
    /// runs stay, and the project remains listed even with 0 repositories.
    pub async fn remove_repo(&self, name: &str) -> anyhow::Result<()> {
        self.remove_repo_with_scope(name, None).await
    }

    pub(super) async fn remove_repo_with_scope(
        &self,
        name: &str,
        scope: Option<&heiko_ui_state::workspace::RepoOperation>,
    ) -> anyhow::Result<()> {
        let old_project = {
            let name = name.to_owned();
            let scope = scope.cloned();
            self.edit_project_list(move |list| {
                if let Some(scope) = scope.as_ref() {
                    anyhow::ensure!(
                        list.admits_repo_operation(&name, scope),
                        "Repository has changed"
                    );
                }
                let old = list
                    .project_of_named(&name)
                    .map(|project| project.id.clone());
                anyhow::ensure!(
                    list.remove_repo(&name),
                    "No repository {name} to remove"
                );
                Ok(old)
            })
            .await?
        };
        if let Some(proj) = old_project {
            self.forget_repo_from_project_megamerge(&proj, name).await;
            self.notify_project_megamerge(&proj);
        }
        Ok(())
    }

    /// Moves the repository `name` into the project `to`. The project it
    /// leaves goes when that was its last repository, and is no longer
    /// listed when only removed ones are left in it.
    pub async fn move_repo(
        &self,
        name: &str,
        to: &ProjectId,
    ) -> anyhow::Result<()> {
        self.move_repo_with_scope(name, to, None).await
    }

    pub(super) async fn move_repo_with_scope(
        &self,
        name: &str,
        to: &ProjectId,
        scope: Option<&heiko_ui_state::workspace::RepoOperation>,
    ) -> anyhow::Result<()> {
        let old_project = {
            let name = name.to_owned();
            let to = to.clone();
            let scope = scope.cloned();
            self.edit_project_list(move |list| {
                if let Some(scope) = scope.as_ref() {
                    anyhow::ensure!(
                        list.admits_repo_operation(&name, scope)
                            && list.admits_repo_destination(&to),
                        "Repository or destination has changed"
                    );
                }
                let old = list
                    .project_of_named(&name)
                    .map(|project| project.id.clone());
                anyhow::ensure!(
                    list.move_repo(&name, &to),
                    "{name} cannot move there"
                );
                Ok(old)
            })
            .await?
        };
        if let Some(old) = old_project
            && &old != to
        {
            self.forget_repo_from_project_megamerge(&old, name).await;
            self.notify_project_megamerge(&old);
        }
        self.notify_project_megamerge(to);
        Ok(())
    }

    /// Remembers which projects the sidebar shows open.
    pub async fn set_open_projects(
        &self,
        open: Vec<ProjectId>,
    ) -> anyhow::Result<()> {
        self.catalog_state().list.open = open;
        self.save_list().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted_unique_repo_ids_sorts_and_deduplicates() {
        let ids = vec![
            RepoId("repo-c".into()),
            RepoId("repo-a".into()),
            RepoId("repo-b".into()),
            RepoId("repo-a".into()),
            RepoId("repo-c".into()),
        ];
        assert_eq!(
            sorted_unique_repo_ids(&ids),
            vec![
                RepoId("repo-a".into()),
                RepoId("repo-b".into()),
                RepoId("repo-c".into()),
            ]
        );
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn lock_lifecycle_owned_serializes_with_lock_lifecycle() {
        let state = Arc::new(RepoState::default());
        let owned = state.lock_lifecycle_owned().await;

        let waiter_state = Arc::clone(&state);
        let (entered_tx, mut entered_rx) = tokio::sync::oneshot::channel();
        let waiter = tokio::spawn(async move {
            let _permit = waiter_state.lock_lifecycle().await;
            let _ = entered_tx.send(());
        });

        tokio::task::yield_now().await;
        assert!(entered_rx.try_recv().is_err());

        drop(owned);
        entered_rx.await.expect("waiter acquired lifecycle lock");
        waiter.await.unwrap();
    }
}

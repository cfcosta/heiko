//! The host's repositories: importing and opening their checkouts, their
//! main chats, and tagging each run with how it started.

use super::*;

/// The first accepted input binds a new session. Later inputs can only
/// record their plan, including a model change on resume.
pub(super) struct RunTag {
    pub(super) origin: SessionOrigin,
    pub(super) plan: SessionPlan,
    pub(super) issue: Option<IssueId>,
    pub(super) tracking: super::issues::Tracking,
}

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
        use heiko_ui_plugin::HostEntry;
        if plan.records().is_empty() {
            plan.record_with_input(serde_json::to_value(HostEntry::Session(
                self.origin.clone(),
            ))?);
            if let Some(issue) = &self.issue {
                plan.record_with_input(serde_json::to_value(
                    HostEntry::Assigned {
                        issue: issue.clone(),
                    },
                )?);
            }
        }
        plan.record_with_input(serde_json::to_value(HostEntry::Activated(
            self.plan.clone(),
        ))?);
        Ok(Box::new(self.tracking.clone()))
    }
}

/// The origin and current plan of a persisted session.
pub(super) async fn stored_start(
    store: &Store,
    run: &str,
) -> Option<HostRecord> {
    HostRecord::load(store, run).await.ok()
}

type Checkout = Arc<tokio::sync::OnceCell<Arc<dyn Repository>>>;

/// A saved listing outlives its in-memory checkout. A failed open may be
/// retried. Concurrent opens of one checkout share the same repository.
#[derive(Default, Clone)]
pub(super) struct CatalogState {
    pub(super) checkouts: std::collections::BTreeMap<RepoId, Checkout>,
    pub(super) list: Repositories,
    imports: std::collections::BTreeMap<PathBuf, Arc<tokio::sync::Mutex<()>>>,
    pub(super) maintenance: std::collections::BTreeMap<
        RepoId,
        heiko_ui_state::workspace::RepoAction,
    >,
}

impl CatalogState {
    pub(super) fn new(list: Repositories) -> Self {
        Self {
            list,
            ..Self::default()
        }
    }

    // Keep the gate while any caller holds it or is waiting for it. An
    // idle gate can be discarded on the next acquisition, even after a
    // cancelled or failed import. Other paths never wait for this one.
    fn importing(&mut self, path: &Path) -> Arc<tokio::sync::Mutex<()>> {
        self.imports.retain(|_, gate| Arc::strong_count(gate) > 1);
        self.imports.entry(path.to_owned()).or_default().clone()
    }

    fn ready(&mut self, id: RepoId, repo: Arc<dyn Repository>) {
        self.checkouts
            .insert(id, Arc::new(tokio::sync::OnceCell::new_with(Some(repo))));
    }
}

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

impl Host {
    pub(super) async fn repository(
        &self,
        listed: &Listed,
    ) -> anyhow::Result<Arc<dyn Repository>> {
        let cell = self
            .catalog_state()
            .checkouts
            .entry(listed.id.clone())
            .or_default()
            .clone();
        let repository = cell
            .get_or_try_init(|| async {
                let vcs = self.vcs().ok_or_else(no_vcs)?;
                let how = match &listed.source {
                    RepoSource::Local { .. } => Open::Local {
                        storage: self.config.local_storage(),
                        id: listed.id.0.parse()?,
                    },
                    RepoSource::Plugins => {
                        let plugin = self
                            .config
                            .managed_repo(&listed.path)
                            .ok_or_else(|| {
                                anyhow::anyhow!(
                                    "The plugin source is unavailable"
                                )
                            })?;
                        Open::OrInit((plugin.first_files)())
                    }
                    RepoSource::Existing | RepoSource::Clone { .. } => {
                        Open::Existing
                    }
                };
                vcs.open(&listed.path, how).await
            })
            .await?;
        Ok(repository.clone())
    }

    /// Supply an already open checkout for a host built elsewhere. A
    /// saved name continues to identify its original checkout on restart.
    pub fn with_repository(
        self,
        name: &str,
        repository: Arc<dyn Repository>,
    ) -> anyhow::Result<Self> {
        let path = repository.root().to_owned();
        let name = name.to_owned();
        self.setting_up(self.edit_catalog(move |catalog| {
            let id = catalog.list.named(name, path, RepoSource::Existing)?;
            catalog.ready(id, repository);
            Ok(())
        }))?;
        Ok(self)
    }

    /// Check the recorded owner on every reopen, including idle sessions.
    pub(super) async fn conversation_for(
        &self,
        agent: heiko_ui_plugin::agents::AgentId,
        run: Option<&str>,
    ) -> anyhow::Result<(RunId, Option<RunView>)> {
        self.identity(agent)?;
        let owner = heiko_ui_plugin::SessionOwner::Agent(agent);
        if let Some(run) = run.map(|run| RunId(run.into()))
            && self.wakeable(&run).await?
        {
            let record = stored_start(&self.store, &run.0).await;
            anyhow::ensure!(
                record.is_some_and(|record| record.origin.owner == owner
                    && record.origin.checkout.is_none()),
                "{run} is not an inbox conversation of {agent}"
            );
            return Ok((run, None));
        }
        let view = self
            .new_conversation_with_record(SessionOrigin {
                owner,
                checkout: None,
            })
            .await?;
        Ok((view.id.clone(), Some(view)))
    }

    /// Start an empty personal conversation on an explicitly selected checkout.
    pub async fn new_conversation(
        &self,
        repo: &str,
    ) -> anyhow::Result<RunView> {
        let checkout = self
            .listed(repo)
            .filter(|slot| !slot.hidden)
            .ok_or_else(|| anyhow::anyhow!("No repository {repo}"))?;
        self.new_conversation_with_record(SessionOrigin {
            owner: heiko_ui_plugin::SessionOwner::Personal,
            checkout: Some(checkout.id),
        })
        .await
    }

    pub(super) async fn new_conversation_with_record(
        &self,
        record: SessionOrigin,
    ) -> anyhow::Result<RunView> {
        let id = uuid::Uuid::now_v7().to_string();
        let model = self.default_model();
        self.store
            .create_run(&heiko_store::NewRun {
                id: &id,
                agent: "coder",
                model: &model,
            })
            .await?;
        // Tagged with its repository, as a run's first turn would.
        let tag = Entry::Plugin {
            plugin: HOST_RECORD.to_owned(),
            body: serde_json::to_string(&heiko_ui_plugin::HostEntry::Session(
                record,
            ))?,
        };
        self.store
            .append_turn(&id, &[tag], TurnUsage::default())
            .await?;
        self.store
            .finish_run(
                &id,
                &model,
                &Completion::Done {
                    text: String::new(),
                },
            )
            .await?;
        let record = self
            .store
            .run(&id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No run {id}"))?;
        let mut view = super::history::stored_view(&self.store, &record)
            .await?
            .ok_or_else(|| {
                anyhow::anyhow!("Missing session record for {id}")
            })?;
        self.fill_context_window(&mut view, &self.models());
        Ok(view)
    }

    /// The repository `run` works in: as this session started it, or as
    /// the store recorded it.
    pub(super) async fn checkout_for(
        &self,
        run: &RunId,
    ) -> anyhow::Result<Listed> {
        let id = match self.session_of(run).checkout {
            Some(id) => id,
            None => stored_start(&self.store, &run.0)
                .await
                .and_then(|start| start.origin.checkout)
                .ok_or_else(|| anyhow::anyhow!("{run} has no checkout"))?,
        };
        self.checkout_by_id(&id)
    }

    /// A new change needs a live listing. An existing change can reopen its
    /// own checkout after removal, even across a host restart.
    pub(super) fn acquire(&self, id: &RepoId) -> anyhow::Result<Listed> {
        let cat = self.catalog_state();
        cat.list
            .repo_by_id(id)
            .filter(|repo| !repo.hidden)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("No available repository {}", id.0))
    }

    pub(super) fn checkout_by_id(&self, id: &RepoId) -> anyhow::Result<Listed> {
        self.catalog_state()
            .list
            .repo_by_id(id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("No listed repository {}", id.0))
    }

    /// The repositories the forge's sign-in reaches, for setup to pick
    /// from: the most recently pushed first.
    pub async fn forge_repos(
        &self,
    ) -> anyhow::Result<Vec<heiko_ui_plugin::forge::ForgeRepo>> {
        let forge = self.forge().ok_or_else(no_forge)?;
        forge.repos().await
    }

    /// Clone `full_name` into the catalog, or reuse its local checkout.
    pub async fn clone_from_forge(
        &self,
        full_name: &str,
    ) -> anyhow::Result<Repo> {
        self.acquire_clone(full_name.parse().map_err(anyhow::Error::msg)?)
            .await
    }

    pub(super) async fn acquire_clone(
        &self,
        full_name: heiko_ui_plugin::forge::RepositoryName,
    ) -> anyhow::Result<Repo> {
        let forge = self.forge().ok_or_else(no_forge)?;
        let dir = self.config.forge_dir(&forge.id()?).join(full_name.as_str());
        let gate = self.catalog_state().importing(&dir);
        let _turn = gate.lock().await;
        let remote = forge.remote(&full_name).await?;
        let vcs = self.vcs().ok_or_else(no_vcs)?;
        if !vcs.is_checkout(&dir) {
            vcs.clone_repository(remote, &dir).await?;
        }
        let dir = tokio::fs::canonicalize(dir).await?;
        self.edit_catalog(move |catalog| {
            catalog
                .list
                .register(&dir, RepoSource::Clone { remote: full_name })
        })
        .await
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
        let vcs = self.vcs().ok_or_else(no_vcs).map_err(NotAdded::Failed)?;
        let found = vcs.inspect(folder).await.map_err(NotAdded::Refused)?;
        let gate = self.catalog_state().importing(&found.root);
        let _turn = gate.lock().await;

        let existing = self
            .catalog_state()
            .list
            .entries()
            .iter()
            .find(|repo| repo.path == found.root)
            .cloned();
        if let Some(existing) = existing {
            if existing.source.local().is_none() || !existing.hidden {
                return Err(NotAdded::Listed {
                    folder: found.root,
                    name: existing.name,
                });
            }
            let added = self
                .edit_catalog(move |catalog| {
                    catalog.list.register(&found.root, existing.source)
                })
                .await
                .map_err(NotAdded::Failed)?;
            self.catalog_changed();
            return Ok(added);
        }
        let push = self.push_to(&found).await;
        let folder = found.root;
        let (id, repository) = vcs
            .setup_local(
                &folder,
                self.config.local_storage(),
                Box::new(progress),
            )
            .await
            .map_err(NotAdded::Failed)?;
        let id = RepoId(id.to_string());
        let added = self
            .edit_catalog(move |catalog| {
                let entry = catalog.list.add(
                    id.clone(),
                    folder,
                    RepoSource::Local { push },
                )?;
                catalog.ready(id, repository);
                Ok(entry)
            })
            .await
            .map_err(NotAdded::Failed)?;
        self.catalog_changed();
        Ok(added)
    }

    /// The repository listed as `name`, as the list keeps it.
    pub(super) fn listed(&self, name: &str) -> Option<Listed> {
        self.catalog_state().list.repo(name).cloned()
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
        let slot = self
            .catalog_state()
            .list
            .repo(name)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("No repository {name}"))?;
        self.update_listed(&slot).await
    }

    pub(super) async fn update_listed(
        &self,
        slot: &Listed,
    ) -> anyhow::Result<Updated> {
        let name = &slot.name;
        if let Some(error) = self.local_has_no_remote(name) {
            return Err(error);
        }
        let forge = self.forge().ok_or_else(no_forge)?;
        let full_name = slot.source.forge().ok_or_else(|| {
            anyhow::anyhow!("{name} was not cloned from {}", forge.name())
        })?;
        // Signed in, fetch with the forge's token (even if the account display
        // name has not been cached yet); signed out, fetch anonymously so
        // public repositories still update.
        let remote = match forge.remote(full_name).await {
            Ok(remote) => remote,
            Err(_) => Remote {
                url: forge.clone_url(full_name),
                token: None,
            },
        };
        self.repository(slot).await?.update(remote).await
    }

    /// Register each plugin's managed repository once at startup.
    pub(super) async fn list_managed_repos(&self) -> anyhow::Result<()> {
        let managed: Vec<_> = crate::hosted::managed_repos()
            .map(|repo| (repo.name.to_owned(), self.config.managed_dir(repo)))
            .collect();
        self.edit_catalog(move |catalog| {
            for (name, path) in managed {
                catalog.list.named(name, path, RepoSource::Plugins)?;
            }
            Ok(())
        })
        .await
    }

    /// Whether the listed repository `name` is a local one, worked in
    /// the person's folder (ADR 0043), and where its pushes go.
    pub(super) fn local_push_of(&self, name: &str) -> Option<PushTo> {
        self.catalog_state()
            .list
            .repo(name)
            .and_then(|listed| listed.source.local())
            .cloned()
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
            .repo(name)
            .and_then(|listed| listed.source.forge().map(ToString::to_string))
    }

    async fn edit_catalog<T: Send + 'static>(
        &self,
        edit: impl FnOnce(&mut CatalogState) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let catalog = Arc::clone(&self.catalog_state);
        let path = self.config.repository_list.clone();
        tokio::task::spawn_blocking(move || {
            // Persist the edit before publishing it. A failed write
            // leaves the catalog in the state other clients last saw.
            let mut catalog = catalog.lock().expect("not poisoned");
            let mut next = catalog.clone();
            let result = edit(&mut next)?;
            if next.list != catalog.list {
                let data = serde_json::to_vec_pretty(&next.list)?;
                heiko_ai::files::write_private(&path, &data)?;
            }
            *catalog = next;
            Ok(result)
        })
        .await?
    }

    /// Hide the checkout from new sessions and keep it available to existing changes.
    pub async fn remove_repo(&self, name: &str) -> anyhow::Result<()> {
        let id = self
            .catalog_state()
            .list
            .repo(name)
            .map(|slot| slot.id.clone())
            .ok_or_else(|| anyhow::anyhow!("No repository {name}"))?;
        self.remove_listed(id).await
    }

    pub(super) async fn remove_listed(&self, id: RepoId) -> anyhow::Result<()> {
        self.edit_catalog(move |catalog| catalog.list.hide(&id))
            .await
    }
}

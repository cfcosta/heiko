//! The host's half of the plugins with their UI (ADR 0017): each one's
//! state on this host, the context it gets, and what it is asked.

use std::collections::BTreeMap;

use heiko_ui_plugin::{
    ConfigDir,
    ErasedPlugin,
    PluginValue,
    Push,
    RepoCtx,
    RunCtx,
    SavedSettings,
    Services,
    UnscopedHostCx,
    services::names,
};
use serde_json::Value;

use super::*;
use crate::hosted;
pub(super) use crate::hosted::Hosted;

impl Host {
    /// Makes each plugin's host state, takes the slots' fillers from
    /// them with the person's picks as saved, then asks each to start again the jobs a restart cut off
    /// (`HostHalf::resume`): once, as the host starts.
    pub(super) fn host_plugins(&mut self) {
        let cx = self.host_cx();
        self.hosted = self.setting_up(hosted::host_all(&cx));
        let mut fills = hosted::fills(&self.hosted);
        fills.picks_from(&self.ui_state());
        *self.slots.lock().expect("not poisoned") = fills;
        let cx = self.host_cx();
        self.setting_up(hosted::resume(&self.hosted, &cx));
    }

    /// The jobs the host keeps for plugins (ADR 0044), reading the
    /// repositories as they are listed at each call.
    pub(super) fn plugin_jobs(
        runtime: &Runtime,
        config: &HostConfig,
        catalog_state: &Arc<Mutex<repos::CatalogState>>,
        pushes: &mpsc::UnboundedSender<Push>,
    ) -> heiko_ui_plugin::Jobs {
        let (catalog_state, config) = (catalog_state.clone(), config.clone());
        let pushes = pushes.clone();
        heiko_ui_plugin::Jobs::new(
            runtime.handle().clone(),
            config.shared_dir(),
            heiko_ui_plugin::LiveRepos::new(move || {
                let cat = catalog_state.lock().expect("not poisoned");
                cat.repos
                    .iter()
                    .map(|slot| {
                        let project = cat
                            .list
                            .project_of(&slot.id)
                            .map(|project| project.id.clone())
                            .unwrap_or_default();
                        repo_ctx_of(&config, slot, project)
                    })
                    .collect()
            }),
            Arc::new(move |push| {
                let _ = pushes.send(push);
            }),
        )
    }

    /// The person's model as plugins' host halves ask it outside any run
    /// (ADR 0044): the plan's client while an account is signed in.
    ///
    /// It holds the slots weakly: what fills them, such as heiko-titles'
    /// titler, keeps a [`HostCx`] with this model, and a strong hold
    /// would keep the slots, the store and its connections' threads
    /// alive past the host.
    fn plugin_model(&self) -> heiko_ui_plugin::Model {
        let (slots, over) =
            (Arc::downgrade(&self.slots), self.provider_override.clone());
        let (models_slots, models_over) = (slots.clone(), over.clone());
        let policy_settings = self.settings.clone();
        heiko_ui_plugin::Model::new(
            move || {
                if let Some(provider) = over.get().cloned() {
                    return provider.llm();
                }
                let slots = slots.upgrade()?;
                let any_signed_in = slots
                    .lock()
                    .expect("not poisoned")
                    .all(&heiko_ui_plugin::provider::PROVIDER)
                    .into_iter()
                    .any(|(_, provider)| provider.llm().is_some());
                any_signed_in.then(|| {
                    Arc::new(heiko_ui_plugin::provider::ProviderLlm::new(slots))
                        as Arc<dyn heiko_ai::llm::Llm>
                })
            },
            self.store.clone(),
        )
        .with_models(move || {
            if let Some(provider) = models_over.get().cloned() {
                if provider.llm().is_none() {
                    return Vec::new();
                }
                return provider.models();
            }
            let Some(slots) = models_slots.upgrade() else {
                return Vec::new();
            };
            let providers = slots
                .lock()
                .expect("not poisoned")
                .all(&heiko_ui_plugin::provider::PROVIDER);
            let mut out = Vec::new();
            for (id, provider) in providers {
                if provider.llm().is_none() {
                    continue;
                }
                let label = provider.label().unwrap_or_default();
                for mut option in provider.models() {
                    if option.provider.is_empty() {
                        option.provider = id.clone();
                    }
                    if option.provider_label.is_empty() {
                        option.provider_label = label.clone();
                    }
                    out.push(option);
                }
            }
            out
        })
        .with_policy(move |plugin| {
            policy_settings
                .lock()
                .expect("not poisoned")
                .resolve_plugin_model(plugin)
        })
    }

    /// What every plugin reaches of this host now.
    pub fn host_cx(&self) -> UnscopedHostCx {
        let (settings, path, saving) = (
            self.settings.clone(),
            self.config.settings.clone(),
            self.settings_saving.clone(),
        );
        let read = settings.clone();
        let saved = SavedSettings::new(
            move |plugin, repo| {
                let settings = read.lock().expect("not poisoned");
                repo.and_then(|repo| {
                    settings.project_plugins.get(repo)?.get(plugin)
                })
                .or_else(|| settings.plugins.get(plugin))
                .cloned()
            },
            move |plugin, repo, value| {
                let plugin = plugin.to_owned();
                let repo = repo.map(str::to_owned);
                let (settings, path, saving) =
                    (settings.clone(), path.clone(), saving.clone());
                Box::pin(async move {
                    let change = |settings: &mut ModelSettings| {
                        let plugins = match &repo {
                            Some(repo) => settings
                                .project_plugins
                                .entry(repo.clone())
                                .or_default(),
                            None => &mut settings.plugins,
                        };
                        plugins.insert(plugin.clone(), value.clone());
                    };
                    let kept = settings.clone();
                    let write = change;
                    saving
                        .save(
                            || {
                                let mut next = settings
                                    .lock()
                                    .expect("not poisoned")
                                    .clone();
                                change(&mut next);
                                next
                            },
                            |next| async move {
                                write_settings(&path, &next).await?;
                                write(&mut kept.lock().expect("not poisoned"));
                                Ok(())
                            },
                        )
                        .await
                })
            },
        );
        // What the app gives (`HostConfig::services`), then the host's
        // own.
        let mut services = self
            .config
            .services
            .clone()
            .offer(names::OUTSIDE_TOOLS, self.outside_tools.clone())
            .offer(names::OUTSIDE_RESOURCES, self.outside_resources.clone())
            .offer(names::UNATTENDED, self.unattended.clone())
            .with(saved)
            .with(ConfigDir(self.config.credentials.dir.clone()))
            .with(heiko_ui_plugin::Interrupted(self.interrupted.clone()))
            .offer(names::MODEL, self.plugin_model());
        if self.background_jobs {
            services = services.with(self.plugin_jobs.clone());
        }
        if let Some(home) = &self.config.home {
            services = services.with(heiko_ui_plugin::HomeDir(home.clone()));
        }
        let conversations: Arc<dyn heiko_ui_plugin::Conversations> =
            Arc::new(super::conversations::HostConversations {
                run_table: self.run_table.clone(),
                catalog_state: self.catalog_state.clone(),
                asks: self.asks.clone(),
            });
        let app: Arc<dyn heiko_ui_plugin::app::App> = self.mirror.clone();
        services = self.provided(
            services
                .offer(names::CONVERSATIONS, conversations)
                .offer(names::APP, app),
        );
        let projects = self.project_ctxs();
        let pushes = self.pushes.clone();
        UnscopedHostCx::new(
            self.store.clone(),
            self.runtime.handle().clone(),
            services,
            self.config.shared_dir(),
            projects,
            Arc::new(move |push| {
                let _ = pushes.send(push);
            }),
        )
    }

    pub(super) fn repo_ctx(&self, slot: &RepoSlot) -> RepoCtx {
        let project = self
            .catalog_state()
            .list
            .project_of(&slot.id)
            .map(|project| project.id.clone())
            .unwrap_or_default();
        repo_ctx_of(&self.config, slot, project)
    }

    /// Every project the host lists, each with its repositories that are
    /// open here, as plugins see them: a removed project is left out,
    /// while a 0-repository project stays listed (ADR 0076).
    pub(super) fn project_ctxs(&self) -> Vec<heiko_ui_plugin::ProjectCtx> {
        let cat = self.catalog_state();
        cat.list
            .projects
            .iter()
            .filter(|project| !project.hidden)
            .map(|project| heiko_ui_plugin::ProjectCtx {
                id: project.id.clone(),
                name: project.name.clone(),
                repos: cat
                    .list
                    .repos_of(&project.id)
                    .into_iter()
                    .filter_map(|listed| {
                        cat.repos.iter().find(|slot| slot.id == listed.id)
                    })
                    .map(|slot| {
                        repo_ctx_of(&self.config, slot, project.id.clone())
                    })
                    .collect(),
            })
            .collect()
    }

    /// The project the repository in `slot` belongs to, with all its
    /// repositories, as plugins see it. A repository whose project is
    /// not listed (removed) is a project of its own for its runs.
    pub(super) fn project_ctx_of(
        &self,
        slot: &RepoSlot,
    ) -> heiko_ui_plugin::ProjectCtx {
        let repo = self.repo_ctx(slot);
        self.project_ctxs()
            .into_iter()
            .find(|project| project.id == repo.project)
            .unwrap_or_else(|| {
                let name = self
                    .catalog_state()
                    .list
                    .project(&repo.project)
                    .map_or_else(
                        || repo.name.clone(),
                        |project| project.name.clone(),
                    );
                heiko_ui_plugin::ProjectCtx {
                    id: repo.project.clone(),
                    name,
                    repos: vec![repo],
                }
            })
    }

    /// The project with the id `id`, as plugins see it.
    pub(super) fn project_ctx(
        &self,
        id: &ProjectId,
    ) -> Option<heiko_ui_plugin::ProjectCtx> {
        self.project_ctxs()
            .into_iter()
            .find(|project| &project.id == id)
    }

    /// The run on `choice`, as plugins see it:
    /// at home in `repo`, and working in `others` too.
    pub(super) fn run_ctx(
        &self,
        repo: &RepoSlot,
        choice: &ModelChoice,
        others: &[RepoSlot],
    ) -> RunCtx {
        let services = self.provided(
            Services::default().offer(names::MODEL, self.plugin_model()),
        );
        RunCtx {
            project: self.project_ctx_of(repo),
            repos: std::iter::once(repo)
                .chain(others)
                .map(|slot| self.repo_ctx(slot))
                .collect(),
            model: choice.model.clone(),
            tier: self.models().tier(&choice.model),
            effort: choice
                .effort
                .reasoning()
                .map(|effort| effort.as_str().to_owned()),
            services,
        }
    }

    /// This host's conversations, as plugins' host halves drive them
    /// (ADR 0037).
    pub fn conversations(&self) -> Arc<dyn heiko_ui_plugin::Conversations> {
        self.host_cx()
            .conversations()
            .expect("the host gives its conversations to every plugin")
    }

    /// The listed repository `name`, as plugins' host halves see it.
    pub fn repo(&self, name: &str) -> Option<RepoCtx> {
        self.slot(name).map(|slot| self.repo_ctx(&slot))
    }

    /// Where `plugin` keeps its own files on this host.
    pub fn plugin_dir(&self, plugin: &str) -> PathBuf {
        self.host_cx().plugin_dir(plugin)
    }

    /// The saved settings of `plugin`, or its defaults.
    pub(super) fn plugin_settings(
        &self,
        plugin: &dyn ErasedPlugin,
        repo: Option<&str>,
    ) -> PluginValue {
        let settings = self.settings.lock().expect("not poisoned");
        repo.and_then(|repo| {
            settings.project_plugins.get(repo)?.get(plugin.name())
        })
        .or_else(|| settings.plugins.get(plugin.name()))
        .cloned()
        .map(PluginValue::from_json)
        .unwrap_or_else(|| plugin.default_settings())
    }

    /// The projects' own copies of plugins' settings, by project id,
    /// then plugin.
    pub(super) fn project_plugin_settings(
        &self,
    ) -> BTreeMap<String, BTreeMap<String, PluginValue>> {
        self.settings
            .lock()
            .expect("not poisoned")
            .project_plugins
            .iter()
            .map(|(repo, plugins)| {
                let plugins = plugins
                    .iter()
                    .map(|(plugin, value)| {
                        (plugin.clone(), PluginValue::from_json(value.clone()))
                    })
                    .collect();
                (repo.clone(), plugins)
            })
            .collect()
    }

    /// What commands in `repo` start through: every plugin's launcher,
    /// joined in the registry's order; none when no plugin gives one.
    /// An agent's repository takes heiko-agents' alone, its sandbox (ADR
    /// 0037): nothing of another plugin's (direnv's `.envrc`) runs
    /// outside it, and none means its runs have no `bash`.
    pub(super) async fn launcher_of(
        &self,
        repo: &RepoSlot,
    ) -> Option<Arc<dyn heiko_agent::launch::Launcher>> {
        let ctx = self.repo_ctx(repo);
        // A kept-in kind's runs start only through its own plugin's.
        let only = self
            .config
            .kind_of(&repo.path)
            .filter(|(_, kind)| kind.sandboxed)
            .map(|(plugin, _)| plugin);
        let mut launchers: Vec<Arc<dyn heiko_agent::launch::Launcher>> =
            Vec::new();
        for hosted in &self.hosted {
            if only.is_some_and(|plugin| hosted.plugin.name() != plugin) {
                continue;
            }
            let settings = self
                .plugin_settings(hosted.plugin.as_ref(), Some(&ctx.project.0));
            launchers.extend(
                hosted.plugin.launcher(&hosted.state, &ctx, &settings).await,
            );
        }
        match launchers.len() {
            0 => None,
            1 => launchers.pop(),
            _ => Some(Arc::new(heiko_agent::launch::Launchers(launchers))),
        }
    }

    /// A session's plugins and settings, including any checkout launcher.
    pub(super) async fn registered(
        &self,
        target: &entering::Target,
    ) -> Registered {
        let (project, without, repos, launcher) = match target {
            entering::Target::Directory(project) => {
                (project.clone(), &[][..], Vec::new(), None)
            }
            entering::Target::Checkout { repo, others } => (
                self.project_ctx_of(repo),
                self.config
                    .kind_of(&repo.path)
                    .map_or(&[][..], |(_, kind)| kind.without),
                std::iter::once(repo)
                    .chain(others)
                    .map(|slot| self.repo_ctx(slot))
                    .collect(),
                self.launcher_of(repo).await,
            ),
        };
        let hosted: Vec<(Hosted, PluginValue)> = {
            let settings = self.settings.lock().expect("not poisoned");
            let project_plugins = settings.project_plugins.get(&project.id.0);
            self.hosted
                .iter()
                .filter(|hosted| !without.contains(&hosted.plugin.name()))
                .map(|hosted| {
                    let name = hosted.plugin.name();
                    let value = project_plugins
                        .and_then(|map| map.get(name))
                        .or_else(|| settings.plugins.get(name))
                        .cloned()
                        .map(PluginValue::from_json)
                        .unwrap_or_else(|| hosted.plugin.default_settings());
                    (hosted.clone(), value)
                })
                .collect()
        };
        Registered {
            hosted,
            project,
            repos,
            models: self.models(),
            // A plugin that runs others leaves out those the kind names.
            provided: self
                .provided(
                    Services::default()
                        .offer(names::MODEL, self.plugin_model()),
                )
                .with(heiko_ui_plugin::LeftOut(without)),
            launcher,
        }
    }

    pub(super) async fn repo_launcher(
        &self,
        repo: &RepoSlot,
        launcher: Arc<dyn heiko_agent::launch::Launcher>,
    ) -> Option<heiko_ui_plugin::RepoLauncher> {
        let repository = repo.checkout.ready()?;
        let main = repository.main_workspace().to_owned();
        if repo.local.is_none()
            && let Err(error) = repository.catch_up(&main).await
        {
            eprintln!(
                "heiko-ui: cannot bring {}'s default workspace to trunk: {error:#}",
                repo.name
            );
        }
        Some(heiko_ui_plugin::RepoLauncher {
            launcher,
            dir: repository.workspace_dir(&main),
        })
    }

    /// Tells every plugin that the workspace at `dir` of `run`'s
    /// repository closed (`HostHalf::workspace_closed`): what it kept
    /// there, such as the commands left running, ends.
    pub(super) async fn workspace_closed(&self, run: &RunId, dir: &Path) {
        let Ok(slot) = self.slot_of_run(run).await else {
            return;
        };
        let repo = self.repo_ctx(&slot);
        for hosted in &self.hosted {
            hosted
                .plugin
                .workspace_closed(&hosted.state, &repo, dir)
                .await;
        }
    }

    /// What plugins say as `run` starts or goes on, by plugin, to fold
    /// into its view.
    pub(super) async fn starting(&self, run: &RunCtx) -> Vec<(String, Value)> {
        let mut said = Vec::new();
        for hosted in &self.hosted {
            let settings = self.plugin_settings(
                hosted.plugin.as_ref(),
                Some(&run.project.id.0),
            );
            said.extend(
                hosted
                    .plugin
                    .starting(&hosted.state, run, &settings)
                    .await
                    .into_iter()
                    .map(|body| (hosted.plugin.name().to_owned(), body)),
            );
        }
        said
    }

    /// Each plugin's catalog entry, its data, and its settings.
    pub(super) async fn registered_catalog(&self) -> hosted::Catalogued {
        hosted::catalog(&self.hosted, &self.host_cx(), |plugin| {
            self.plugin_settings(plugin, None)
        })
        .await
    }

    /// Each plugin's data for `project`.
    pub(super) async fn registered_project_data(
        &self,
        project: &heiko_ui_plugin::ProjectCtx,
    ) -> BTreeMap<String, PluginValue> {
        hosted::project_data(&self.hosted, project, &self.host_cx()).await
    }

    /// The model and effort the person's messages in the repository in
    /// `slot` go to unless they pick others, when a plugin sets them.
    pub(super) async fn conversation_model(
        &self,
        slot: &RepoSlot,
    ) -> Option<ModelChoice> {
        hosted::conversation_model(&self.hosted, &self.repo_ctx(slot))
            .await
            .map(|pick| {
                self.models().fit(ModelChoice::new(
                    pick.model,
                    Effort::parse(&pick.effort).unwrap_or(Effort::Medium),
                ))
            })
    }

    /// Tells every plugin that first-run setup ended with `repos` picked.
    pub async fn setup_finished(
        &self,
        repos: &[heiko_ui_plugin::points::SetupRepo],
    ) {
        hosted::setup_finished(&self.hosted, repos, &self.host_cx()).await
    }

    /// Carries out what `plugin`'s UI asked; its answer, if any, goes
    /// back to the UI.
    pub async fn plugin_act(
        &self,
        plugin: &str,
        action: Value,
    ) -> anyhow::Result<Option<Value>> {
        hosted::act(&self.hosted, plugin, action, &self.host_cx()).await
    }

    /// Starts with `value` as `plugin`'s settings everywhere, unsaved:
    /// for a host that must not take a plugin's defaults, as in tests
    /// whose scripted model answers only the requests they script.
    pub fn with_plugin_settings(self, plugin: &str, value: Value) -> Self {
        self.settings
            .lock()
            .expect("not poisoned")
            .plugins
            .insert(plugin.to_owned(), value);
        self
    }

    /// Saves `plugin`'s settings with the model settings; runs started
    /// from now on take them.
    pub async fn save_plugin_settings(
        &self,
        plugin: &str,
        repo: Option<String>,
        value: Option<Value>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            plugin != heiko_ui_plugin::title::LUAU_TITLE_POLICY,
            "Use the Plugins directory to select an approved title policy"
        );
        let plugin = plugin.to_owned();
        self.change_settings(move |settings| match (repo, value) {
            (None, Some(value)) => {
                settings.plugins.insert(plugin, value);
            }
            (Some(repo), Some(value)) => {
                settings
                    .project_plugins
                    .entry(repo)
                    .or_default()
                    .insert(plugin, value);
            }
            (Some(repo), None) => {
                if let Some(plugins) = settings.project_plugins.get_mut(&repo) {
                    plugins.remove(&plugin);
                    if plugins.is_empty() {
                        settings.project_plugins.remove(&repo);
                    }
                }
            }
            (None, None) => {}
        })
        .await
    }

    /// Stores `body` as `plugin`'s record with `run`: a change the
    /// interface made and folded already.
    pub async fn store_plugin_record(
        &self,
        run: &RunId,
        plugin: &str,
        body: &Value,
    ) -> anyhow::Result<()> {
        let entry = Entry::Plugin {
            plugin: plugin.to_owned(),
            body: body.to_string(),
        };
        self.store
            .append_turn(&run.0, &[entry], heiko_store::TurnUsage::default())
            .await?;
        if let Some(hosted) =
            self.hosted.iter().find(|h| h.plugin.name() == plugin)
        {
            hosted.plugin.record_stored(&hosted.state, run, body).await;
        }
        Ok(())
    }

    /// What plugins say as `run` goes on, on `choice`.
    pub async fn starting_of(
        &self,
        run: &RunId,
        choice: &ModelChoice,
    ) -> Vec<(String, Value)> {
        let Ok(slot) = self.slot_of_run(run).await else {
            return Vec::new();
        };
        let others = self.others_of(run, &slot).await;
        self.starting(&self.run_ctx(&slot, choice, &others)).await
    }
}

/// The active plugin set is the same during preparation, tool
/// registration and the first projection of a session.
pub(super) struct Registered {
    hosted: Vec<(Hosted, PluginValue)>,
    project: heiko_ui_plugin::ProjectCtx,
    repos: Vec<RepoCtx>,
    models: heiko_ui_state::models::Models,
    provided: Services,
    pub(super) launcher: Option<Arc<dyn heiko_agent::launch::Launcher>>,
}

impl Registered {
    pub(super) fn run(
        &self,
        choice: &ModelChoice,
        services: Services,
    ) -> RunCtx {
        RunCtx {
            project: self.project.clone(),
            repos: self.repos.clone(),
            model: choice.model.clone(),
            tier: self.models.tier(&choice.model),
            effort: choice
                .effort
                .reasoning()
                .map(|effort| effort.as_str().to_owned()),
            services: services.and(&self.provided),
        }
    }

    pub(super) fn instructions(&self) -> String {
        if self.repos.is_empty() {
            return format!(
                "You are heiko. Work in this session's private directory. {CLOSING}"
            );
        }
        std::iter::once(LEAD)
            .chain(self.hosted.iter().filter_map(|(hosted, _)| {
                hosted.plugin.checkout_instructions()
            }))
            .chain(std::iter::once(CLOSING))
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub(super) async fn with_tools(
        &self,
        mut agent: Agent,
        run: &RunCtx,
        plugins: Vec<Box<dyn Plugin>>,
    ) -> anyhow::Result<Agent> {
        for (hosted, settings) in &self.hosted {
            agent = hosted
                .plugin
                .run_tools(&hosted.state, run, settings)
                .await?
                .into_iter()
                .fold(agent, Agent::boxed_plugin);
        }
        agent = plugins.into_iter().fold(agent, Agent::boxed_plugin);
        self.agent_plugins(agent, run).await
    }

    pub(super) async fn agent_plugins(
        &self,
        agent: Agent,
        run: &RunCtx,
    ) -> anyhow::Result<Agent> {
        let mut agent = agent;
        for (hosted, settings) in self.hosted.iter() {
            agent = hosted
                .plugin
                .agent_plugins(&hosted.state, run, settings)
                .await?
                .into_iter()
                .fold(agent, Agent::boxed_plugin);
        }
        Ok(agent)
    }
}

/// What a push from a plugin's host half does to the interface.
pub(super) fn apply_push(
    host: &Arc<Host>,
    push: Push,
    out: &super::driver::OutTx,
) {
    match push {
        Push::Record { run, plugin, body } => {
            if !host.hold_unshown_record(&run, &plugin, &body) {
                super::driver::send_update(
                    out,
                    HostUpdate::PluginRecord { run, plugin, body },
                );
            }
        }
        Push::Catalog => host.catalog_changed(),
        Push::Alert { title, message } => {
            super::driver::send_alert(out, title, message);
        }
        Push::OpenUrl(url) => {
            let _ = out.send(super::driver::HostOut::OpenUrl(url));
        }
    }
}

/// The repository in `slot`, as plugins see it. A local repository
/// (ADR 0043) is the person's folder, and heiko's directory for it, which
/// holds its workspaces too, is under [`HostConfig::local_dir`].
fn repo_ctx_of(
    config: &HostConfig,
    slot: &RepoSlot,
    project: ProjectId,
) -> RepoCtx {
    if let Some(local) = &slot.local {
        let dir = config.local_dir(&slot.id);
        return RepoCtx {
            id: slot.id.clone(),
            project,
            name: slot.name.clone(),
            remote: slot.remote.clone(),
            folder: Some(local.folder.clone()),
            checkout: slot.path.clone(),
            dir: dir.clone(),
            workspaces: dir,
        };
    }
    RepoCtx {
        id: slot.id.clone(),
        project,
        name: slot.name.clone(),
        remote: slot.remote.clone(),
        folder: None,
        checkout: slot.path.clone(),
        dir: slot.checkout_dir.clone(),
        // The checkout's root once imported; until then, where it
        // will be.
        workspaces: match slot.checkout.ready() {
            Some(repository) => repository.root().to_owned(),
            None => slot.checkout_dir.clone(),
        },
    }
}

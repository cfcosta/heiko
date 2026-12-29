//! The host's half of the plugins with their UI (ADR 0017): each one's
//! state on this host, the context it gets, and what it is asked.

use heiko_ui_plugin::{
    ConfigDir,
    PluginValue,
    Push,
    RepoCtx,
    RunCtx,
    SavedSettings,
    Scope,
    Services,
    SettingsEdit,
    UnscopedHostCx,
    agents::work::{Tracker, Update},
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
        self.setting_up(async {
            hosted::resume(&self.hosted, &cx).await;
            self.restore_assignments().await;
        });
    }

    /// A first input can be durable before TurnStart reaches the tracker.
    /// Include earlier interruptions in case recovery itself was cut off.
    async fn restore_assignments(&self) {
        let Some(tracker) = self.tracker() else {
            return;
        };
        let runs = match self.store.interrupted_sessions().await {
            Ok(runs) => runs,
            Err(error) => {
                eprintln!("Cannot check interrupted assignments: {error}");
                return;
            }
        };
        for id in runs {
            if let Err(error) =
                self.restore_assignment(tracker.as_ref(), &id).await
            {
                eprintln!("Cannot restore {id}'s assignment: {error:#}");
            }
        }
    }

    async fn restore_assignment(
        &self,
        tracker: &dyn Tracker,
        id: &str,
    ) -> anyhow::Result<()> {
        let record = HostRecord::load(&self.store, id).await?;
        let Some(issue) = record.issue else {
            return Ok(());
        };
        let run = RunId(id.into());
        let owner = &record.origin.owner();
        if let Some(head) = tracker.lookup(owner, &issue).await?
            && !head.runs.contains(&run)
        {
            tracker
                .record(owner, Update::Assigned { run, issue })
                .await?;
        }
        Ok(())
    }

    /// The jobs the host keeps for plugins (ADR 0044), reading the
    /// repositories as they are listed at each call.
    pub(super) fn plugin_jobs(
        runtime: &Runtime,
        config: &HostConfig,
        pushes: &mpsc::UnboundedSender<Push>,
    ) -> heiko_ui_plugin::Jobs {
        let pushes = pushes.clone();
        heiko_ui_plugin::Jobs::new(
            runtime.handle().clone(),
            config.shared_dir(),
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
                .models
                .resolve_plugin_model(plugin)
        })
    }

    /// Apply a plugin edit only after the disk write succeeds.
    fn saved_settings(&self) -> SavedSettings {
        let read = self.settings.clone();
        let (settings, path, saving) = (
            self.settings.clone(),
            self.config.settings.clone(),
            self.settings_saving.clone(),
        );
        SavedSettings::new(
            move |plugin, scope| {
                read.lock()
                    .expect("not poisoned")
                    .plugins
                    .read(plugin, scope)
            },
            move |plugin, edit| {
                let plugin = plugin.to_owned();
                let (settings, path, saving) =
                    (settings.clone(), path.clone(), saving.clone());
                Box::pin(async move {
                    let _turn = saving.0.lock().await;
                    let mut next =
                        settings.lock().expect("not poisoned").clone();
                    let edit = edit(
                        next.plugins
                            .defaults
                            .get(&plugin)
                            .map(PluginValue::json),
                    )?;
                    next.plugins.apply(&plugin, edit.clone());
                    write_settings(&path, &next).await?;
                    // Other model choices can change during I/O. Publish only this edit.
                    settings
                        .lock()
                        .expect("not poisoned")
                        .plugins
                        .apply(&plugin, edit);
                    Ok(())
                })
            },
        )
    }

    pub fn host_cx(&self) -> UnscopedHostCx {
        let saved = self.saved_settings();
        // What the app gives (`HostConfig::services`), then the host's
        // own.
        let mut services = self
            .config
            .services
            .clone()
            .offer(names::OUTSIDE_TOOLS, self.outside_tools.clone())
            .offer(names::OUTSIDE_RESOURCES, self.outside_resources.clone())
            .with(saved)
            .with(ConfigDir(self.config.credentials.dir.clone()))
            .with(heiko_ui_plugin::Interrupted(self.interrupted.clone()))
            .offer(names::MODEL, self.plugin_model());
        if let Some(jobs) = &self.plugin_jobs {
            services = services.with(jobs.clone());
        }
        if let Some(home) = &self.config.home {
            services = services.with(heiko_ui_plugin::HomeDir(home.clone()));
        }
        let conversations: Arc<dyn heiko_ui_plugin::Conversations> =
            Arc::new(super::conversations::HostConversations {
                store: self.store.clone(),
                run_table: self.run_table.clone(),
                asks: self.asks.clone(),
            });
        let app: Arc<dyn heiko_ui_plugin::app::App> = self.mirror.clone();
        services = self.provided(
            services
                .offer(names::CONVERSATIONS, conversations)
                .offer(names::APP, app),
        );
        let repos = self
            .catalog_state()
            .list
            .entries()
            .iter()
            .filter(|r| r.registered())
            .map(|repo| self.repo_ctx(repo))
            .collect();
        let pushes = self.pushes.clone();
        UnscopedHostCx::new(
            self.store.clone(),
            self.runtime.handle().clone(),
            services,
            self.config.shared_dir(),
            Arc::new(move |push| {
                let _ = pushes.send(push);
            }),
        )
        .with_repos(repos)
    }

    pub(super) fn repo_ctx(&self, slot: &Listed) -> RepoCtx {
        let local = slot.source == RepoSource::Local;
        let dir = if local {
            self.config.local_storage().join(&slot.id.0)
        } else {
            slot.path.clone()
        };
        RepoCtx {
            id: slot.id.clone(),
            name: slot.name.clone(),
            purpose: match slot.source {
                config::RepoSource::Plugins => {
                    heiko_ui_plugin::RepoPurpose::PluginSource
                }
                _ => heiko_ui_plugin::RepoPurpose::Code,
            },
            checkout: dir.join("main"),
            dir,
        }
    }

    pub(super) async fn edit_key(
        &self,
        change: heiko_ui_plugin::credentials::Edit,
    ) -> anyhow::Result<()> {
        use heiko_ui_plugin::{agents, credentials::Edit, decide, luau};
        let services = self.provided(Services::default());
        match change {
            Edit::Agent { agent, name, edit } => {
                services
                    .get::<Arc<dyn agents::KeyWriter>>()
                    .ok_or_else(|| anyhow::anyhow!("Agent keys unavailable"))?
                    .edit(agent, name, edit)
                    .await
            }
            Edit::Plugin { key, value } => {
                services
                    .get::<Arc<dyn luau::KeyWriter>>()
                    .ok_or_else(|| anyhow::anyhow!("Plugin keys unavailable"))?
                    .save(key, value)
                    .await
            }
            Edit::Decide { edit } => {
                services
                    .get::<Arc<dyn decide::KeyWriter>>()
                    .ok_or_else(|| {
                        anyhow::anyhow!("TypeSafe keys unavailable")
                    })?
                    .edit(edit)
                    .await
            }
        }
    }

    pub(super) fn agent_directory(
        &self,
    ) -> Option<Arc<dyn heiko_ui_plugin::agents::Directory>> {
        self.provided(Services::default())
            .get::<Arc<dyn heiko_ui_plugin::agents::Directory>>()
            .cloned()
    }

    pub(super) fn agent_control(
        &self,
    ) -> anyhow::Result<Arc<dyn heiko_ui_plugin::agents::AgentsControl>> {
        self.provided(Services::default())
            .get::<Arc<dyn heiko_ui_plugin::agents::AgentsControl>>()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Agent service unavailable"))
    }

    pub(super) fn identity(
        &self,
        id: heiko_ui_plugin::agents::AgentId,
    ) -> anyhow::Result<heiko_ui_plugin::agents::Identity> {
        self.agent_directory()
            .and_then(|directory| directory.lookup(id))
            .ok_or_else(|| anyhow::anyhow!("No registered agent {id}"))
    }

    /// Plugin messages and the Inbox use the agent's
    /// current preference even when its chat predates a settings change.
    pub(super) fn conversation_choice(
        &self,
        owner: OwnerId,
        run: Option<&RunId>,
    ) -> anyhow::Result<ModelChoice> {
        let OwnerId::Agent(id) = owner else {
            return Ok(run.map_or_else(
                || self.default_choice(),
                |run| self.choice_of(run),
            ));
        };
        let settings = self
            .agent_directory()
            .and_then(|directory| directory.settings(id))
            .ok_or_else(|| anyhow::anyhow!("No registered agent {id}"))?;
        Ok(ModelChoice::new(
            settings.model_in(&self.plugin_model().models()),
            Effort::Exact(settings.effort),
        ))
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
        self.listed(name).map(|slot| self.repo_ctx(&slot))
    }

    /// Where `plugin` keeps its own files on this host.
    pub fn plugin_dir(&self, plugin: &str) -> PathBuf {
        self.host_cx().plugin_dir(plugin)
    }

    /// Combine the personal checkout's launchers in registration order.
    pub(super) async fn launcher_of(
        &self,
        repo: &Listed,
    ) -> Option<Arc<dyn heiko_agent::launch::Launcher>> {
        let ctx = self.repo_ctx(repo);
        let mut launchers: Vec<Arc<dyn heiko_agent::launch::Launcher>> =
            Vec::new();
        for hosted in &self.hosted {
            let settings = self
                .settings
                .lock()
                .expect("not poisoned")
                .plugins
                .effective(hosted.ui(), Scope::App);
            launchers.extend(hosted.launcher(&ctx, &settings).await);
        }
        match launchers.len() {
            0 => None,
            1 => launchers.pop(),
            _ => Some(Arc::new(heiko_agent::launch::Launchers(launchers))),
        }
    }

    /// Resolve the session's plugins and settings once.
    pub(super) fn registered(&self, target: &entering::Target) -> Registered {
        let owner = target.owner.clone();
        let checkout = target.checkout().map(|slot| self.repo_ctx(slot));
        let hosted: Vec<(Hosted, PluginValue)> = {
            let settings = self.settings.lock().expect("not poisoned");
            self.hosted
                .iter()
                .map(|hosted| {
                    let value = settings
                        .plugins
                        .effective(hosted.ui(), owner.id().into());
                    (hosted.clone(), value)
                })
                .collect()
        };
        Registered {
            hosted,
            owner,
            checkout,
            models: self.models(),
            provided: self.provided(
                Services::default().offer(names::MODEL, self.plugin_model()),
            ),
        }
    }

    pub(super) async fn repo_launcher(
        &self,
        repo: &Listed,
        repository: &dyn Repository,
        launcher: Arc<dyn heiko_agent::launch::Launcher>,
    ) -> heiko_ui_plugin::RepoLauncher {
        let main = repository.main_workspace().to_owned();
        if repo.source != RepoSource::Local
            && let Err(error) = repository.catch_up(&main).await
        {
            eprintln!(
                "heiko-ui: cannot bring {}'s default workspace to trunk: {error:#}",
                repo.name
            );
        }
        heiko_ui_plugin::RepoLauncher {
            launcher,
            dir: repository.workspace_dir(&main),
        }
    }

    /// Release the session's background commands and environment caches.
    pub(super) async fn workspace_closed(&self, dir: &Path) {
        for hosted in &self.hosted {
            hosted.workspace_closed(dir).await;
        }
    }

    /// Carries out what `plugin`'s UI asked; its answer, if any, goes
    /// back to the UI.
    pub async fn plugin_fetch(
        &self,
        plugin: &str,
        query: Value,
    ) -> anyhow::Result<heiko_ui_plugin::tree::Node> {
        hosted::fetch(&self.hosted, plugin, query, &self.host_cx()).await
    }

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
            .apply(plugin, SettingsEdit::Defaults(value));
        self
    }

    /// Saves `plugin`'s settings with the model settings; runs started
    /// from now on take them.
    pub async fn save_plugin_settings(
        &self,
        plugin: &str,
        edit: SettingsEdit,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            plugin != heiko_ui_plugin::title::LUAU_TITLE_POLICY,
            "Use the Plugins directory to select an approved title policy"
        );
        self.saved_settings().save(plugin, edit).await
    }
}

/// The active plugin set is the same during preparation, tool
/// registration and the first projection of a session.
pub(super) struct Registered {
    hosted: Vec<(Hosted, PluginValue)>,
    owner: heiko_ui_plugin::agents::SessionOwner,
    checkout: Option<RepoCtx>,
    models: heiko_ui_state::models::Models,
    provided: Services,
}

/// One selection of the provider and its capabilities for the session.
pub(super) struct Bound {
    pub(super) agent: Agent,
    pub(super) run: RunCtx,
    pub(super) window: Option<u64>,
    pub(super) access: String,
}

impl Registered {
    /// Use one model snapshot and the same archive on every entry point.
    /// A compaction needs neither a checkout nor the active run's tools.
    pub(super) async fn bind(
        &self,
        host: &Host,
        id: &RunId,
        choice: &ModelChoice,
        services: Services,
    ) -> anyhow::Result<Bound> {
        let external = host.is_external_model(&choice.model);
        anyhow::ensure!(
            !external || self.owner.actor().is_none(),
            "An autonomous session needs an in-process model"
        );
        let window = model_window(&self.models, &choice.model);
        let effort = choice.effort.reasoning();
        let mut agent = host
            .base_agent()
            .instructions(self.instructions(external))
            .model(&choice.model)
            .context_window(window)
            .speed(choice.speed);
        if let Some(effort) = effort {
            agent = agent.reasoning(effort);
        }
        let root = host.config.shared_dir();
        let dir = id.artifact_dir(&root);
        let artifacts = tokio::task::spawn_blocking(move || {
            heiko_artifacts::Bytes::new(dir, heiko_artifacts::Quotas::default())
        })
        .await??;
        let services = services.offer(names::ARTIFACTS, artifacts.clone());
        let services = if external {
            services.offer(names::EXTERNAL_AGENT, heiko_ui_plugin::ExternalRun)
        } else {
            agent = agent.context_mirror_dir(root.join("context")).symbolic_io(
                heiko_agent::symbolic_io::SymbolicIoConfig::new(artifacts),
            );
            services
        };
        let run = RunCtx {
            owner: self.owner.clone(),
            checkout: self.checkout.clone(),
            model: choice.model.clone(),
            tier: self.models.tier(&choice.model),
            effort: effort.map(|e| e.as_str().to_owned()),
            services: services.and(&self.provided),
        };
        Ok(Bound {
            agent,
            run,
            window,
            access: self.models.provider_label_for(&choice.model).to_owned(),
        })
    }

    /// Keep the same identity and work scope on a turn and its compaction.
    /// Enabled plugins supply the guidance for their own capabilities.
    fn instructions(&self, external: bool) -> String {
        use heiko_ui_plugin::agents::SessionOwner;

        let identity = match &self.owner {
            SessionOwner::Personal => "You are heiko.".to_owned(),
            SessionOwner::Agent { name, purpose, .. } => format!(
                "Your name is {}. Your purpose is {}. Your workspace, inbox \
                 and local issues persist across work sessions.",
                name.as_str(),
                purpose.as_str(),
            ),
        };
        let mut parts = vec![identity.as_str()];
        if self.owner.is_inbox() {
            parts.push("This is your Inbox. Ordinary file edits are private to this session.");
        } else if self.checkout.is_some() {
            parts.push("You are working in the user's repository.");
            parts.extend(
                self.hosted
                    .iter()
                    .filter_map(|(hosted, _)| hosted.checkout_instructions()),
            );
        } else {
            if self.owner.actor().is_some() {
                parts.push("This is a direct chat.");
            }
            parts.push("Ordinary file edits are private to this session.");
        }
        if !external {
            parts.push(
                "Use the context tool to read the working transcript and its revision, \
                 add a note, prune, summarize, or rewind whole exchanges. Use op=read with trace_id \
                 to inspect a recursive inference. File edits never change your context."
            );
        }
        parts.push("Be concise. When changing code, say which tests you ran.");
        parts.join(" ")
    }

    pub(super) async fn with_tools(
        &self,
        mut agent: Agent,
        run: &RunCtx,
        plugins: Vec<Box<dyn Plugin>>,
    ) -> anyhow::Result<Agent> {
        for (hosted, settings) in &self.hosted {
            agent = hosted
                .run_tools(run, settings)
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
                .agent_plugins(run, settings)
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

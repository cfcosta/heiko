//! heiko-luau-plugins' host half (ADR 0030).

use heiko_agent::plugin::Plugin;
use heiko_luau_plugins::{
    Act,
    EntryState,
    LuauPluginsUi,
    LuauSettings,
    Overview,
    ui::PAGE,
};
use heiko_ui_data::theme::Tone;
use heiko_ui_plugin::{
    HostHalf,
    Link,
    PluginInfo,
    ProjectCtx,
    RepoCtx,
    RunCtx,
    ScopedHostCx,
};
use serde_json::Value;

/// heiko-luau-plugins on the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct LuauPluginsHost;

/// `heiko.luau-packages` service implementation backed by `crate::runtime`
/// (ADR 0069).
#[derive(Debug, Clone, Copy, Default)]
pub struct LuauPackageRuntime;

struct LoadedPackage {
    files: crate::runtime::Files,
    modules: std::sync::Arc<crate::runtime::Modules>,
}

impl heiko_ui_plugin::luau::CompiledPackage for LoadedPackage {
    fn entry(&self) -> &str {
        self.files.entry()
    }

    fn manifest(&self) -> &heiko_ui_plugin::luau::Manifest {
        &self.files.manifest
    }

    fn evaluate<'a>(
        &'a self,
        name: &'a str,
        script: String,
        limit: std::time::Duration,
        cancel: tokio_util::sync::CancellationToken,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            crate::runtime::evaluate(
                name,
                self.modules.clone(),
                script,
                limit,
                cancel,
            )
            .await
        })
    }

    fn run_tests<'a>(
        &'a self,
        name: &'a str,
        cancel: tokio_util::sync::CancellationToken,
    ) -> heiko_ui_plugin::registry::HostFuture<
        'a,
        Vec<heiko_ui_plugin::luau::TestResult>,
    > {
        Box::pin(async move {
            crate::runtime::run_tests(
                name,
                self.modules.clone(),
                &self.files,
                cancel,
            )
            .await
        })
    }
}

impl heiko_ui_plugin::luau::LuauPackages for LuauPackageRuntime {
    fn compile<'a>(
        &'a self,
        paths: &'a [(String, Vec<u8>)],
        root: heiko_ui_plugin::luau::Root,
    ) -> heiko_ui_plugin::registry::HostFuture<
        'a,
        Result<
            std::sync::Arc<dyn heiko_ui_plugin::luau::CompiledPackage>,
            String,
        >,
    > {
        Box::pin(async move {
            let files = crate::runtime::Files::from_paths(paths, root)?;
            let modules = std::sync::Arc::new(files.modules_async().await?);
            Ok(std::sync::Arc::new(LoadedPackage { files, modules })
                as std::sync::Arc<
                    dyn heiko_ui_plugin::luau::CompiledPackage,
                >)
        })
    }
}

/// The versions one run has active, with the person's settings: trunk's,
/// or for a run in the plugins repository, its workspace's where they
/// may be.
struct RunVersions {
    registry: crate::registry::Registry,
    settings: LuauSettings,
    workspace: Option<std::path::PathBuf>,
    /// The plugins the run's repository leaves out, by name.
    left_out: &'static [&'static str],
    /// Repository kind (`Some("agent")` for autonomous agent repos), used to
    /// filter plugins declaring `repo_kinds` (ADR 0071).
    repo_kind: Option<&'static str>,
}

#[async_trait::async_trait]
impl crate::agent::Versions for RunVersions {
    async fn now(&self) -> Vec<crate::agent::Active> {
        let active = match &self.workspace {
            Some(dir) => self.registry.in_workspace(dir).await,
            None => self.registry.active().await,
        };
        active
            .into_iter()
            .filter(|active| {
                let decl = &active.loaded.declaration;
                !self.left_out.contains(&decl.name.as_str())
                    && (decl.repo_kinds.is_empty()
                        || self.repo_kind.is_some_and(|rk| {
                            decl.repo_kinds.iter().any(|k| k == rk)
                        }))
            })
            .map(|mut active| {
                let name = &active.loaded.declaration.name;
                active.settings = crate::settings::effective(
                    &active.loaded.declaration,
                    self.settings.plugins.get(name),
                )
                .0;
                active
            })
            .collect()
    }
}

impl HostHalf for LuauPluginsHost {
    type Plugin = LuauPluginsUi;
    type Host = crate::registry::Registry;

    async fn agent_plugins(
        &self,
        host: &Self::Host,
        run: &RunCtx,
        settings: &LuauSettings,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        let mut plugins: Vec<Box<dyn Plugin>> = Vec::new();
        host.knows_project(&run.project);
        let home = run.home();
        // A run in the plugins repository tests plugins as its workspace
        // has them, and runs them from there as soon as they pass.
        let workspace = (home.name == crate::REPO)
            .then(|| run.services.get::<heiko_ui_plugin::WorkspaceDir>())
            .flatten()
            .map(|dir| dir.0.clone());
        if let Some(dir) = &workspace {
            plugins.push(Box::new(crate::testing::PluginTesting::new(
                dir.clone(),
            )));
        }
        let kind = match run.kind {
            heiko_ui_plugin::RunKind::Chat => "chat",
            heiko_ui_plugin::RunKind::SubAgent => "sub_agent",
        };
        if let Some(agents) = run
            .services
            .get::<std::sync::Arc<dyn heiko_ui_plugin::agents::AgentsControl>>()
            .cloned()
        {
            host.bind_agents(agents);
        }
        let repo_kind = run
            .services
            .get::<heiko_ui_plugin::AgentRepo>()
            .map(|_| "agent");
        // `env.run`: the project's id, which keys each plugin's store,
        // and the repositories the run works in, its home first.
        let mut info = crate::place::run_info(
            kind,
            run.project.id.as_str(),
            &run.repos,
            repo_kind,
            &run.model,
        );
        if run.is_external_agent()
            && let Some(obj) = info.as_object_mut()
        {
            obj.insert("external".into(), serde_json::Value::Bool(true));
        }
        let decide = run
            .services
            .get::<std::sync::Arc<dyn heiko_decide::Decider>>()
            .cloned();
        // Always there, even with no plugin active yet: one that becomes
        // active while the run goes on works in it from its next request.
        let versions = RunVersions {
            registry: host.clone(),
            settings: settings.clone(),
            workspace,
            // An agent's runs ask through heiko-agents' own `ask`, not
            // heiko-ask's (ADR 0037).
            left_out: run
                .services
                .get::<heiko_ui_plugin::LeftOut>()
                .map_or(&[][..], |left_out| left_out.0),
            repo_kind,
        };
        let luau = crate::agent::LuauPlugins::live(
            std::sync::Arc::new(versions),
            info,
            decide,
        )
        .await;
        // Their HTTP requests name secrets kept for each in heiko's
        // configuration directory.
        let luau = luau
            .with_stores(host.stores())
            .with_searches(host.searches())
            .with_project(&run.project);
        // What their tools read, relative to the run's workspace, and
        // the blobs they keep (`uses.files`).
        let workspace = run
            .services
            .get::<heiko_ui_plugin::WorkspaceDir>()
            .map_or_else(|| home.checkout.clone(), |dir| dir.0.clone());
        let luau = luau
            .with_files(Some(workspace), host.blobs())
            .with_skills(
                run.services
                    .get::<heiko_ui_plugin::SkillsDir>()
                    .map(|dir| dir.0.clone()),
            )
            .with_home(
                run.services
                    .get::<heiko_ui_plugin::HomeDir>()
                    .map(|dir| dir.0.clone())
                    .or_else(|| host.home()),
            );
        // What their tools ask the person, carried out once allowed.
        let luau = luau.with_dispatch(crate::agent::Dispatch {
            allows: host.allows(),
            forms: host.forms(),
            registry: host.clone(),
            chats: host.chats(),
        });
        let luau = match run.services.get::<heiko_ui_plugin::ConfigDir>() {
            Some(config) => luau.with_config(config.0.clone()),
            None => luau,
        };
        // What they write of the run's home repository is in heiko's
        // directory for it (`uses.files`' `repository`, ADR 0050, gap L),
        // and `data` comes from the host (`ScopedHostCx::dir`).
        let luau = luau
            .with_folders(Some(home.dir.clone()), host.data_dir())
            .with_files_changed(host.files_changed());
        // `turn_end` is told the commit the turn left.
        if let Some(hooks) = run.services.get::<heiko_ui_plugin::TurnHooks>() {
            let heard = luau.clone();
            hooks.on_turn(move |commit| heard.heard(commit));
        }
        plugins.push(Box::new(luau));
        Ok(plugins)
    }

    /// Starts the Luau plugins' jobs as they come due, for as long as
    /// heiko runs: each through the host's jobs, which show it going.
    async fn resume(&self, host: &Self::Host, cx: &ScopedHostCx) {
        if let Some(vcs) = cx
            .services
            .get::<std::sync::Arc<dyn heiko_ui_plugin::vcs::Vcs>>()
            .cloned()
        {
            host.bind_vcs(vcs);
        }
        if let Some(agents) = cx
            .services
            .get::<std::sync::Arc<dyn heiko_ui_plugin::agents::AgentsControl>>()
            .cloned()
        {
            host.bind_agents(agents);
        }
        host.lists_projects(&cx.projects);
        // What the plugins held for runs the last heiko left cut off goes.
        let projects: Vec<String> = cx
            .projects
            .iter()
            .map(|project| project.id.0.clone())
            .collect();
        host.recover(&projects, cx.interrupted()).await;
        let Some(jobs) = cx.jobs().cloned() else {
            return;
        };
        let dir = cx.plugin_dir(crate::NAME).join("jobs");
        let weak_registry = host.downgrade();
        let conversations = cx.conversations();
        let refresh = cx.refresher();
        let task = cx.runtime.spawn(async move {
            struct CancelOnDrop(tokio_util::sync::CancellationToken);
            impl Drop for CancelOnDrop {
                fn drop(&mut self) {
                    self.0.cancel();
                }
            }
            let shutdown = tokio_util::sync::CancellationToken::new();
            let _cancel_on_drop = CancelOnDrop(shutdown.clone());
            let mut ran = std::collections::HashMap::new();
            let ticks = std::sync::Arc::new(crate::jobs::Ticks::default());
            // The ticks going: one still going waits for its next turn.
            let going = std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashSet::new(),
            ));
            // Consecutive tick failures back off exponentially (5s..=60s)
            // so a persistently failing 1s tick does not spin at 1 Hz.
            let fail_backoff: std::sync::Arc<
                std::sync::Mutex<
                    std::collections::HashMap<
                        String,
                        (u32, std::time::Instant),
                    >,
                >,
            > = std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            ));
            loop {
                let Some(registry) = weak_registry.upgrade() else {
                    break;
                };
                for due in crate::jobs::due_now(&registry, &dir, &mut ran).await
                {
                    let (registry, dir) = (registry.clone(), dir.clone());
                    let ticks = ticks.clone();
                    let reach = crate::runtime::JobRef {
                        stores: registry.stores(),
                        searches: Some(registry.searches()),
                        conversations: conversations.clone(),
                    };
                    let id = format!("{}/{}", due.plugin, due.job);
                    if due.every < crate::jobs::TICK_UNDER {
                        let backed_off = fail_backoff
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(&id)
                            .is_some_and(|(_, retry_at)| {
                                std::time::Instant::now() < *retry_at
                            });
                        if backed_off {
                            continue;
                        }
                        if !going
                            .lock()
                            .expect("not poisoned")
                            .insert(id.clone())
                        {
                            continue;
                        }
                        let going = going.clone();
                        let fail_backoff = fail_backoff.clone();
                        let refresh = refresh.clone();
                        let cancel = shutdown.child_token();
                        tokio::spawn(async move {
                            struct GoingGuard {
                                going: std::sync::Arc<
                                    std::sync::Mutex<
                                        std::collections::HashSet<String>,
                                    >,
                                >,
                                id: String,
                            }
                            impl Drop for GoingGuard {
                                fn drop(&mut self) {
                                    self.going
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .remove(&self.id);
                                }
                            }
                            let _guard = GoingGuard {
                                going,
                                id: id.clone(),
                            };
                            match crate::jobs::run(
                                &registry,
                                &due.plugin,
                                &due.job,
                                &dir,
                                &ticks,
                                reach,
                                cancel,
                            )
                            .await
                            {
                                // A tick is not one of the person's jobs,
                                // whose end draws the interface again:
                                // one that changed its state asks.
                                Ok(true) => {
                                    fail_backoff
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .remove(&id);
                                    refresh();
                                }
                                Ok(false) => {
                                    fail_backoff
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .remove(&id);
                                }
                                Err(error) => {
                                    let mut map = fail_backoff
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    let failures = map
                                        .get(&id)
                                        .map_or(0, |(n, _)| *n)
                                        .saturating_add(1);
                                    let shift =
                                        failures.saturating_sub(1).min(4);
                                    let delay = std::time::Duration::from_secs(
                                        (5u64 << shift).min(60),
                                    );
                                    map.insert(
                                        id,
                                        (
                                            failures,
                                            std::time::Instant::now() + delay,
                                        ),
                                    );
                                    drop(map);
                                    eprintln!("{}: {error:#}", crate::NAME);
                                }
                            }
                        });
                        continue;
                    }
                    let (named, what) = (due.plugin.clone(), due.job.clone());
                    // One already going waits for its next turn.
                    let _ = jobs.start(
                        crate::NAME,
                        &id,
                        format!("{}: {}", due.plugin, due.label),
                        move |job_cx| async move {
                            crate::jobs::run(
                                &registry,
                                &named,
                                &what,
                                &dir,
                                &ticks,
                                reach,
                                job_cx.cancel_token().clone(),
                            )
                            .await
                            .map(|_| ())
                        },
                    );
                }
                drop(registry);
                tokio::time::sleep(crate::jobs::LOOK).await;
            }
        });
        host.track_task(task.abort_handle());
    }

    /// Offers the Luau package compiler/evaluator service so sibling host
    /// halves (such as `heiko-agents-host`) stay decoupled from
    /// `heiko-luau-plugins-host` (ADR 0069).
    fn provide(
        &self,
        host: &Self::Host,
        services: &mut heiko_ui_plugin::Provide<'_>,
    ) {
        services.offer(
            heiko_ui_plugin::services::names::LUAU_PACKAGES,
            std::sync::Arc::new(LuauPackageRuntime)
                as std::sync::Arc<dyn heiko_ui_plugin::luau::LuauPackages>,
        );
        services.offer_unique(
            heiko_ui_plugin::services::names::CLIENT_SERVICES,
            host.client_service_port(),
        );
        services.offer(
            heiko_ui_plugin::services::names::AGENT_POLICY,
            std::sync::Arc::new(crate::slots::LuauAgentPolicy::from_registry(
                host.downgrade(),
            ))
                as std::sync::Arc<
                    dyn heiko_ui_plugin::agent_policy::AgentPolicy,
                >,
        );
        let weak = host.downgrade();
        services.offer(
            heiko_ui_plugin::services::names::INFER_PLUGINS,
            heiko_ui_plugin::model::InferPlugins(std::sync::Arc::new(
                move || {
                    weak.upgrade()
                        .map_or_else(Vec::new, |reg| reg.infer_plugins())
                },
            )),
        );
    }

    /// Fills the slots a Luau plugin may fill with stand-ins that ask
    /// the active one that does.
    fn fill(
        &self,
        host: &Self::Host,
        fills: &mut heiko_ui_plugin::slots::Fills,
    ) {
        fills.fill(
            &heiko_ui_plugin::title::TITLE,
            std::sync::Arc::new(crate::slots::LuauTitle(host.clone()))
                as std::sync::Arc<dyn heiko_ui_plugin::title::Title>,
        );
        fills.fill(
            &heiko_ui_plugin::forge::FORGE,
            std::sync::Arc::new(crate::slots::LuauForge(host.clone()))
                as std::sync::Arc<dyn heiko_ui_plugin::forge::Forge>,
        );
        fills.fill(
            &heiko_ui_plugin::notify::NOTIFY,
            std::sync::Arc::new(crate::slots::LuauNotify(host.clone()))
                as std::sync::Arc<dyn heiko_ui_plugin::notify::Notify>,
        );
        fills.fill(
            &heiko_ui_plugin::pr_draft::PR_DRAFT,
            std::sync::Arc::new(crate::slots::LuauPrDraft(host.clone()))
                as std::sync::Arc<dyn heiko_ui_plugin::pr_draft::PrDraft>,
        );
        fills.fill(
            &heiko_ui_plugin::agent_policy::AGENT_POLICY,
            std::sync::Arc::new(crate::slots::LuauAgentPolicy::from_registry(
                host.downgrade(),
            ))
                as std::sync::Arc<
                    dyn heiko_ui_plugin::agent_policy::AgentPolicy,
                >,
        );
        fills.fill(
            &heiko_ui_plugin::sub_agent_policy::SUB_AGENT_POLICY,
            std::sync::Arc::new(crate::slots::LuauSubAgentPolicy(host.clone()))
                as std::sync::Arc<
                    dyn heiko_ui_plugin::sub_agent_policy::SubAgentPolicy,
                >,
        );
    }

    /// A chat in the plugins repository lands by itself once its
    /// plugins pass and want nothing new (ADR 0034).
    async fn lands_itself(
        &self,
        host: &Self::Host,
        repo: &RepoCtx,
        workspace: &std::path::Path,
    ) -> bool {
        repo.name == crate::REPO && host.ready(workspace).await
    }

    async fn catalog(
        &self,
        host: &Self::Host,
        _cx: &ScopedHostCx,
        _settings: &LuauSettings,
    ) -> PluginInfo {
        let description = {
            let overview = host.overview().await;
            let active = overview
                .plugins
                .iter()
                .filter(|entry| {
                    matches!(entry.state, EntryState::Active { .. })
                })
                .count();
            let waiting = overview
                .plugins
                .iter()
                .filter(|entry| {
                    !matches!(
                        entry.state,
                        EntryState::Active { .. } | EntryState::Disabled { .. }
                    )
                })
                .count();
            match (overview.plugins.len(), waiting) {
                (0, _) => "Runs built-in and custom Luau plugins — none \
                           installed yet."
                    .to_owned(),
                (_, 0) => format!(
                    "Runs built-in and custom Luau plugins — {active} active."
                ),
                (all, 1) => format!(
                    "Runs built-in and custom Luau plugins — {all} total, 1 \
                     needs review."
                ),
                (all, waiting) => format!(
                    "Runs built-in and custom Luau plugins — {all} total, \
                     {waiting} need review."
                ),
            }
        };
        // Each plugin of the repository is a row of its own.
        let entries: Vec<heiko_ui_plugin::CatalogEntry> = host
            .overview()
            .await
            .plugins
            .iter()
            .map(entry_row)
            .collect();
        PluginInfo {
            group: heiko_ui_plugin::Group::Yours,
            description,
            page: Some(Link::page(PAGE)),
            entries,
            ..Default::default()
        }
    }

    async fn data(&self, host: &Self::Host, cx: &ScopedHostCx) -> Overview {
        host.lists_projects(&cx.projects);
        let mut overview = host.app_overview().await;
        overview.title_policy = Some(host.title_policy());
        // What a page names a project by, and which one the plugins
        // repository is: an id says neither.
        overview.projects = cx
            .projects
            .iter()
            .map(|project| heiko_luau_plugins::ProjectName {
                id: project.id.0.clone(),
                name: project.name.clone(),
            })
            .collect();
        overview.own_project = cx
            .repos
            .iter()
            .find(|repo| repo.name == crate::REPO)
            .map(|repo| repo.project.0.clone());
        overview
    }

    /// What each Luau plugin keeps of `project` (`project_data`), by its
    /// id.
    async fn project_data(
        &self,
        host: &Self::Host,
        project: &ProjectCtx,
        _cx: &ScopedHostCx,
    ) -> heiko_luau_plugins::ProjectValues {
        host.knows_project(project);
        host.project_data(project.id.as_str()).await
    }

    /// The issue the first Luau plugin with a `run_started` gives the
    /// run, on its store in `project` (ADR 0075).
    async fn run_started(
        &self,
        host: &Self::Host,
        project: &ProjectCtx,
        started: &heiko_ui_plugin::RunStarted,
        _cx: &ScopedHostCx,
    ) -> Option<String> {
        host.knows_project(project);
        let started = serde_json::to_value(started).ok()?;
        host.run_started(project.id.as_str(), started).await
    }

    async fn run_landed(
        &self,
        host: &Self::Host,
        project: &ProjectCtx,
        landed: &heiko_ui_plugin::RunLanded,
        _cx: &ScopedHostCx,
    ) {
        host.knows_project(project);
        let Ok(landed) = serde_json::to_value(landed) else {
            return;
        };
        host.run_landed(project.id.as_str(), landed).await;
    }

    async fn record_stored(
        &self,
        host: &Self::Host,
        run: &heiko_agent::tool::RunId,
        body: &Value,
    ) {
        if let Ok(heiko_luau_plugins::Record::State { plugin, state }) =
            serde_json::from_value(body.clone())
        {
            host.sync_state(&run.0, &plugin, state).await;
        }
    }

    async fn act(
        &self,
        host: &Self::Host,
        action: Value,
        cx: &ScopedHostCx,
    ) -> anyhow::Result<Option<Value>> {
        let action: Act = serde_json::from_value(action)?;
        host.lists_projects(&cx.projects);
        let chats = cx.conversations();
        // The host's decider, for an action of a plugin that uses it.
        let host_decide = || {
            cx.services
                .get::<std::sync::Arc<dyn heiko_decide::Decider>>()
                .cloned()
        };
        match action {
            Act::Blob {
                plugin,
                project,
                blob,
            } => {
                let dir =
                    crate::files::blobs_dir(&host.blobs(), &plugin, &project);
                return Ok(Some(match crate::files::blob(dir, &blob).await {
                    Ok(data) => serde_json::json!({ "data": data }),
                    Err(error) => {
                        serde_json::json!({ "error": format!("{error:#}") })
                    }
                }));
            }
            Act::SetEnabled { plugin, enabled } => {
                host.set_enabled(&plugin, enabled).await?;
            }
            Act::SetTitlePolicy { choice } => {
                host.save_title_policy(choice).await?;
            }
            Act::ForkBuiltIn { plugin } => {
                host.fork_built_in(&plugin).await?;
            }
            Act::RevertBuiltIn { plugin } => {
                host.revert_built_in(&plugin).await?;
            }
            Act::Page {
                plugin,
                page,
                params,
                decide,
                drafts,
            } => {
                return Ok(Some(
                    host.page(&plugin, &page, &params, decide, &drafts).await,
                ));
            }
            Act::Setup { plugin, picked } => {
                return Ok(Some(host.setup(&plugin, &picked).await));
            }
            Act::AppAction {
                plugin,
                action,
                args,
            } => {
                let (_, interface) = host
                    .app_action_with_interface(
                        &plugin,
                        &action,
                        args,
                        chats,
                        host_decide(),
                    )
                    .await?;
                if let Some(reply) = interface_action_done(plugin, interface)? {
                    return Ok(Some(reply));
                }
            }
            Act::ProjectAction {
                plugin,
                project,
                action,
                args,
            } => {
                let (_, interface) = host
                    .project_action_with_interface(
                        &plugin,
                        &project,
                        &action,
                        args,
                        chats,
                        host_decide(),
                    )
                    .await?;
                if let Some(reply) = interface_action_done(plugin, interface)? {
                    return Ok(Some(reply));
                }
            }
            Act::Answer {
                run,
                call,
                allowed,
                reason,
            } => {
                // From whichever device answers first; a later answer, or
                // one for a run that ended, finds nothing to take.
                let _ = host.allows().answer(
                    &run,
                    &call,
                    crate::chats::Answer { allowed, reason },
                );
            }
            Act::SetSecret {
                plugin,
                name,
                value,
            } => host.set_secret(&plugin, &name, &value).await?,
            Act::SettingsView {
                plugin,
                settings,
                fields,
            } => {
                let page = host.settings_page(&plugin, settings.clone()).await;
                let tree = heiko_luau_plugins::pane::settings_view(
                    page.page, &settings, &fields,
                );
                return Ok(Some(tree));
            }
            Act::Action {
                plugin,
                action,
                args,
                run,
                project,
                repos,
                state,
                settings,
                live,
                decide,
            } => {
                let done = host
                    .action(crate::registry::ActionCall {
                        plugin: &plugin,
                        action: &action,
                        args: &args,
                        run: &run,
                        project: project.as_deref(),
                        repos: &repos,
                        state: &state,
                        settings: settings.as_ref(),
                        chats,
                        decide: host_decide(),
                        live,
                        keyed: decide,
                    })
                    .await;
                return Ok(Some(serde_json::to_value(done)?));
            }
        }
        Ok(None)
    }
}

/// A plugin of the repository as a row of the Plugins screen: where it
/// steps in, and a word when it needs the person.
fn entry_row(entry: &crate::Entry) -> heiko_ui_plugin::CatalogEntry {
    use heiko_ui_plugin::{CatalogEntry, Note};

    let seams = entry
        .declaration()
        .map(heiko_luau_plugins::Declaration::seams)
        .unwrap_or_default();
    let note = match &entry.state {
        EntryState::Active { .. } => None,
        EntryState::Disabled { .. } => Some(Note::new("disabled", Tone::Quiet)),
        EntryState::Failing { .. } => {
            Some(Note::new("tests fail", Tone::Danger))
        }
        EntryState::Broken { .. } => {
            Some(Note::new("does not load", Tone::Danger))
        }
    };
    CatalogEntry {
        name: entry.name.clone(),
        description: entry.description.clone(),
        group: heiko_ui_plugin::Group::Yours,
        seams,
        note,
        accent: entry
            .declaration()
            .and_then(|declaration| declaration.accent),
    }
}

fn interface_action_done(
    plugin: String,
    interface: Option<serde_json::Value>,
) -> anyhow::Result<Option<serde_json::Value>> {
    let Some(interface) = interface else {
        return Ok(None);
    };
    let done = heiko_luau_plugins::ActionDone {
        plugin,
        run: String::new(),
        state: serde_json::Value::Null,
        changed: false,
        view: None,
        logs: Vec::new(),
        error: None,
        interface: Some(interface),
    };
    Ok(Some(serde_json::to_value(done)?))
}

//! heiko-luau-plugins' host half (ADR 0030).

use heiko_agent::plugin::Plugin;
use heiko_ui_data::theme::Tone;
use heiko_ui_plugin::{HostHalf, Link, PluginInfo, RunCtx, ScopedHostCx};
use serde_json::Value;

use crate::{Act, EntryState, LuauPluginsUi, LuauSettings, Overview, ui::PAGE};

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

    fn evaluate<'a>(
        &'a self,
        name: &'a str,
        script: &'static str,
        input: Value,
        limit: std::time::Duration,
        cancel: tokio_util::sync::CancellationToken,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            crate::runtime::evaluate_with_inputs(
                name,
                self.modules.clone(),
                script.into(),
                vec![("input".into(), input)],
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
    fn compile(
        &self,
        unit: heiko_ui_plugin::agents::authored::Unit,
    ) -> heiko_ui_plugin::registry::HostFuture<
        '_,
        Result<
            std::sync::Arc<dyn heiko_ui_plugin::luau::CompiledPackage>,
            String,
        >,
    > {
        Box::pin(async move {
            let files = crate::runtime::Files {
                root: unit.root,
                source: unit.source,
                libs: unit.libs,
                tests: unit.tests,
                ..Default::default()
            };
            let modules = std::sync::Arc::new(files.modules_async().await?);
            Ok(std::sync::Arc::new(LoadedPackage { files, modules })
                as std::sync::Arc<
                    dyn heiko_ui_plugin::luau::CompiledPackage,
                >)
        })
    }
}

/// The published versions available to this session and its owner.
struct RunVersions {
    registry: crate::registry::Registry,
    settings: LuauSettings,
    owner: heiko_ui_plugin::agents::SessionOwner,
}

#[async_trait::async_trait]
impl crate::agent::Versions for RunVersions {
    async fn now(&self) -> Vec<crate::agent::Active> {
        self.registry
            .active()
            .await
            .into_iter()
            .filter(|active| {
                active.loaded.declaration.audience.includes(&self.owner)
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
        let checkout = run.checkout.as_ref();
        let workspace = run
            .services
            .get::<heiko_ui_plugin::WorkspaceDir>()
            .map(|dir| dir.0.clone());
        if let Some(dir) = &workspace
            && run.owner.actor().is_none()
            && checkout.is_some_and(|repo| {
                repo.purpose == heiko_ui_plugin::RepoPurpose::PluginSource
            })
        {
            plugins.push(Box::new(crate::testing::PluginTesting::new(
                dir.clone(),
            )));
        }
        host.bind_services(&run.services);
        let decide = run
            .services
            .get::<std::sync::Arc<dyn heiko_decide::Decider>>()
            .cloned();
        // Always there, even with no plugin active yet: one that becomes
        // active while the run goes on works in it from its next request.
        let versions = RunVersions {
            registry: host.clone(),
            settings: settings.clone(),
            owner: run.owner.clone(),
        };
        let mut folders = host.folders(checkout);
        folders.workspace = workspace;
        folders.skills = run
            .services
            .get::<heiko_ui_plugin::SkillsDir>()
            .map(|dir| dir.0.clone());
        if let Some(home) = run.services.get::<heiko_ui_plugin::HomeDir>() {
            folders.home = Some(home.0.clone());
        }
        let luau = crate::agent::LuauPlugins::live(
            std::sync::Arc::new(versions),
            run,
            crate::agent::Bindings {
                decide,
                folders,
                stores: Some(host.stores()),
                searches: Some(host.searches()),
                dispatch: Some(crate::agent::Dispatch {
                    registry: host.clone(),
                    chats: host.chats(),
                }),
            },
        )
        .await;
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
        host.bind_services(&cx.services);
        let owners: Vec<_> = cx.owners().map(|(id, _)| id).collect();
        host.recover(&owners, cx.interrupted()).await;
        let Some(jobs) = cx.jobs().cloned() else {
            return;
        };
        let dir = cx.plugin_dir(crate::NAME).join("jobs");
        let weak_registry = host.downgrade();
        let conversations = cx.conversations();
        let refresh = cx.refresher();
        let task = cx.runtime.spawn(async move {
            let shutdown = tokio_util::sync::CancellationToken::new();
            let _shutdown = shutdown.clone().drop_guard();
            let mut schedule = crate::jobs::Schedule::new(dir);
            loop {
                let Some(registry) = weak_registry.upgrade() else {
                    break;
                };
                for due in schedule.due_at(&registry, crate::jobs::now()).await
                {
                    let conversations = conversations.clone();
                    if due.is_tick() {
                        let refresh = refresh.clone();
                        let cancel = shutdown.child_token();
                        tokio::spawn(async move {
                            match due.run(conversations, cancel).await {
                                Ok(true) => refresh(),
                                Ok(false) => {}
                                Err(error) => {
                                    eprintln!("{}: {error:#}", crate::NAME)
                                }
                            }
                        });
                    } else if let Err(error) = jobs.start(
                        crate::NAME,
                        &due.id(),
                        due.label(),
                        move |cx| async move {
                            due.run(conversations, cx.cancel_token().clone())
                                .await
                                .map(|_| ())
                        },
                    ) {
                        eprintln!("{}: {error:#}", crate::NAME);
                    }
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
        services.offer(
            heiko_ui_plugin::services::names::ISSUE_TRACKER,
            host.tracker(),
        );
        services.offer(
            heiko_ui_plugin::services::names::PLUGIN_KEYS,
            std::sync::Arc::new(host.downgrade())
                as std::sync::Arc<dyn heiko_ui_plugin::luau::KeyWriter>,
        );
        services.offer(
            heiko_ui_plugin::services::names::OWNER_VIEWS,
            std::sync::Arc::new(host.downgrade())
                as std::sync::Arc<dyn heiko_ui_plugin::luau::OwnerViews>,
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
    }

    async fn catalog(
        &self,
        host: &Self::Host,
        cx: &ScopedHostCx,
        _settings: &LuauSettings,
    ) -> PluginInfo {
        host.bind_services(&cx.services);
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
        let mut overview = host.app_overview().await;
        overview.title_policy = Some(host.title_policy());
        overview.source = cx
            .repos
            .iter()
            .find(|repo| {
                repo.purpose == heiko_ui_plugin::RepoPurpose::PluginSource
            })
            .map(|repo| repo.id.clone());
        overview
    }

    async fn fetch(
        &self,
        host: &Self::Host,
        query: Value,
        cx: &ScopedHostCx,
    ) -> anyhow::Result<heiko_ui_plugin::tree::Node> {
        host.bind_services(&cx.services);
        Ok(match serde_json::from_value(query)? {
            crate::Fetch::Page {
                plugin,
                page,
                scope,
                params,
                decide,
                drafts,
            } => {
                host.page(&plugin, &page, scope, &params, decide, &drafts)
                    .await
            }
            crate::Fetch::Settings {
                plugin,
                settings,
                fields,
            } => {
                let page = host.settings_page(&plugin, settings.clone()).await;
                crate::pane::settings_view(page.page, &settings, &fields)
            }
        })
    }

    async fn act(
        &self,
        host: &Self::Host,
        action: Value,
        cx: &ScopedHostCx,
    ) -> anyhow::Result<Option<Value>> {
        host.bind_services(&cx.services);
        let action: Act = serde_json::from_value(action)?;
        let chats = cx.conversations();
        // The host's decider, for an action of a plugin that uses it.
        let host_decide = || {
            cx.services
                .get::<std::sync::Arc<dyn heiko_decide::Decider>>()
                .cloned()
        };
        match action {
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
            Act::PageAction {
                plugin,
                scope,
                action,
                args,
            } => {
                let (_, interface) = host
                    .page_action_with_interface(
                        &plugin,
                        scope,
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
            Act::Answer(reply) => {
                host.allows().answer(
                    &reply.run.0,
                    &reply.call,
                    crate::chats::Answer {
                        allowed: reply.allowed,
                        reason: String::new(),
                    },
                )?;
            }

            Act::Action {
                plugin,
                action,
                args,
                run,
            } => {
                let (target, settings): (_, LuauSettings) = match &run {
                    Some(id) => {
                        let record =
                            heiko_ui_plugin::HostRecord::load(&cx.store, &id.0)
                                .await?;
                        let settings = cx.settings_in(
                            crate::NAME,
                            record.origin.owner.into(),
                        );
                        let target = host
                            .target(
                                &plugin,
                                id.clone(),
                                record.origin,
                                &cx.repos,
                                async {
                                    let records =
                                        cx.records(id, crate::NAME).await?;
                                    Ok(crate::agent::last_model(
                                        &records, &plugin,
                                    )
                                    .map_err(anyhow::Error::msg)?
                                    .unwrap_or_else(|| serde_json::json!({})))
                                },
                            )
                            .await?;
                        (target, settings)
                    }
                    None => (
                        crate::registry::ActionTarget::standalone(&plugin),
                        cx.settings(crate::NAME),
                    ),
                };
                let done = host
                    .action(crate::registry::ActionCall {
                        target: &target,
                        action: &action,
                        args: &args,
                        settings: settings.plugins.get(&plugin),
                        chats,
                        decide: host_decide(),
                    })
                    .await;
                if let Some(run) = &run {
                    let records = done
                        .records()
                        .into_iter()
                        .map(serde_json::to_value)
                        .collect::<Result<Vec<_>, _>>()?;
                    cx.publish_all(run, &records).await?;
                }
                drop(target);
                return Ok(Some(serde_json::to_value(crate::ActionReply {
                    plugin,
                    run,
                    error: done.error.map(|(_, message)| message),
                    interface: done.interface,
                })?));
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
        .map(crate::Declaration::seams)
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
    interface: Option<crate::InterfaceAction>,
) -> anyhow::Result<Option<serde_json::Value>> {
    let Some(interface) = interface else {
        return Ok(None);
    };
    let done = crate::ActionReply {
        plugin,
        run: None,
        error: None,
        interface: Some(interface),
    };
    Ok(Some(serde_json::to_value(done)?))
}

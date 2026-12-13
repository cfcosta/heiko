//! What the agents reach of the host (ADR 0037): an agent's settings,
//! the tokens its runs used, and its conversation. [`HostEnv`] is the host's;
//! tests give their own.

use std::{
    path::Path,
    sync::{Arc, OnceLock},
};

use heiko_net::secrets::SecretStore;
use heiko_tools::artifact_grant::{ArtifactGrant, ArtifactGrants};
use heiko_ui_plugin::{
    Conversations,
    CreatedRepo,
    HostCx,
    ResourceWatch,
    WatchError,
    agent_policy::AgentPolicy,
    luau::LuauPackages,
    registry::HostFuture,
    vcs::Vcs,
};
use serde_json::Value;

use crate::{NAME, Settings};

/// What the agents reach of the host.
pub trait Env: Send + Sync {
    /// Asks the interface to draw the agents again.
    fn refresh(&self);

    /// What the person set for `agent`.
    fn settings(&self, agent: &str) -> Settings;

    /// Saves `settings` as `agent`'s.
    fn save_settings(
        &self,
        agent: &str,
        settings: Settings,
    ) -> HostFuture<'_, anyhow::Result<()>>;

    /// Writes settings to the project returned by an exact repository creation.
    fn save_created_settings(
        &self,
        _repo: &CreatedRepo,
        _settings: Settings,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async {
            anyhow::bail!("This host cannot save settings by project ID")
        })
    }

    /// The tokens everything in `agent`'s repository used from `since`
    /// (in seconds since the epoch) on, input, output and cached
    /// together: its runs' turns, its sub-agents', its compactions and
    /// what its plugins charged.
    fn used_since(
        &self,
        agent: &str,
        since: i64,
    ) -> HostFuture<'_, anyhow::Result<u64>>;

    /// The host's conversations, when it lets them be driven.
    fn conversations(&self) -> Option<Arc<dyn Conversations>>;

    /// `agent`'s own secret store, which its requests name keys from.
    fn secrets(&self, agent: &str) -> SecretStore;

    /// Calls the tool `name` with `args` outside any run, for the agent
    /// checked out at `checkout`: what its poll reads.
    fn call_tool<'a>(
        &'a self,
        checkout: &'a Path,
        name: &'a str,
        args: Value,
    ) -> HostFuture<'a, Result<Value, String>>;

    /// Makes `agent`'s HTTP request `spec`, its secrets from its own
    /// [`Self::secrets`]: what its poll reads ([`crate::poll::fetch`]).
    fn fetch<'a>(
        &'a self,
        agent: &'a str,
        spec: Value,
    ) -> HostFuture<'a, Result<Value, String>>;

    /// Watches the MCP resource `uri` of `server` for the agent checked
    /// out at `checkout`: what its `mcp` trigger follows.
    fn watch_resource<'a>(
        &'a self,
        _checkout: &'a Path,
        _server: &'a str,
        _uri: &'a str,
    ) -> HostFuture<'a, Result<ResourceWatch, WatchError>> {
        Box::pin(async {
            Err(WatchError::Failed(
                "this host watches no MCP resources".into(),
            ))
        })
    }

    /// Waits until the MCP server `server`'s connection for the agent
    /// checked out at `checkout` changes, so a watch it could not take is
    /// tried again. It never does by default.
    fn server_changed<'a>(
        &'a self,
        _checkout: &'a Path,
        _server: &'a str,
    ) -> HostFuture<'a, ()> {
        Box::pin(std::future::pending())
    }

    /// Stores `grant`, a grant of heiko-tools' (`artifact_read` reads its
    /// grants from them), with the run `run`: the chat an agent talks
    /// in, so its runs read the artifact an event's data was kept as.
    fn grant<'a>(
        &'a self,
        _run: &'a str,
        _grant: ArtifactGrant,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async { anyhow::bail!("this host grants no artifacts") })
    }

    /// Binds services provided by other plugins once all plugin host
    /// states have been constructed (`HostHalf::resume`).
    fn bind(&self, _cx: &HostCx) {}

    /// Reads the MCP resource `uri` of `server` for the agent checked
    /// out at `checkout`: its `ReadResourceResult` as JSON.
    fn read_resource<'a>(
        &'a self,
        _checkout: &'a Path,
        _server: &'a str,
        _uri: &'a str,
    ) -> HostFuture<'a, Result<Value, String>> {
        Box::pin(async { Err("this host reads no MCP resources".into()) })
    }

    /// Repository operations (`heiko.vcs`, ADR 0069), when bound.
    fn vcs(&self) -> Option<Arc<dyn Vcs>> {
        None
    }

    /// Luau package compilation and evaluation (`heiko.luau-packages`,
    /// ADR 0069), when bound.
    fn luau_packages(&self) -> Option<Arc<dyn LuauPackages>> {
        None
    }

    /// Autonomous agent orchestration policy (`heiko.agent-policy`,
    /// ADR 0070), when bound.
    fn agent_policy(&self) -> Option<Arc<dyn AgentPolicy>> {
        None
    }

    /// Live models offered by signed-in providers; empty when none are
    /// wired.
    fn models(&self) -> Vec<heiko_ui_plugin::provider::ModelOption> {
        Vec::new()
    }
}

/// The host's [`Env`], over what it gives every plugin.
pub struct HostEnv {
    cx: HostCx,
    grants: OnceLock<ArtifactGrants>,
    vcs: OnceLock<Arc<dyn Vcs>>,
    luau_packages: OnceLock<Arc<dyn LuauPackages>>,
    agent_policy: OnceLock<Arc<dyn AgentPolicy>>,
}

impl HostEnv {
    /// The project `agent`'s repository is, once the host made it.
    fn project_of(&self, agent: &str) -> Option<heiko_ui_plugin::ProjectId> {
        self.cx.conversations()?.project_of(agent)
    }

    pub fn new(cx: HostCx) -> Self {
        let grants = OnceLock::new();
        if let Some(service) = cx.services.get::<ArtifactGrants>().cloned() {
            let _ = grants.set(service);
        }
        let vcs = OnceLock::new();
        if let Some(service) = cx.services.get::<Arc<dyn Vcs>>().cloned() {
            let _ = vcs.set(service);
        }
        let luau_packages = OnceLock::new();
        if let Some(service) =
            cx.services.get::<Arc<dyn LuauPackages>>().cloned()
        {
            let _ = luau_packages.set(service);
        }
        let agent_policy = OnceLock::new();
        if let Some(service) =
            cx.services.get::<Arc<dyn AgentPolicy>>().cloned()
        {
            let _ = agent_policy.set(service);
        }
        Self {
            cx,
            grants,
            vcs,
            luau_packages,
            agent_policy,
        }
    }
}

impl Env for HostEnv {
    fn refresh(&self) {
        self.cx.refresh();
    }

    fn vcs(&self) -> Option<Arc<dyn Vcs>> {
        self.vcs.get().cloned()
    }

    fn luau_packages(&self) -> Option<Arc<dyn LuauPackages>> {
        self.luau_packages.get().cloned()
    }

    fn agent_policy(&self) -> Option<Arc<dyn AgentPolicy>> {
        self.agent_policy.get().cloned()
    }

    fn models(&self) -> Vec<heiko_ui_plugin::provider::ModelOption> {
        self.cx
            .model(NAME)
            .map(|model| model.models())
            .unwrap_or_default()
    }

    /// An agent's settings are its project's copy (ADR 0029).
    fn settings(&self, agent: &str) -> Settings {
        match self.project_of(agent) {
            Some(project) => self.cx.settings_in(NAME, project.as_str()),
            None => self.cx.settings(NAME),
        }
    }

    fn save_settings(
        &self,
        agent: &str,
        settings: Settings,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        let project = self.project_of(agent);
        let agent = agent.to_owned();
        Box::pin(async move {
            let project = project
                .ok_or_else(|| anyhow::anyhow!("{agent} has no project yet"))?;
            self.cx
                .save_settings_in(NAME, project.as_str(), &settings)
                .await
        })
    }

    fn save_created_settings(
        &self,
        repo: &CreatedRepo,
        settings: Settings,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        let project = repo.project.clone();
        Box::pin(async move {
            self.cx
                .save_settings_in(NAME, project.as_str(), &settings)
                .await
        })
    }

    fn used_since(
        &self,
        agent: &str,
        since: i64,
    ) -> HostFuture<'_, anyhow::Result<u64>> {
        let project = self.project_of(agent);
        Box::pin(async move {
            let Some(project) = project else {
                return Ok(0);
            };
            let mut runs: Vec<String> = self
                .cx
                .runs_of(&project)
                .await?
                .into_iter()
                .map(|run| run.0.to_string())
                .collect();
            // A run's sub-agents, and theirs, are its project's too.
            let mut seen = std::collections::BTreeSet::new();
            while let Some(run) = runs.pop() {
                if !seen.insert(run.clone()) {
                    continue;
                }
                runs.extend(
                    self.cx
                        .store
                        .subagents(&run)
                        .await?
                        .into_iter()
                        .map(|child| child.id),
                );
            }
            let runs: Vec<String> = seen.into_iter().collect();
            Ok(self
                .cx
                .store
                .tokens_since(&runs, &crate::clock::stamp(since))
                .await?)
        })
    }

    fn conversations(&self) -> Option<Arc<dyn Conversations>> {
        self.cx.conversations()
    }

    fn secrets(&self, agent: &str) -> SecretStore {
        let dir = self.cx.config_dir().map_or_else(
            || self.cx.dir.join("config"),
            std::path::Path::to_path_buf,
        );
        SecretStore::of_agent(&dir, agent)
    }

    fn call_tool<'a>(
        &'a self,
        checkout: &'a Path,
        name: &'a str,
        args: Value,
    ) -> HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match self.cx.outside_tools() {
                Some(tools) => tools.call(checkout, name, args).await,
                None => Err("this host calls no tools outside a run".into()),
            }
        })
    }

    fn fetch<'a>(
        &'a self,
        agent: &'a str,
        spec: Value,
    ) -> HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            crate::poll::fetch(&self.secrets(agent), &spec).await
        })
    }

    fn server_changed<'a>(
        &'a self,
        checkout: &'a Path,
        server: &'a str,
    ) -> HostFuture<'a, ()> {
        Box::pin(async move {
            match self.cx.outside_resources() {
                Some(resources) => resources.changed(checkout, server).await,
                None => std::future::pending().await,
            }
        })
    }

    fn bind(&self, cx: &HostCx) {
        if let Some(service) = cx.services.get::<ArtifactGrants>().cloned() {
            let _ = self.grants.set(service);
        }
        if let Some(service) = cx.services.get::<Arc<dyn Vcs>>().cloned() {
            let _ = self.vcs.set(service);
        }
        if let Some(service) =
            cx.services.get::<Arc<dyn LuauPackages>>().cloned()
        {
            let _ = self.luau_packages.set(service);
        }
        if let Some(service) =
            cx.services.get::<Arc<dyn AgentPolicy>>().cloned()
        {
            let _ = self.agent_policy.set(service);
        }
    }

    fn grant<'a>(
        &'a self,
        run: &'a str,
        grant: ArtifactGrant,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let Some(grants) = self.grants.get() else {
                anyhow::bail!("this host grants no artifacts");
            };
            let run = heiko_agent::tool::RunId(run.into());
            grants.grant(&run, grant).await
        })
    }

    fn watch_resource<'a>(
        &'a self,
        checkout: &'a Path,
        server: &'a str,
        uri: &'a str,
    ) -> HostFuture<'a, Result<ResourceWatch, WatchError>> {
        Box::pin(async move {
            match self.cx.outside_resources() {
                Some(resources) => resources.watch(checkout, server, uri).await,
                None => Err(WatchError::Failed(
                    "this host watches no MCP resources".into(),
                )),
            }
        })
    }

    fn read_resource<'a>(
        &'a self,
        checkout: &'a Path,
        server: &'a str,
        uri: &'a str,
    ) -> HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match self.cx.outside_resources() {
                Some(resources) => resources.read(checkout, server, uri).await,
                None => Err("this host reads no MCP resources".into()),
            }
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::sync::Arc;

    use futures_util::future::BoxFuture;
    use heiko_ai::llm::{Llm, LlmError, LlmSession, Settings as LlmSettings};
    use heiko_ui_plugin::{
        HostCx,
        Model,
        Services,
        UiPlugin,
        provider::ModelOption,
        services::names,
    };

    use super::{Env, HostEnv};
    use crate::ui::AgentsUi;

    struct SignedInStub;

    impl Llm for SignedInStub {
        fn open(
            &self,
            _settings: LlmSettings,
        ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
            unreachable!("stub is never opened")
        }
    }

    #[tokio::test]
    async fn host_env_receives_declared_model_service() {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let expected = ModelOption {
            id: "test-model".to_owned(),
            name: Some("Test Model".to_owned()),
            context: 128_000,
            reasoning: false,
            speeds: Vec::new(),
            efforts: Vec::new(),
            provider: "test-provider".to_owned(),
            provider_label: "Test".to_owned(),
            tier: None,
        };
        let offered = expected.clone();
        let model = Model::new(|| Some(Arc::new(SignedInStub)), store.clone())
            .with_models(move || vec![offered.clone()]);

        let declaration = AgentsUi.declaration();
        assert!(
            declaration
                .reach
                .services
                .iter()
                .any(|service| service == names::MODEL),
            "heiko-agents must declare {}",
            names::MODEL
        );

        let services = Services::default()
            .offer(names::MODEL, model)
            .scoped(AgentsUi.name(), &declaration.reach.services);
        let dir = tempfile::tempdir().unwrap();
        let cx = HostCx::new(
            store,
            tokio::runtime::Handle::current(),
            services,
            dir.path().to_path_buf(),
            Vec::new(),
            Arc::new(|_| {}),
        );

        let env = HostEnv::new(cx);
        assert_eq!(env.models(), vec![expected]);
    }
}

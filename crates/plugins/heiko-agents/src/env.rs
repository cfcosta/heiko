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
    ResourceWatch,
    ScopedHostCx,
    WatchError,
    agent_policy::AgentPolicy,
    agents::AgentId,
    luau::LuauPackages,
    registry::HostFuture,
};
use serde_json::Value;

use crate::NAME;

/// What the agents reach of the host.
pub trait Env: Send + Sync {
    /// Asks the interface to draw the agents again.
    fn refresh(&self);

    /// Defaults copied into each new registration.
    fn defaults(&self) -> crate::Settings {
        crate::Settings::default()
    }

    /// Total tokens spent by this agent since the given Unix second.
    fn used_since(
        &self,
        agent: AgentId,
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
    fn bind(&self, _cx: &ScopedHostCx) {}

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
    cx: ScopedHostCx,
    grants: OnceLock<ArtifactGrants>,
    luau_packages: OnceLock<Arc<dyn LuauPackages>>,
    agent_policy: OnceLock<Arc<dyn AgentPolicy>>,
}

impl HostEnv {
    pub fn new(cx: ScopedHostCx) -> Self {
        let grants = OnceLock::new();
        if let Some(service) = cx.services.get::<ArtifactGrants>().cloned() {
            let _ = grants.set(service);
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
            luau_packages,
            agent_policy,
        }
    }
}

impl Env for HostEnv {
    fn defaults(&self) -> crate::Settings {
        self.cx.settings(NAME)
    }

    fn refresh(&self) {
        self.cx.refresh();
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

    fn used_since(
        &self,
        agent: AgentId,
        since: i64,
    ) -> HostFuture<'_, anyhow::Result<u64>> {
        let project = agent.scope();
        Box::pin(async move {
            let runs: Vec<String> = self
                .cx
                .runs_of(&project)
                .await?
                .into_iter()
                .map(|run| run.0.to_string())
                .collect();
            // A run's sub-agents, and theirs, are its project's too.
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

    fn bind(&self, cx: &ScopedHostCx) {
        if let Some(service) = cx.services.get::<ArtifactGrants>().cloned() {
            let _ = self.grants.set(service);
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
        Model,
        Services,
        UiPlugin,
        UnscopedHostCx,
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

        let services = Services::default().offer(names::MODEL, model);
        let dir = tempfile::tempdir().unwrap();
        let cx = UnscopedHostCx::new(
            store,
            tokio::runtime::Handle::current(),
            services,
            dir.path().to_path_buf(),
            Vec::new(),
            Arc::new(|_| {}),
        )
        .scoped(AgentsUi.name(), &declaration.reach.services);

        let env = HostEnv::new(cx);
        assert_eq!(env.models(), vec![expected]);
    }
}

//! What the agents reach of the host (ADR 0037): an agent's settings,
//! the tokens its runs used, and its conversation. [`HostEnv`] is the host's;
//! tests give their own.

use std::sync::{Arc, OnceLock};

use heiko_net::secrets::SecretStore;
use heiko_tools::artifact_grant::{ArtifactGrant, ArtifactGrants};
use heiko_ui_plugin::{
    Conversations,
    ResourceWatch,
    SavedSettings,
    ScopedHostCx,
    WatchError,
    agents::{AgentId, ServerAccess, work::Tracker},
    luau::LuauPackages,
    phones::PairedPhones,
    registry::HostFuture,
};
use serde_json::Value;

use crate::NAME;

/// What the agents reach of the host.
pub trait Env: Send + Sync {
    /// Asks the interface to draw the agents again.
    fn refresh(&self);

    /// Application settings shared by registrations and the defaults editor.
    fn saved_settings(&self) -> Option<&SavedSettings>;

    /// Total tokens spent by this agent since the given Unix second.
    fn used_since(
        &self,
        agent: AgentId,
        since: i64,
    ) -> HostFuture<'_, anyhow::Result<u64>>;

    /// What every session was charged since the given Unix second.
    fn spent_since(
        &self,
        _since: i64,
    ) -> HostFuture<'_, anyhow::Result<Vec<heiko_store::Spend>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// How many phones are paired.
    fn phones(&self) -> usize {
        0
    }

    /// The host's conversations, when it lets them be driven.
    fn conversations(&self) -> Option<Arc<dyn Conversations>>;

    /// `agent`'s own secret store, which its requests name keys from.
    fn secrets(&self, agent: AgentId) -> SecretStore;

    fn call_tool<'a>(
        &'a self,
        access: &'a ServerAccess,
        name: &'a str,
        args: Value,
    ) -> HostFuture<'a, Result<Value, String>>;

    fn watch_resource<'a>(
        &'a self,
        _access: &'a ServerAccess,
        _server: &'a str,
        _uri: &'a str,
    ) -> HostFuture<'a, Result<ResourceWatch, WatchError>> {
        Box::pin(async {
            Err(WatchError::Failed(
                "this host watches no MCP resources".into(),
            ))
        })
    }

    fn server_changed<'a>(
        &'a self,
        _access: &'a ServerAccess,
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

    fn read_resource<'a>(
        &'a self,
        _access: &'a ServerAccess,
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

    fn tracker(&self) -> Option<&dyn Tracker> {
        None
    }

    /// Live models offered by signed-in providers; empty when none are
    /// wired.
    fn models(&self) -> Vec<heiko_ui_plugin::provider::ModelOption> {
        Vec::new()
    }

    /// Enabled MCP server names on the host, or `None` when the host has no
    /// MCP server source wired.
    fn mcp_servers(
        &self,
    ) -> HostFuture<'_, Option<std::collections::BTreeSet<String>>> {
        Box::pin(std::future::ready(None))
    }

    /// Live status snapshots of configured MCP servers on the host.
    fn mcp_server_statuses(
        &self,
    ) -> HostFuture<'_, Vec<heiko_ui_plugin::McpServerStatus>> {
        Box::pin(std::future::ready(Vec::new()))
    }
}

/// The host's [`Env`], over what it gives every plugin.
pub struct HostEnv {
    cx: ScopedHostCx,
    grants: OnceLock<ArtifactGrants>,
    tracker: OnceLock<Arc<dyn Tracker>>,
    phones: OnceLock<Arc<dyn PairedPhones>>,
    luau_packages: OnceLock<Arc<dyn LuauPackages>>,
}

impl HostEnv {
    pub fn new(cx: ScopedHostCx) -> Self {
        let env = Self {
            cx,
            grants: OnceLock::new(),
            tracker: OnceLock::new(),
            phones: OnceLock::new(),
            luau_packages: OnceLock::new(),
        };
        env.bind(&env.cx);
        env
    }
}

impl Env for HostEnv {
    fn saved_settings(&self) -> Option<&SavedSettings> {
        self.cx.services.get()
    }

    fn refresh(&self) {
        self.cx.refresh();
    }

    fn luau_packages(&self) -> Option<Arc<dyn LuauPackages>> {
        self.luau_packages.get().cloned()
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
        Box::pin(async move {
            Ok(self
                .cx
                .store
                .tokens_since(agent.scope(), &crate::clock::stamp(since))
                .await?)
        })
    }

    fn spent_since(
        &self,
        since: i64,
    ) -> HostFuture<'_, anyhow::Result<Vec<heiko_store::Spend>>> {
        Box::pin(async move {
            let since = crate::clock::stamp(since);
            Ok(self.cx.store.spent_since(&since).await?)
        })
    }

    fn phones(&self) -> usize {
        self.phones.get().map_or(0, |phones| phones.count())
    }

    fn conversations(&self) -> Option<Arc<dyn Conversations>> {
        self.cx.conversations()
    }

    fn secrets(&self, agent: AgentId) -> SecretStore {
        let dir = self.cx.config_dir().map_or_else(
            || self.cx.dir.join("config"),
            std::path::Path::to_path_buf,
        );
        SecretStore::of_agent(&dir, agent)
    }

    fn call_tool<'a>(
        &'a self,
        access: &'a ServerAccess,
        name: &'a str,
        args: Value,
    ) -> HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match self.cx.outside_tools() {
                Some(tools) => tools.call(access, name, args).await,
                None => Err("this host calls no tools outside a run".into()),
            }
        })
    }

    fn server_changed<'a>(
        &'a self,
        access: &'a ServerAccess,
        server: &'a str,
    ) -> HostFuture<'a, ()> {
        Box::pin(async move {
            match self.cx.outside_resources() {
                Some(resources) => resources.changed(access, server).await,
                None => std::future::pending().await,
            }
        })
    }

    fn tracker(&self) -> Option<&dyn Tracker> {
        self.tracker.get().map(AsRef::as_ref)
    }

    fn bind(&self, cx: &ScopedHostCx) {
        fn capture<T: Send + Sync + Clone + 'static>(
            slot: &OnceLock<T>,
            cx: &ScopedHostCx,
        ) {
            if let Some(service) = cx.services.get::<T>() {
                slot.get_or_init(|| service.clone());
            }
        }
        capture(&self.tracker, cx);
        capture(&self.phones, cx);
        capture(&self.grants, cx);
        capture(&self.luau_packages, cx);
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
        access: &'a ServerAccess,
        server: &'a str,
        uri: &'a str,
    ) -> HostFuture<'a, Result<ResourceWatch, WatchError>> {
        Box::pin(async move {
            match self.cx.outside_resources() {
                Some(resources) => resources.watch(access, server, uri).await,
                None => Err(WatchError::Failed(
                    "this host watches no MCP resources".into(),
                )),
            }
        })
    }

    fn read_resource<'a>(
        &'a self,
        access: &'a ServerAccess,
        server: &'a str,
        uri: &'a str,
    ) -> HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match self.cx.outside_resources() {
                Some(resources) => resources.read(access, server, uri).await,
                None => Err("this host reads no MCP resources".into()),
            }
        })
    }

    fn mcp_servers(
        &self,
    ) -> HostFuture<'_, Option<std::collections::BTreeSet<String>>> {
        Box::pin(async move {
            match self.cx.outside_resources() {
                Some(resources) => resources.servers().await,
                None => None,
            }
        })
    }

    fn mcp_server_statuses(
        &self,
    ) -> HostFuture<'_, Vec<heiko_ui_plugin::McpServerStatus>> {
        Box::pin(async move {
            match self.cx.outside_resources() {
                Some(resources) => resources.server_statuses().await,
                None => Vec::new(),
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
            Arc::new(|_| {}),
        )
        .scoped(AgentsUi.name(), &declaration.reach.services);

        let env = HostEnv::new(cx);
        assert_eq!(env.models(), vec![expected]);
    }
}

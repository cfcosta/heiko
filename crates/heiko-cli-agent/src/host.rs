//! The host half every CLI provider plugin has: [`CliHost`] detects the
//! binary, fills `heiko.provider` with a [`CliAgent`] and serves the
//! Models and Setup actions, for the plugin a [`CliBackend`] describes.
//!
//! Whether the provider is on, and which binary it runs, are the
//! person's saved [`CliSettings`]. The provider reads them each time it
//! is asked, so a change counts from the next question on, with no
//! restart: a provider turned off is not ready and offers no model, and
//! one whose binary changed is not ready until that binary was probed,
//! which the next catalog does. A run that started keeps the agent, and
//! so the binary, it started with.

use std::{marker::PhantomData, sync::Arc};

use anyhow::Context as _;
use heiko_agent::external::ExternalAgent;
use heiko_ai::llm::Llm;
use heiko_ui_plugin::{
    HostHalf,
    PluginHost,
    PluginInfo,
    SavedSettings,
    ScopedHostCx,
    provider::{
        Lapse,
        ModelOption,
        NotReady,
        PROVIDER,
        Provider,
        Stopped,
        SyncModels,
        provider_catalog_info,
    },
    slots::Fills,
};
use serde_json::Value;

use crate::{
    config::{CliAct, CliData, CliSettings},
    process::{CliSearchPath, Executable, probe_binary},
    provider::CliProviderCore,
    runner::{CliAgent, CliBackend},
    ui::CliUi,
};

/// The host half of the CLI provider plugin `P` describes.
pub struct CliHost<P>(PhantomData<fn() -> P>);

impl<P> Default for CliHost<P> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

/// What a CLI provider plugin keeps on the host.
pub struct Host<P> {
    provider: Arc<CliProvider<P>>,
    probing: tokio::sync::Mutex<()>,
}

impl<P: CliBackend> PluginHost for Host<P> {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        let CliSettings { binary, .. } = cx.settings(P::NAME);
        let probe =
            probe_binary(P::BINARY, binary.as_deref(), search(cx)).await;
        Ok(Self {
            provider: Arc::new(CliProvider {
                core: CliProviderCore::new(probe, binary, P::plan_models()),
                cx: cx.clone(),
                plugin: PhantomData,
            }),
            probing: tokio::sync::Mutex::new(()),
        })
    }
}

/// Where the host says CLIs are looked for, when it says.
fn search(cx: &ScopedHostCx) -> Option<&CliSearchPath> {
    cx.services.get::<CliSearchPath>()
}

impl<P: CliBackend> Host<P> {
    /// What the plugin fills `heiko.provider` with.
    pub fn provider(&self) -> Arc<dyn Provider> {
        self.provider.clone()
    }

    /// Looks for the CLI again: the binary the saved settings name, else
    /// the CLI by its name where the host looks for CLIs.
    async fn probe(&self) {
        // Serialize refreshes without blocking readers of the previous catalog.
        let _probing = self.probing.lock().await;
        let CliSettings { binary, .. } = self.provider.settings();
        let probe = probe_binary(
            P::BINARY,
            binary.as_deref(),
            search(&self.provider.cx),
        )
        .await;
        let discovered = match &probe {
            Ok(exe) => P::discover_models(&exe.path).await.unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        self.provider.core.update_probe(probe, binary, discovered);
    }

    async fn edit(
        &self,
        change: impl FnOnce(&mut CliSettings) + Send + 'static,
    ) -> anyhow::Result<()> {
        let cx = &self.provider.cx;
        cx.services
            .get::<SavedSettings>()
            .context("This host saves no settings")?
            .update_defaults(&CliUi::<P>::default(), change)
            .await?;
        cx.refresh();
        Ok(())
    }

    async fn refresh(&self) {
        self.probe().await;
        self.provider.cx.refresh();
    }
}

impl<P: CliBackend> HostHalf for CliHost<P> {
    type Plugin = CliUi<P>;
    type Host = Host<P>;

    fn fill(&self, host: &Host<P>, fills: &mut Fills) {
        fills.fill(&PROVIDER, host.provider.clone());
    }

    async fn resume(&self, host: &Host<P>, _cx: &ScopedHostCx) {
        host.refresh().await;
    }

    /// The host builds a catalog after every save of settings, and asks
    /// each plugin for its entry before it asks the providers for their
    /// models: a binary the settings name since the last probe is
    /// probed here, so the catalog that carries the change says whether
    /// it runs.
    async fn catalog(
        &self,
        host: &Host<P>,
        _cx: &ScopedHostCx,
        _settings: &CliSettings,
    ) -> PluginInfo {
        if !host.provider.core.probed_for(&host.provider.settings()) {
            host.probe().await;
        }
        provider_catalog_info(host.provider.is_ready(), P::CATALOG)
    }

    async fn data(&self, host: &Host<P>, _cx: &ScopedHostCx) -> CliData {
        host.provider.core.data(&host.provider.settings())
    }

    async fn act(
        &self,
        host: &Host<P>,
        action: Value,
        _cx: &ScopedHostCx,
    ) -> anyhow::Result<Option<Value>> {
        match serde_json::from_value::<CliAct>(action)? {
            CliAct::Refresh => host.refresh().await,
            // Saving asks for the catalog again, which carries it.
            CliAct::SetEnabled { enabled } => {
                // Installing or removing a CLI leaves the configured path
                // unchanged. Probe before publishing the enabled catalog.
                if enabled {
                    host.probe().await;
                }
                host.edit(move |settings| settings.enabled = enabled)
                    .await?;
            }
            CliAct::SetBinary { binary } => {
                let binary = binary
                    .map(|path| path.trim().to_owned())
                    .filter(|path| !path.is_empty());
                host.edit(move |settings| settings.binary = binary).await?;
            }
        }
        Ok(None)
    }
}

struct CliProvider<P> {
    core: CliProviderCore,
    cx: ScopedHostCx,
    plugin: PhantomData<fn() -> P>,
}

impl<P: CliBackend> CliProvider<P> {
    /// The person's settings for this provider, as saved now.
    fn settings(&self) -> CliSettings {
        self.cx.settings(P::NAME)
    }

    /// The CLI to run, when the provider is on and its CLI runs.
    fn active_binary(&self) -> Option<Arc<Executable>> {
        self.core.active_binary(&self.settings())
    }
}

impl<P: CliBackend> Provider for CliProvider<P> {
    fn label(&self) -> Option<String> {
        self.active_binary().map(|_| P::LABEL.to_owned())
    }

    fn llm(&self) -> Option<Arc<dyn Llm>> {
        None
    }

    fn external_agent(&self) -> Option<Arc<dyn ExternalAgent>> {
        self.active_binary().map(|bin| {
            Arc::new(CliAgent::<P>::new(bin.path.clone()))
                as Arc<dyn ExternalAgent>
        })
    }

    fn models(&self) -> Vec<ModelOption> {
        self.core.models(&self.settings())
    }

    fn not_ready(&self) -> Option<NotReady> {
        let (reason, models) = self.core.not_ready(&self.settings())?;
        Some(NotReady {
            label: P::LABEL.to_owned(),
            reason,
            models,
        })
    }

    fn owns_model(&self, model: &str) -> bool {
        model.starts_with(P::MODEL_PREFIX)
    }

    fn stopped(&self) -> Option<Stopped> {
        None
    }

    fn cache_lapse<'a>(&'a self, _path: &'a str) -> Lapse<'a> {
        Box::pin(std::future::ready(None))
    }

    fn sync_models<'a>(
        &'a self,
        _saved_model_ids: &'a [String],
    ) -> SyncModels<'a> {
        Box::pin(async move {
            let Some(bin) = self.active_binary() else {
                return Ok(false);
            };
            let models = P::discover_models(&bin.path).await?;
            Ok(self.core.update_discovered_models(&bin, models))
        })
    }
}

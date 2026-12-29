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

use std::{marker::PhantomData, path::PathBuf, sync::Arc};

use heiko_agent::external::ExternalAgent;
use heiko_ai::llm::Llm;
use heiko_ui_plugin::{
    HostHalf,
    PluginHost,
    PluginInfo,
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
    process::{CliSearchPath, probe_binary},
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
    cx: ScopedHostCx,
}

impl<P: CliBackend> PluginHost for Host<P> {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        let CliSettings { binary, .. } = cx.settings(P::NAME);
        let probe =
            probe_binary(P::BINARY, binary.as_deref(), search(cx)).await;
        Ok(Self {
            provider: Arc::new(CliProvider {
                core: CliProviderCore::new(probe, binary),
                cx: cx.clone(),
                plugin: PhantomData,
            }),
            cx: cx.clone(),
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
        let CliSettings { binary, .. } = self.provider.settings();
        let probe =
            probe_binary(P::BINARY, binary.as_deref(), search(&self.cx)).await;
        let discovered = match probe.ready_path() {
            Some(path) => P::discover_models(path).await.unwrap_or_default(),
            None => Vec::new(),
        };
        self.provider.core.update_probe(probe, binary, discovered);
    }

    async fn refresh(&self) {
        self.probe().await;
        self.cx.refresh();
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
        host.provider
            .core
            .data(&host.provider.settings(), P::plan_models().len())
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
                let settings = CliSettings {
                    enabled,
                    ..host.provider.settings()
                };
                host.cx.save_settings(&settings).await?;
            }
            CliAct::SetBinary { binary } => {
                let binary = binary
                    .map(|path| path.trim().to_owned())
                    .filter(|path| !path.is_empty());
                let settings = CliSettings {
                    binary,
                    ..host.provider.settings()
                };
                host.cx.save_settings(&settings).await?;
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
    fn active_binary(&self) -> Option<PathBuf> {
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
            Arc::new(CliAgent::<P>::new(bin)) as Arc<dyn ExternalAgent>
        })
    }

    fn models(&self) -> Vec<ModelOption> {
        self.core.models(&self.settings(), P::plan_models)
    }

    fn not_ready(&self) -> Option<NotReady> {
        let (reason, models) =
            self.core.not_ready(&self.settings(), P::plan_models)?;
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
            let models = P::discover_models(&bin).await?;
            Ok(self.core.update_discovered_models(models))
        })
    }
}

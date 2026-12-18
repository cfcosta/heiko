//! The host half every CLI provider plugin has: [`CliHost`] detects the
//! binary, fills `heiko.provider` with a [`CliAgent`] and serves the
//! Models and Setup actions, for the plugin a [`CliBackend`] describes.

use std::{marker::PhantomData, sync::Arc};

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
        let probe = probe_binary(P::BINARY, None, search(cx)).await;
        Ok(Self {
            provider: Arc::new(CliProvider {
                core: CliProviderCore::new(probe),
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
    async fn refresh(&self) {
        let custom = self.provider.core.custom_binary();
        let probe =
            probe_binary(P::BINARY, custom.as_deref(), search(&self.cx)).await;
        let discovered = match &probe.path {
            Some(path) if probe.error.is_none() => {
                P::discover_models(path).await.unwrap_or_default()
            }
            _ => Vec::new(),
        };
        self.provider.core.update_probe(probe, custom, discovered);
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

    async fn catalog(
        &self,
        host: &Host<P>,
        _cx: &ScopedHostCx,
        _settings: &CliSettings,
    ) -> PluginInfo {
        provider_catalog_info(host.provider.is_ready(), P::CATALOG)
    }

    async fn data(&self, host: &Host<P>, _cx: &ScopedHostCx) -> CliData {
        host.provider.core.data(P::plan_models().len())
    }

    async fn act(
        &self,
        host: &Host<P>,
        action: Value,
        _cx: &ScopedHostCx,
    ) -> anyhow::Result<Option<Value>> {
        match serde_json::from_value::<CliAct>(action)? {
            CliAct::Refresh => host.refresh().await,
            CliAct::SetEnabled { enabled } => {
                host.provider.core.set_enabled(enabled);
                host.cx.refresh();
            }
        }
        Ok(None)
    }
}

struct CliProvider<P> {
    core: CliProviderCore,
    plugin: PhantomData<fn() -> P>,
}

impl<P: CliBackend> Provider for CliProvider<P> {
    fn label(&self) -> Option<String> {
        self.core.active_binary().map(|_| P::LABEL.to_owned())
    }

    fn llm(&self) -> Option<Arc<dyn Llm>> {
        None
    }

    fn external_agent(&self) -> Option<Arc<dyn ExternalAgent>> {
        self.core.active_binary().map(|bin| {
            Arc::new(CliAgent::<P>::new(bin)) as Arc<dyn ExternalAgent>
        })
    }

    fn models(&self) -> Vec<ModelOption> {
        self.core.models(P::plan_models)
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
            let Some(bin) = self.core.active_binary() else {
                return Ok(false);
            };
            let models = P::discover_models(&bin).await?;
            Ok(self.core.update_discovered_models(models))
        })
    }
}

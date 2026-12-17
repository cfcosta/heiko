//! Host half for `heiko-antigravity`: detects the `agy` binary, discovers
//! models via `agy models`, fills `heiko.provider` with [`AntigravityAgent`],
//! and serves Models/Setup actions.

use std::{sync::Arc, time::Duration};

use heiko_agent::{external::ExternalAgent, plugin::Plugin};
use heiko_ai::llm::Llm;
use heiko_cli_agent::{
    config::{CliAct, CliData, CliSettings},
    process::{probe_binary, read_stdout},
    provider::CliProviderCore,
};
use heiko_ui_plugin::{
    HostHalf,
    PluginHost,
    PluginInfo,
    RunCtx,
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
    CLI_BINARY,
    LABEL,
    MODEL_PREFIX,
    parse_models_output,
    plan_models,
    runner::AntigravityAgent,
    ui::AntigravityUi,
};

/// Host half registered in `crates/heiko`.
#[derive(Debug, Clone, Copy, Default)]
pub struct AntigravityHost;

/// Live host state for `heiko-antigravity`.
pub struct Host {
    provider: Arc<AntigravityProvider>,
    cx: ScopedHostCx,
}

impl PluginHost for Host {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        let probe = probe_binary(CLI_BINARY, None).await;
        Ok(Self {
            provider: Arc::new(AntigravityProvider {
                core: CliProviderCore::new(probe),
            }),
            cx: cx.clone(),
        })
    }
}

impl Host {
    async fn refresh(&self) {
        let custom = self.provider.core.custom_binary();
        let probe = probe_binary(CLI_BINARY, custom.as_deref()).await;
        let discovered = if let Some(path) = &probe.path
            && probe.error.is_none()
        {
            match read_stdout(path, &["models"], Duration::from_secs(15)).await
            {
                Ok(out) => parse_models_output(&out),
                Err(_) => Vec::new(),
            }
        } else {
            Vec::new()
        };
        self.provider.core.update_probe(probe, custom, discovered);
        self.cx.refresh();
    }
}

impl HostHalf for AntigravityHost {
    type Plugin = AntigravityUi;
    type Host = Host;

    async fn agent_plugins(
        &self,
        _: &Host,
        _: &RunCtx,
        _: &CliSettings,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        Ok(Vec::new())
    }

    fn fill(&self, host: &Host, fills: &mut Fills) {
        fills.fill(&PROVIDER, host.provider.clone());
    }

    async fn resume(&self, host: &Host, _cx: &ScopedHostCx) {
        host.refresh().await;
    }

    async fn catalog(
        &self,
        host: &Host,
        _cx: &ScopedHostCx,
        _settings: &CliSettings,
    ) -> PluginInfo {
        provider_catalog_info(
            host.provider.is_ready(),
            "Runs agents through the Antigravity CLI and its native tools",
        )
    }

    async fn data(&self, host: &Host, _cx: &ScopedHostCx) -> CliData {
        host.provider.core.data(plan_models().len())
    }

    async fn act(
        &self,
        host: &Host,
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

struct AntigravityProvider {
    core: CliProviderCore,
}

impl Provider for AntigravityProvider {
    fn label(&self) -> Option<String> {
        self.core.active_binary().map(|_| LABEL.to_owned())
    }

    fn llm(&self) -> Option<Arc<dyn Llm>> {
        None
    }

    fn external_agent(&self) -> Option<Arc<dyn ExternalAgent>> {
        self.core.active_binary().map(|bin| {
            Arc::new(AntigravityAgent::new(bin)) as Arc<dyn ExternalAgent>
        })
    }

    fn models(&self) -> Vec<ModelOption> {
        self.core.models(plan_models)
    }

    fn owns_model(&self, model: &str) -> bool {
        model.starts_with(MODEL_PREFIX)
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
            let out =
                read_stdout(&bin, &["models"], Duration::from_secs(15)).await?;
            Ok(self
                .core
                .update_discovered_models(parse_models_output(&out)))
        })
    }
}

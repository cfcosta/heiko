//! Host half for `heiko-claude-code`: detects the `claude` binary, fills
//! `heiko.provider` with [`ClaudeCodeAgent`], and serves Models/Setup actions.

use std::sync::Arc;

use heiko_agent::{external::ExternalAgent, plugin::Plugin};
use heiko_ai::llm::Llm;
use heiko_cli_agent::{
    config::{CliAct, CliData, CliSettings},
    process::probe_binary,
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
        provider_catalog_info,
    },
    slots::Fills,
};
use serde_json::Value;

use crate::{
    CLI_BINARY,
    LABEL,
    MODEL_PREFIX,
    plan_models,
    runner::ClaudeCodeAgent,
    ui::ClaudeCodeUi,
};

/// Host half registered in `crates/heiko`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClaudeCodeHost;

/// Live host state for `heiko-claude-code`.
pub struct Host {
    provider: Arc<ClaudeCodeProvider>,
    cx: ScopedHostCx,
}

impl PluginHost for Host {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        let probe = probe_binary(CLI_BINARY, None).await;
        Ok(Self {
            provider: Arc::new(ClaudeCodeProvider {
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
        self.provider.core.update_probe(probe, custom, Vec::new());
        self.cx.refresh();
    }
}

impl HostHalf for ClaudeCodeHost {
    type Plugin = ClaudeCodeUi;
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
            "Runs agents through the Claude Code CLI and its native tools",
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

struct ClaudeCodeProvider {
    core: CliProviderCore,
}

impl Provider for ClaudeCodeProvider {
    fn label(&self) -> Option<String> {
        self.core.active_binary().map(|_| LABEL.to_owned())
    }

    fn llm(&self) -> Option<Arc<dyn Llm>> {
        None
    }

    fn external_agent(&self) -> Option<Arc<dyn ExternalAgent>> {
        self.core.active_binary().map(|bin| {
            Arc::new(ClaudeCodeAgent::new(bin)) as Arc<dyn ExternalAgent>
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
}

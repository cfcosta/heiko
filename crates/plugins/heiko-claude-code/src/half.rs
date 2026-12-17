//! Host half for `heiko-claude-code`: detects the `claude` binary, fills
//! `heiko.provider` with [`ClaudeCodeAgent`], and serves Models/Setup actions.

use std::{
    path::PathBuf,
    sync::{Arc, RwLock},
};

use heiko_agent::{external::ExternalAgent, plugin::Plugin};
use heiko_ai::llm::Llm;
use heiko_cli_agent::{
    config::{CliAct, CliData, CliSettings},
    process::{BinaryProbe, probe_binary},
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

#[derive(Debug, Clone)]
struct SharedState {
    probe: BinaryProbe,
    enabled: bool,
    custom_binary: Option<String>,
}

impl Default for SharedState {
    fn default() -> Self {
        Self {
            probe: BinaryProbe::default(),
            enabled: true,
            custom_binary: None,
        }
    }
}

/// Live host state for `heiko-claude-code`.
pub struct Host {
    provider: Arc<ClaudeCodeProvider>,
    cx: ScopedHostCx,
}

impl PluginHost for Host {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        let probe = probe_binary(CLI_BINARY, None).await;
        let state = SharedState {
            probe,
            enabled: true,
            custom_binary: None,
        };
        Ok(Self {
            provider: Arc::new(ClaudeCodeProvider {
                state: RwLock::new(state),
            }),
            cx: cx.clone(),
        })
    }
}

impl Host {
    async fn refresh(&self, custom_binary: Option<String>) {
        let probe = probe_binary(CLI_BINARY, custom_binary.as_deref()).await;
        {
            let mut guard = self.provider.state.write().expect("not poisoned");
            guard.probe = probe;
            guard.custom_binary = custom_binary;
        }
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
        let custom = host
            .provider
            .state
            .read()
            .expect("not poisoned")
            .custom_binary
            .clone();
        host.refresh(custom).await;
    }

    async fn catalog(
        &self,
        host: &Host,
        _cx: &ScopedHostCx,
        settings: &CliSettings,
    ) -> PluginInfo {
        let ready = host.provider.is_ready() && settings.enabled;
        provider_catalog_info(
            ready,
            "Runs agents through the Claude Code CLI and its native tools",
        )
    }

    async fn data(&self, host: &Host, _cx: &ScopedHostCx) -> CliData {
        let guard = host.provider.state.read().expect("not poisoned");
        let available =
            guard.probe.path.is_some() && guard.probe.error.is_none();
        CliData {
            available,
            binary_path: guard
                .probe
                .path
                .as_ref()
                .map(|p| p.display().to_string()),
            version: guard.probe.version.clone(),
            model_count: if available && guard.enabled {
                plan_models().len()
            } else {
                0
            },
            error: guard.probe.error.clone(),
            enabled: guard.enabled,
        }
    }

    async fn act(
        &self,
        host: &Host,
        action: Value,
        _cx: &ScopedHostCx,
    ) -> anyhow::Result<Option<Value>> {
        match serde_json::from_value::<CliAct>(action)? {
            CliAct::Refresh => {
                let custom = host
                    .provider
                    .state
                    .read()
                    .expect("not poisoned")
                    .custom_binary
                    .clone();
                host.refresh(custom).await;
            }
            CliAct::SetEnabled { enabled } => {
                {
                    let mut guard =
                        host.provider.state.write().expect("not poisoned");
                    guard.enabled = enabled;
                }
                host.cx.refresh();
            }
        }
        Ok(None)
    }
}

struct ClaudeCodeProvider {
    state: RwLock<SharedState>,
}

impl ClaudeCodeProvider {
    fn active_binary(&self) -> Option<PathBuf> {
        let guard = self.state.read().expect("not poisoned");
        if !guard.enabled || guard.probe.error.is_some() {
            return None;
        }
        guard.probe.path.clone()
    }
}

impl Provider for ClaudeCodeProvider {
    fn label(&self) -> Option<String> {
        self.active_binary().map(|_| LABEL.to_owned())
    }

    fn llm(&self) -> Option<Arc<dyn Llm>> {
        None
    }

    fn external_agent(&self) -> Option<Arc<dyn ExternalAgent>> {
        self.active_binary().map(|bin| {
            Arc::new(ClaudeCodeAgent::new(bin)) as Arc<dyn ExternalAgent>
        })
    }

    fn models(&self) -> Vec<ModelOption> {
        if self.active_binary().is_some() {
            plan_models()
        } else {
            Vec::new()
        }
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

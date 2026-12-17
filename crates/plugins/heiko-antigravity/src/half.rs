//! Host half for `heiko-antigravity`: detects the `agy` binary, discovers
//! models via `agy models`, fills `heiko.provider` with [`AntigravityAgent`],
//! and serves Models/Setup actions.

use std::{
    path::PathBuf,
    sync::{Arc, RwLock},
    time::Duration,
};

use heiko_agent::{external::ExternalAgent, plugin::Plugin};
use heiko_ai::llm::Llm;
use heiko_cli_agent::{
    config::{CliAct, CliData, CliSettings},
    process::{BinaryProbe, probe_binary, read_stdout},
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

#[derive(Debug, Clone)]
struct SharedState {
    probe: BinaryProbe,
    discovered_models: Vec<ModelOption>,
    enabled: bool,
    custom_binary: Option<String>,
}

impl Default for SharedState {
    fn default() -> Self {
        Self {
            probe: BinaryProbe::default(),
            discovered_models: Vec::new(),
            enabled: true,
            custom_binary: None,
        }
    }
}

/// Live host state for `heiko-antigravity`.
pub struct Host {
    provider: Arc<AntigravityProvider>,
    cx: ScopedHostCx,
}

impl PluginHost for Host {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        let probe = probe_binary(CLI_BINARY, None).await;
        let state = SharedState {
            probe,
            discovered_models: Vec::new(),
            enabled: true,
            custom_binary: None,
        };
        Ok(Self {
            provider: Arc::new(AntigravityProvider {
                state: RwLock::new(state),
            }),
            cx: cx.clone(),
        })
    }
}

impl Host {
    async fn refresh(&self, custom_binary: Option<String>) {
        let probe = probe_binary(CLI_BINARY, custom_binary.as_deref()).await;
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
        {
            let mut guard = self.provider.state.write().expect("not poisoned");
            guard.probe = probe;
            guard.custom_binary = custom_binary;
            if !discovered.is_empty() {
                guard.discovered_models = discovered;
            }
        }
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
            "Runs agents through the Antigravity CLI and its native tools",
        )
    }

    async fn data(&self, host: &Host, _cx: &ScopedHostCx) -> CliData {
        let guard = host.provider.state.read().expect("not poisoned");
        let available =
            guard.probe.path.is_some() && guard.probe.error.is_none();
        let count = if !available || !guard.enabled {
            0
        } else if !guard.discovered_models.is_empty() {
            guard.discovered_models.len()
        } else {
            plan_models().len()
        };
        CliData {
            available,
            binary_path: guard
                .probe
                .path
                .as_ref()
                .map(|p| p.display().to_string()),
            version: guard.probe.version.clone(),
            model_count: count,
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

struct AntigravityProvider {
    state: RwLock<SharedState>,
}

impl AntigravityProvider {
    fn active_binary(&self) -> Option<PathBuf> {
        let guard = self.state.read().expect("not poisoned");
        if !guard.enabled || guard.probe.error.is_some() {
            return None;
        }
        guard.probe.path.clone()
    }
}

impl Provider for AntigravityProvider {
    fn label(&self) -> Option<String> {
        self.active_binary().map(|_| LABEL.to_owned())
    }

    fn llm(&self) -> Option<Arc<dyn Llm>> {
        None
    }

    fn external_agent(&self) -> Option<Arc<dyn ExternalAgent>> {
        self.active_binary().map(|bin| {
            Arc::new(AntigravityAgent::new(bin)) as Arc<dyn ExternalAgent>
        })
    }

    fn models(&self) -> Vec<ModelOption> {
        let guard = self.state.read().expect("not poisoned");
        if !guard.enabled
            || guard.probe.path.is_none()
            || guard.probe.error.is_some()
        {
            return Vec::new();
        }
        if !guard.discovered_models.is_empty() {
            guard.discovered_models.clone()
        } else {
            plan_models()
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

    fn sync_models<'a>(
        &'a self,
        _saved_model_ids: &'a [String],
    ) -> SyncModels<'a> {
        Box::pin(async move {
            let Some(bin) = self.active_binary() else {
                return Ok(false);
            };
            let out =
                read_stdout(&bin, &["models"], Duration::from_secs(15)).await?;
            let parsed = parse_models_output(&out);
            if parsed.is_empty() {
                return Ok(false);
            }
            let mut guard = self.state.write().expect("not poisoned");
            let changed = guard.discovered_models != parsed;
            guard.discovered_models = parsed;
            Ok(changed)
        })
    }
}

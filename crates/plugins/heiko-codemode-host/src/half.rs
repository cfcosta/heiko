//! heiko-codemode's host half (ADR 0030).

use std::sync::Arc;

use heiko_agent::plugin::Plugin;
use heiko_codemode::{CodemodeUi, ui::description};
use heiko_decide::Decider;
use heiko_ui_plugin::{
    HostHalf,
    PluginInfo,
    RunCtx,
    ScopedHostCx,
    WorkspaceDir,
};

/// Read/search workspace tools kept declared as top-level JSON tools on
/// [`heiko_ui_plugin::provider::ModelTier::Fast`] runs so smaller models
/// do not have to write Luau `codemode` scripts for simple lookups.
pub const FAST_TIER_DIRECT_TOOLS: [&str; 4] = ["read", "grep", "find", "ls"];

/// heiko-codemode on the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct CodemodeHost;

impl HostHalf for CodemodeHost {
    type Plugin = CodemodeUi;
    type Host = ();

    /// The `codemode` tool, asking the run's metered decider when there is a
    /// key; without one, scripts run and `decide` is nil.
    async fn agent_plugins(
        &self,
        _host: &(),
        run: &RunCtx,
        _settings: &(),
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        if run.is_external_agent() {
            return Ok(Vec::new());
        }
        let decide = run.services.get::<Arc<dyn Decider>>().cloned();
        let artifacts =
            if let Some(bytes) = run.services.get::<heiko_artifacts::Bytes>() {
                bytes.clone()
            } else {
                let artifacts_dir = run.home().dir.join("artifacts");
                tokio::task::spawn_blocking(move || {
                    heiko_artifacts::Bytes::new(
                        artifacts_dir,
                        heiko_artifacts::Quotas::default(),
                    )
                })
                .await??
            };
        let mut codemode =
            crate::Codemode::new(decide).with_artifacts(artifacts);
        if let Some(dir) = run.services.get::<WorkspaceDir>() {
            codemode = codemode.with_workspace(dir.0.clone());
        }
        if let Some(reader) = run
            .services
            .get::<Arc<dyn heiko_ui_plugin::vcs::RepoTreeReader>>()
        {
            codemode = codemode.with_repo_tree(reader.clone());
        }
        if let Some(fast_model) = run
            .services
            .get::<heiko_ui_plugin::Model>()
            .and_then(|model| {
                model
                    .models()
                    .into_iter()
                    .find(|option| {
                        option.tier
                            == Some(heiko_ui_plugin::provider::ModelTier::Fast)
                    })
                    .map(|option| option.id)
            })
        {
            codemode = codemode.with_fast_model(fast_model);
        }
        if run.tier == Some(heiko_ui_plugin::provider::ModelTier::Fast) {
            codemode = codemode.with_direct_tools(FAST_TIER_DIRECT_TOOLS);
        }
        Ok(vec![Box::new(codemode)])
    }

    async fn catalog(
        &self,
        _host: &(),
        cx: &ScopedHostCx,
        _settings: &(),
    ) -> PluginInfo {
        let decide = cx.services.get::<Arc<dyn Decider>>().is_some();
        PluginInfo {
            description: description(decide),
            page: None,
            ..Default::default()
        }
    }
}

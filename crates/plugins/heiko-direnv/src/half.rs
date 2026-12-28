//! heiko-direnv's host half (ADR 0030).

use heiko_agent::plugin::Plugin;
use heiko_ui_plugin::{HostHalf, PluginInfo, RepoCtx, RunCtx, ScopedHostCx};
use serde_json::Value;

use crate::{Act, Data, DirenvUi, Settings, host::Host};

/// heiko-direnv on the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct DirenvHost;

impl HostHalf for DirenvHost {
    type Plugin = DirenvUi;
    type Host = Host;

    /// Apply the checkout's environment to its session.
    async fn agent_plugins(
        &self,
        host: &Host,
        run: &RunCtx,
        _settings: &Settings,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        let Some(heiko_ui_plugin::RunCommands::Through(_)) = run.services.get()
        else {
            return Ok(Vec::new());
        };
        if !host.installed() {
            return Ok(Vec::new());
        }
        let Some(home) = run.checkout.as_ref() else {
            return Ok(Vec::new());
        };
        let Some(dir) = run.services.get::<heiko_ui_plugin::WorkspaceDir>()
        else {
            return Ok(Vec::new());
        };
        Ok(vec![Box::new(host.plugin(home, dir.0.clone()))])
    }

    async fn launcher(
        &self,
        host: &Host,
        repo: &RepoCtx,
        _settings: &Settings,
    ) -> Option<std::sync::Arc<dyn heiko_agent::launch::Launcher>> {
        host.launcher(repo).await
    }

    async fn catalog(
        &self,
        host: &Host,
        cx: &ScopedHostCx,
        settings: &Settings,
    ) -> PluginInfo {
        host.know_all(&cx.repos).await;
        let on = settings.repos.values().filter(|on| **on).count();
        PluginInfo {
            group: heiko_ui_plugin::Group::Environment,
            note: (on > 0).then(|| {
                heiko_ui_plugin::Note::new(
                    format!("on in {on}"),
                    heiko_ui_data::theme::Tone::Quiet,
                )
            }),
            description: "Loads each repository's direnv environment for \
                          agent shell commands once allowed."
                .into(),
            page: None,
            ..Default::default()
        }
    }

    async fn data(&self, host: &Host, cx: &ScopedHostCx) -> Data {
        Data {
            direnv: host.installed(),
            repos: cx
                .repos
                .iter()
                .map(|repo| crate::Repository {
                    id: repo.id.clone(),
                    name: repo.name.clone(),
                })
                .collect(),
        }
    }

    async fn act(
        &self,
        host: &Host,
        action: Value,
        cx: &ScopedHostCx,
    ) -> anyhow::Result<Option<Value>> {
        let act: Act = serde_json::from_value(action)?;
        match act {
            Act::Decide { repo, load } => {
                let context =
                    cx.repos.iter().find(|r| r.id == repo).ok_or_else(
                        || anyhow::anyhow!("unknown repository {repo}"),
                    )?;
                host.know(context).await;
                host.decide(&repo, load).await?;
            }
            Act::Answer { review, load } => host.answer(&review, load).await?,
            Act::Reload { run } => host.reload(&run)?,
        }
        Ok(None)
    }

    async fn workspace_closed(
        &self,
        host: &Host,
        _repo: &RepoCtx,
        dir: &std::path::Path,
    ) {
        host.forget_workspace(dir);
    }
}

//! heiko-direnv's host half (ADR 0030).

use heiko_agent::plugin::Plugin;
use heiko_ui_plugin::{
    HostHalf,
    PluginInfo,
    ProjectCtx,
    RepoCtx,
    RunCtx,
    ScopedHostCx,
};
use serde_json::Value;

use crate::{Act, DirenvUi, ProjectData, Settings, host::Host};

/// heiko-direnv on the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct DirenvHost;

impl HostHalf for DirenvHost {
    type Plugin = DirenvUi;
    type Host = Host;

    /// The run hears of its workspace's environment: that of its
    /// repository's mount, which holds the `.envrc`, in a project
    /// workspace that mounts it (ADR 0076). A sub-agent's commands go
    /// through it too, but no one sees the sub-agent's cards.
    async fn agent_plugins(
        &self,
        host: &Host,
        run: &RunCtx,
        _settings: &Settings,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        if !host.installed()
            || run.kind == heiko_ui_plugin::RunKind::SubAgent
            || run.repos.is_empty()
        {
            return Ok(Vec::new());
        }
        let home = run.home();
        let mounted = run
            .services
            .get::<heiko_ui_plugin::RunRepos>()
            .and_then(|repos| repos.get(&home.name))
            .map(|repo| repo.dir);
        let dir = mounted.or_else(|| {
            run.services
                .get::<heiko_ui_plugin::WorkspaceDir>()
                .map(|dir| dir.0.clone())
        });
        Ok(dir
            .map(|dir| Box::new(host.plugin(home, dir)) as Box<dyn Plugin>)
            .into_iter()
            .collect())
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

    async fn project_data(
        &self,
        host: &Host,
        project: &ProjectCtx,
        _cx: &ScopedHostCx,
    ) -> ProjectData {
        host.project_data(project).await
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
                if let Some(repo_ctx) = cx.repo(&repo) {
                    host.know(repo_ctx).await;
                }
                host.decide(&repo, load).await?;
            }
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

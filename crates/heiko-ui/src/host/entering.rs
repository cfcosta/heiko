//! Project workspaces for runs (ADR 0076): every repository of a project is
//! mounted side-by-side under `<runs>/<workspace>/<repo-name>/` (even for a
//! 1-repo project), and a 0-repo project gets a plain workspace directory
//! with no VCS plugins.

use std::path::{Path, PathBuf};

use heiko_agent::plugin::Plugin;
use heiko_ui_plugin::{
    RunRepos,
    TurnHooks,
    registry::HostFuture,
    vcs::RunWorkspace,
};

use super::*;

/// A directory needs no repository, workspace adapter, or lifecycle lock.
pub(super) enum Target {
    Agent(heiko_ui_plugin::agents::Acting),
    Directory(heiko_ui_plugin::ProjectCtx),
    Checkout {
        repo: RepoSlot,
        others: Vec<RepoSlot>,
    },
}

pub(super) struct Built {
    pub(super) agent: Agent,
    pub(super) run: heiko_ui_plugin::RunCtx,
    pub(super) registered: hosted::Registered,
    pub(super) workspace: String,
    pub(super) issue: Option<String>,
    pub(super) window: Option<u64>,
    pub(super) permit: Option<tokio::sync::OwnedMutexGuard<()>>,
}

/// Resources granted to this session. A directory has no VCS hooks or
/// repository launcher. Its files and artifacts are still persistent.
pub(super) struct Resources {
    pub(super) dir: PathBuf,
    pub(super) services: Services,
    pub(super) plugins: Vec<Box<dyn Plugin>>,
    pub(super) permit: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Target {
    /// Bind the inbox to its persisted owner before sending anything
    /// to the model, history or connected clients.
    pub(super) fn deliver(
        &mut self,
        actor: heiko_ui_plugin::agents::Actor,
    ) -> anyhow::Result<()> {
        match self {
            Self::Agent(acting) if acting.profile.id == actor.id => {
                acting.via = actor.via;
                Ok(())
            }
            _ => anyhow::bail!("Inbox and session have different owners"),
        }
    }

    pub(super) async fn open(
        &self,
        host: &Host,
        name: &str,
    ) -> anyhow::Result<Resources> {
        let dir = host.runs_dir().join(name);
        let Self::Checkout { repo, others } = self else {
            tokio::fs::create_dir_all(&dir).await?;
            let services = Services::default()
                .offer(names::RUN_COMMANDS, heiko_ui_plugin::RunCommands::Off);
            let services = match self {
                Self::Agent(acting) => {
                    let access = host
                        .provided(Services::default())
                        .get::<Arc<dyn heiko_ui_plugin::agents::AgentsControl>>(
                        )
                        .and_then(|control| {
                            control.server_access(acting.profile.id)
                        })
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "Unknown agent {}",
                                acting.profile.id
                            )
                        })?;
                    services
                        .offer(names::ACTOR, acting.clone())
                        .offer(names::AGENT_SERVERS, access)
                }
                _ => services,
            };
            return Ok(Resources {
                dir,
                services,
                plugins: Vec::new(),
                permit: None,
            });
        };
        let permit = host.repo_state(&repo.id).lock_lifecycle_owned().await;
        let name = name.to_owned();
        let mut services = Services::default();
        let repository = repo.repository().await?;
        let home_ws = repository.run_workspace(name.clone()).await?;
        home_ws.set_home_name(&repo.name);
        let mut mounted = vec![(host.repo_ctx(repo), home_ws.dir())];
        let mut mounts = vec![(repo.name.clone(), home_ws.dir())];
        for other in others {
            let entered = other
                .repository()
                .await?
                .run_workspace(name.clone())
                .await?;
            home_ws
                .enter(&other.id.0, &other.name, entered.clone())
                .await?;
            mounted.push((host.repo_ctx(other), entered.dir()));
            mounts.push((other.name.clone(), entered.dir()));
        }
        let home_dir = home_ws.dir();
        let workspace: Arc<dyn RunWorkspace> = {
            let root = dir.clone();
            Arc::new(ProjectWorkspace::new(root, home_ws, &mounts)?)
        };
        host.attach_keep_push_commit_hook(name.clone(), workspace.as_ref());
        let commands = match host.launcher_of(repo).await {
            // A command at the project workspace's root starts as one in
            // its first repository's mount would (ADR 0076).
            Some(launcher) => {
                if let Some(repo_launcher) =
                    host.repo_launcher(repo, launcher.clone()).await
                {
                    services =
                        services.offer(names::REPO_LAUNCHER, repo_launcher);
                }
                heiko_ui_plugin::RunCommands::Through(Arc::new(
                    MountedLauncher {
                        inner: launcher,
                        root: workspace.dir(),
                        home: home_dir,
                    },
                ))
            }
            None => heiko_ui_plugin::RunCommands::Direct,
        };
        // What a run's workspace offers its plugins: the turn hooks, its
        // directory, how its commands start, and what wakes it.
        let repos = heiko_ui_plugin::RunRepos::mounted(mounted);
        services = services
            .offer(names::TURN_HOOKS, workspace.turns())
            .offer(names::RUN_REPOS, repos)
            .offer(names::RUN_COMMANDS, commands);
        if let Some(source) = workspace.tree_source() {
            services = services.offer(names::REPO_TREE, source);
        }

        Ok(Resources {
            dir,
            services,
            plugins: workspace.agent_plugins(),
            permit: Some(permit),
        })
    }
}

pub(super) fn mount_repo(
    root: &Path,
    name: &str,
    target: &Path,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(root)?;
    let link = root.join(name);
    if link.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&link);
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, &link)?;
    Ok(())
}

/// Wraps an inner VCS [`RunWorkspace`] so [`RunWorkspace::dir`] is the
/// uniform project workspace root `<runs>/<ws-name>/` containing
/// `<repo-name>/` symlinks for every mounted repository (ADR 0076).
pub(super) struct ProjectWorkspace {
    dir: PathBuf,
    inner: Arc<dyn RunWorkspace>,
}

impl ProjectWorkspace {
    pub(super) fn new(
        dir: PathBuf,
        inner: Arc<dyn RunWorkspace>,
        mounts: &[(String, PathBuf)],
    ) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        for (name, target) in mounts {
            mount_repo(&dir, name, target)?;
        }
        Ok(Self { dir, inner })
    }
}

impl RunWorkspace for ProjectWorkspace {
    fn tree_source(
        &self,
    ) -> Option<Arc<dyn heiko_ui_plugin::vcs::RepoTreeSource>> {
        self.inner.tree_source()
    }

    fn name(&self) -> &str {
        self.inner.name()
    }

    fn dir(&self) -> PathBuf {
        self.dir.clone()
    }

    fn turns(&self) -> TurnHooks {
        self.inner.turns()
    }

    fn agent_plugins(&self) -> Vec<Box<dyn Plugin>> {
        self.inner.agent_plugins()
    }

    fn enter<'a>(
        &'a self,
        repo: &'a str,
        name: &'a str,
        other: Arc<dyn RunWorkspace>,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        let root = self.dir.clone();
        let target = other.dir();
        let name_owned = name.to_owned();
        Box::pin(async move {
            mount_repo(&root, &name_owned, &target)?;
            self.inner.enter(repo, name, other).await
        })
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self.inner.as_any()
    }

    fn conflicts(&self) -> HostFuture<'_, anyhow::Result<Vec<String>>> {
        self.inner.conflicts()
    }
}

/// A launcher for a run in a project workspace (ADR 0076): a command
/// asked to start at the workspace's root starts as one in the mount of
/// its first repository would, so that repository's environment holds
/// there as it did when the run worked in the repository itself.
pub(super) struct MountedLauncher {
    pub(super) inner: Arc<dyn heiko_agent::launch::Launcher>,
    pub(super) root: PathBuf,
    pub(super) home: PathBuf,
}

#[async_trait]
impl heiko_agent::launch::Launcher for MountedLauncher {
    async fn launch(&self, dir: &Path) -> heiko_agent::launch::Launch {
        let dir = if dir == self.root {
            self.home.as_path()
        } else {
            dir
        };
        self.inner.launch(dir).await
    }
}

pub(super) fn project_note(repos: &RunRepos) -> Option<String> {
    let all = repos.all();
    if all.is_empty() {
        return None;
    }
    let names: Vec<String> = all
        .iter()
        .map(|entry| format!("`{}/`", entry.repo.name))
        .collect();
    Some(format!(
        "This project's repositories are mounted in your working directory \
         as subdirectories: {}. You can read and edit files across all of \
         them directly.",
        names.join(", "),
    ))
}

impl Host {
    /// All other listed repositories of `home`'s project (mounted
    /// automatically beside `home` per ADR 0076).
    pub(super) async fn others_of(
        &self,
        run: &RunId,
        home: &RepoSlot,
    ) -> Vec<RepoSlot> {
        let mut names: Vec<String> = self
            .project_ctx_of(home)
            .repos
            .into_iter()
            .filter(|repo| repo.id != home.id)
            .map(|repo| repo.name)
            .collect();
        if let Some(start) = stored_start(&self.store, &run.0).await {
            for id in start.repos.iter().skip(1) {
                if let Some(name) = self.name_of(id)
                    && name != home.name
                    && !names.contains(&name)
                {
                    names.push(name);
                }
            }
        }
        names
            .iter()
            .filter(|name| **name != home.name)
            .filter_map(|name| self.slot(name))
            .collect()
    }

    /// Every repository `run` works in, its first repo first, by id.
    pub async fn repos_of(&self, run: &RunId) -> anyhow::Result<Vec<RepoId>> {
        if let Ok(home) = self.slot_of_run(run).await {
            let others = self.others_of(run, &home).await;
            return Ok(std::iter::once(home.id)
                .chain(others.into_iter().map(|other| other.id))
                .collect());
        }
        Ok(stored_start(&self.store, &run.0)
            .await
            .map(|start| start.repos)
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::agents::{Actor, AgentId, Hop, Identity};

    use super::Target;

    #[test]
    fn a_delivery_cannot_borrow_another_sessions_identity() {
        let owner = AgentId::allocate();
        let mut target = Target::Agent(
            Identity {
                id: owner,
                name: "review".to_owned().try_into().unwrap(),
                purpose: "Review changes".to_owned().try_into().unwrap(),
                servers: Default::default(),
            }
            .into(),
        );
        let expected = Actor {
            id: owner,
            via: Some(Hop::FIRST),
        };
        target.deliver(expected).unwrap();
        assert!(target.deliver(Actor::direct(AgentId::allocate())).is_err());
        let Target::Agent(acting) = target else {
            unreachable!()
        };
        assert_eq!(acting.actor(), expected);
    }
}

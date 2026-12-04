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
    vcs::{ChildWorkspace, RunWorkspace},
};

use super::*;

/// What the host keeps of a run it built: its workspace and the repositories
/// its tools reach.
#[allow(dead_code)]
pub(super) struct Working {
    pub(super) home: Arc<dyn RunWorkspace>,
    pub(super) repos: RunRepos,
}

/// A run's agent as [`Host::agent_for_run`] built it.
pub(super) struct Built {
    pub(super) agent: Agent,
    /// The name of its workspace, the same in each repository.
    pub(super) workspace: String,
    pub(super) working: Working,
    /// The other repositories it works in, by name.
    pub(super) others: Vec<String>,
}

/// What [`Host::track`] keeps of a [`Built`] run once it started.
pub(super) struct Tracked {
    pub(super) workspace: String,
    pub(super) working: Working,
    pub(super) others: Vec<String>,
}

impl Built {
    pub(super) fn tracked(self) -> Tracked {
        Tracked {
            workspace: self.workspace,
            working: self.working,
            others: self.others,
        }
    }
}

/// Ensures `root` exists and mounts `target` at `<root>/<name>` via a
/// symlink (replacing any stale symlink of the same name).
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

    fn fork_child(
        &self,
        name: String,
    ) -> HostFuture<'_, Result<ChildWorkspace, String>> {
        self.inner.fork_child(name)
    }

    fn unlandable(&self) -> HostFuture<'_, Option<String>> {
        self.inner.unlandable()
    }

    fn keep_work<'a>(
        &'a self,
        run: &'a RunId,
        base: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>> {
        self.inner.keep_work(run, base)
    }

    fn drop_work<'a>(
        &'a self,
        run: &'a RunId,
        base: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        self.inner.drop_work(run, base)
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

/// A plain directory workspace for a 0-repository project (ADR 0076):
/// no VCS plugins, no conflicts, no landing.
pub(super) struct PlainWorkspace {
    name: String,
    dir: PathBuf,
    runs_root: PathBuf,
    turns: TurnHooks,
}

impl PlainWorkspace {
    pub(super) fn new(
        runs_root: PathBuf,
        name: String,
    ) -> anyhow::Result<Self> {
        let dir = runs_root.join(&name);
        std::fs::create_dir_all(&dir)?;
        Ok(Self {
            name,
            dir,
            runs_root,
            turns: TurnHooks::default(),
        })
    }
}

impl RunWorkspace for PlainWorkspace {
    fn name(&self) -> &str {
        &self.name
    }

    fn dir(&self) -> PathBuf {
        self.dir.clone()
    }

    fn turns(&self) -> TurnHooks {
        self.turns.clone()
    }

    fn agent_plugins(&self) -> Vec<Box<dyn Plugin>> {
        Vec::new()
    }

    fn enter<'a>(
        &'a self,
        _repo: &'a str,
        _name: &'a str,
        _other: Arc<dyn RunWorkspace>,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn conflicts(&self) -> HostFuture<'_, anyhow::Result<Vec<String>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn fork_child(
        &self,
        name: String,
    ) -> HostFuture<'_, Result<ChildWorkspace, String>> {
        let runs_root = self.runs_root.clone();
        Box::pin(async move {
            let child = PlainWorkspace::new(runs_root, name.clone())
                .map_err(|error| error.to_string())?;
            Ok(ChildWorkspace {
                workspace: Arc::new(child),
                base: String::new(),
            })
        })
    }

    fn unlandable(&self) -> HostFuture<'_, Option<String>> {
        Box::pin(async { None })
    }

    fn keep_work<'a>(
        &'a self,
        _run: &'a RunId,
        _base: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn drop_work<'a>(
        &'a self,
        _run: &'a RunId,
        _base: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// What a run in a project with repositories is told before its first
/// message: every repository of the project is mounted as a subdirectory.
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

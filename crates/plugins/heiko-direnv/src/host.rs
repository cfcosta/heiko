//! The host half: what the person allowed, each workspace's environment
//! as it loads, and the launcher commands start through.
//!
//! One [`Host`] serves every repository. Each workspace a run works in
//! is looked at once: without an `.envrc` (or without direnv) nothing
//! happens; with one, the person is asked, once per repository, then
//! `direnv export json` loads it in the background. A command waits in
//! [`Launcher::launch`] until the workspace settles, then starts through
//! `direnv exec` when it loaded.
//!
//! Each change of a workspace reaches the runs working in it as a
//! [`Record`], stored with the run and pushed to the interface at once
//! (`ScopedHostCx::publish`): no run event flows while a command waits.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use heiko_agent::{
    event::RunEvent,
    launch::{Launch, Launcher},
    plugin::{Plugin, PluginCtx, PluginError, PluginRun, RunPlan},
    tool::RunId,
};
use heiko_ui_plugin::{PluginHost, RepoCtx, RepoId, ScopedHostCx};
use serde_json::Value;
use tokio::sync::watch;

use crate::{
    NAME,
    Record,
    Review,
    Settings,
    launch::{Direnv, Status},
};

/// The file direnv loads.
pub const ENVRC: &str = ".envrc";

/// How much of an `.envrc` the question shows.
const ENVRC_SHOWN: usize = 4096;

/// How many of direnv's last lines a failure shows.
const OUTPUT_LINES: usize = 12;

/// heiko-direnv on the host: shared by every repository and run.
#[derive(Clone)]
pub struct Host(Arc<Inner>);

struct Inner {
    /// None when direnv is not installed: the plugin is off.
    direnv: Option<Direnv>,
    cx: ScopedHostCx,
    /// Serialize settings changes and writes to the shared direnv.toml.
    grants: tokio::sync::Mutex<Grants>,
    workspaces: Mutex<HashMap<PathBuf, Workspace>>,
    /// Records to store with runs, in order, on a thread of their own.
    records: tokio::sync::mpsc::UnboundedSender<(RunId, Record)>,
}

struct Grants {
    allowed: BTreeMap<RepoId, bool>,
    roots: BTreeMap<RepoId, PathBuf>,
}

struct Workspace {
    repo: RepoId,
    phase: watch::Sender<Phase>,
    runs: Vec<RunId>,
}

enum Phase {
    Absent,
    Asking(String),
    Off,
    Loading {
        job: Job,
        since: u64,
        again: AtomicBool,
    },
    Finished(Outcome),
}

enum Outcome {
    Ready,
    Denied,
    Failed { status: String, output: String },
}

/// Forgetting the workspace or revoking its grant drops its only job.
struct Job(tokio::task::JoinHandle<()>);
impl Drop for Job {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Phase {
    fn status(&self) -> Status {
        match self {
            Self::Absent => Status::Absent,
            Self::Off => Status::Off,
            Self::Asking(_) => Status::Asking,
            Self::Loading { .. } => Status::Loading,
            Self::Finished(Outcome::Ready) => Status::Ready,
            Self::Finished(Outcome::Denied) => Status::Denied,
            Self::Finished(Outcome::Failed { status, output }) => {
                Status::Failed {
                    status: status.clone(),
                    output: output.clone(),
                }
            }
        }
    }

    fn record(&self, repo: &RepoId) -> Option<Record> {
        Some(match self {
            Self::Absent => return None,
            Self::Asking(envrc) => Record::Asked {
                repo: repo.to_owned(),
                envrc: envrc.clone(),
            },
            Self::Loading { since, .. } => Record::Loading { since: *since },
            Self::Off => Record::Off,
            Self::Finished(Outcome::Ready) => Record::Loaded,
            Self::Finished(Outcome::Denied) => Record::Denied,
            Self::Finished(Outcome::Failed { status, output }) => {
                Record::Failed {
                    status: status.clone(),
                    output: output.clone(),
                }
            }
        })
    }
}

/// Trailing-slash directory prefix for `direnv.toml`'s `[whitelist] prefix`
/// so allowing `<workspace>/app/` never matches a sibling
/// `<workspace>/app-admin/.envrc` in `direnv`'s string-prefix check.
fn dir_prefix(path: &Path) -> PathBuf {
    path.join("")
}

impl PluginHost for Host {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        let dir = cx.plugin_dir(NAME);
        let direnv = tokio::task::spawn_blocking(move || Direnv::find(&dir))
            .await
            .map_err(anyhow::Error::from)?;
        Ok(Self::with_direnv(cx, direnv).await)
    }
}

impl Host {
    /// Drops cached direnv state for a closed workspace directory so
    /// `workspaces` does not grow without bound.
    pub fn forget_workspace(&self, dir: &Path) {
        if let Some(workspace) =
            self.0.workspaces.lock().expect("not poisoned").remove(dir)
        {
            // Receivers may outlive the sender. Drop the job now and wake
            // waiting commands without giving them a stale prefix.
            workspace.phase.send_replace(Phase::Absent);
        }
    }

    /// A host running `direnv` (none: the plugin is off), for tests and
    /// for [`PluginHost::new`].
    pub async fn with_direnv(
        cx: &ScopedHostCx,
        direnv: Option<Direnv>,
    ) -> Self {
        let settings: Settings = cx.settings(NAME);
        let (records, mut receive) =
            tokio::sync::mpsc::unbounded_channel::<(RunId, Record)>();
        let publisher = cx.clone();
        cx.runtime.spawn(async move {
            while let Some((run, record)) = receive.recv().await {
                let body =
                    serde_json::to_value(&record).expect("a record serializes");
                if let Err(error) = publisher.publish(&run, &body).await {
                    eprintln!("{NAME}: cannot store a record: {error:#}");
                }
            }
        });
        let inner = Inner {
            direnv,
            cx: cx.clone(),
            grants: tokio::sync::Mutex::new(Grants {
                allowed: settings.repos,
                roots: cx
                    .repos
                    .iter()
                    .map(|repo| (repo.id.clone(), dir_prefix(&repo.dir)))
                    .collect(),
            }),
            workspaces: Mutex::default(),
            records,
        };
        let host = Self(Arc::new(inner));
        host.0.write_config(&*host.0.grants.lock().await).await;
        host
    }

    /// Whether direnv is installed.
    pub fn installed(&self) -> bool {
        self.0.direnv.is_some()
    }

    /// Refreshes the checkout prefix when the repository moves.
    pub async fn know(&self, repo: &RepoCtx) {
        self.0.know(repo).await;
    }

    /// Registers or refreshes all `repos`' workspace roots, rewriting
    /// `direnv.toml` once if any changed.
    pub async fn know_all(&self, repos: &[RepoCtx]) {
        self.0.know_all(repos).await;
    }

    /// What commands in `repo` start through; none without direnv.
    pub async fn launcher(&self, repo: &RepoCtx) -> Option<Arc<dyn Launcher>> {
        let direnv = self.0.direnv.clone()?;
        self.0.know(repo).await;
        Some(Arc::new(RepoEnvironment {
            direnv,
            host: self.clone(),
            repo: repo.id.clone(),
        }))
    }

    /// The agent plugin for a run of `repo` in `dir`.
    pub fn plugin(&self, repo: &RepoCtx, dir: PathBuf) -> DirenvPlugin {
        DirenvPlugin {
            host: self.clone(),
            repo: repo.id.clone(),
            dir,
        }
    }

    /// Where `dir`'s environment stands.
    pub fn status(&self, dir: &Path) -> Status {
        self.0
            .workspaces
            .lock()
            .expect("not poisoned")
            .get(dir)
            .map_or(Status::Unknown, |workspace| {
                workspace.phase.borrow().status()
            })
    }

    /// The saved setting controls every checkout of this repository.
    pub async fn decide(
        &self,
        repo: &RepoId,
        load: bool,
    ) -> anyhow::Result<()> {
        let mut grants = self.0.grants.lock().await;
        self.save(&mut grants, repo, load).await
    }

    pub async fn answer(
        &self,
        review: &Review,
        load: bool,
    ) -> anyhow::Result<()> {
        let mut grants = self.0.grants.lock().await;
        let matches = self
            .0
            .workspaces
            .lock()
            .expect("not poisoned")
            .values()
            .any(|workspace| {
                let Phase::Asking(text) = &*workspace.phase.borrow() else {
                    return false;
                };
                workspace
                    .runs
                    .iter()
                    .any(|run| run.0.as_ref() == review.run)
                    && Review::new(&workspace.repo, &review.run, text)
                        == *review
            });
        anyhow::ensure!(
            matches,
            "this environment review is no longer current"
        );
        self.save(&mut grants, &review.repo, load).await
    }

    async fn save(
        &self,
        grants: &mut Grants,
        repo: &RepoId,
        load: bool,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            grants.roots.contains_key(repo),
            "unknown repository {repo}"
        );
        let mut repos = grants.allowed.clone();
        repos.insert(repo.to_owned(), load);
        self.0.cx.save_settings(&Settings { repos }).await?;
        grants.allowed.insert(repo.to_owned(), load);

        let dirs = {
            let mut workspaces =
                self.0.workspaces.lock().expect("not poisoned");
            workspaces
                .iter_mut()
                .filter(|(_, workspace)| &workspace.repo == repo)
                .map(|(dir, workspace)| {
                    let absent =
                        matches!(*workspace.phase.borrow(), Phase::Absent);
                    if !load && !absent {
                        self.0.set(workspace, Phase::Off);
                    }
                    (dir.clone(), absent)
                })
                .collect::<Vec<_>>()
        };
        self.0.write_config(grants).await;
        let Some(direnv) = &self.0.direnv else {
            return Ok(());
        };
        for (dir, absent) in dirs {
            // A new .envrc may have appeared since the initial inspection.
            if absent && !has_envrc(&dir).await {
                continue;
            }
            let mut workspaces =
                self.0.workspaces.lock().expect("not poisoned");
            if let Some(workspace) = workspaces.get_mut(&dir) {
                if load {
                    self.0.start(workspace, direnv, &dir);
                } else if absent {
                    self.0.set(workspace, Phase::Off);
                }
            }
        }
        Ok(())
    }

    /// Retry a previously authorized load. An answer is a separate action.
    pub fn reload(&self, run: &str) -> anyhow::Result<()> {
        let Some(direnv) = &self.0.direnv else {
            anyhow::bail!("direnv is not installed")
        };
        let mut workspaces = self.0.workspaces.lock().expect("not poisoned");
        let (dir, workspace) = workspaces
            .iter_mut()
            .find(|(_, workspace)| {
                workspace.runs.iter().any(|id| &*id.0 == run)
            })
            .ok_or_else(|| {
                anyhow::anyhow!("heiko has not loaded this run's environment")
            })?;
        anyhow::ensure!(
            matches!(
                *workspace.phase.borrow(),
                Phase::Loading { .. } | Phase::Finished(_)
            ),
            "this run has no authorized environment to reload"
        );
        self.0.start(workspace, direnv, dir);
        Ok(())
    }

    pub async fn attend(&self, run: RunId, repo: &RepoId, dir: &Path) {
        self.0.inspect(repo, dir, Some(run)).await;
    }
}

async fn has_envrc(dir: &Path) -> bool {
    tokio::fs::metadata(dir.join(ENVRC))
        .await
        .is_ok_and(|meta| meta.is_file())
}

impl Inner {
    async fn know(&self, repo: &RepoCtx) {
        self.know_all(std::slice::from_ref(repo)).await;
    }

    async fn know_all(&self, repos: &[RepoCtx]) {
        let mut grants = self.grants.lock().await;
        let mut changed = false;
        for repo in repos {
            let next = dir_prefix(&repo.dir);
            if grants.roots.get(&repo.id) != Some(&next) {
                grants.roots.insert(repo.id.clone(), next);
                changed = true;
            }
        }
        if changed {
            self.write_config(&grants).await;
        }
    }

    async fn write_config(&self, grants: &Grants) {
        let Some(direnv) = &self.direnv else {
            return;
        };
        let roots = grants
            .roots
            .iter()
            .filter(|(name, _)| grants.allowed.get(*name) == Some(&true))
            .map(|(_, path)| path.clone())
            .collect::<Vec<_>>();
        if let Err(error) = crate::config::write(
            &direnv.config,
            direnv.user_config.as_deref(),
            &roots,
        )
        .await
        {
            eprintln!(
                "{NAME}: cannot write heiko's direnv configuration: {error}"
            );
        }
    }

    async fn inspect(
        self: &Arc<Self>,
        repo: &RepoId,
        dir: &Path,
        run: Option<RunId>,
    ) -> watch::Receiver<Phase> {
        let grants = self.grants.lock().await;
        let watch = {
            let mut workspaces = self.workspaces.lock().expect("not poisoned");
            let workspace =
                workspaces
                    .entry(dir.to_owned())
                    .or_insert_with(|| Workspace {
                        repo: repo.to_owned(),
                        phase: watch::Sender::new(Phase::Absent),
                        runs: Vec::new(),
                    });
            if &workspace.repo != repo {
                return watch::channel(Phase::Off).1;
            }
            let current = workspace.phase.borrow();
            if let Some(run) = run
                && !workspace.runs.contains(&run)
            {
                if !matches!(*current, Phase::Finished(Outcome::Ready))
                    && let Some(record) = current.record(repo)
                {
                    let _ = self.records.send((run.clone(), record));
                }
                workspace.runs.push(run);
            }
            let watch = workspace.phase.subscribe();
            if !matches!(*current, Phase::Absent) {
                return watch;
            }
            watch
        };
        let Some(direnv) = &self.direnv else {
            return watch;
        };
        if !has_envrc(dir).await {
            return watch;
        }
        let phase = match grants.allowed.get(repo) {
            None => {
                let text = tokio::fs::read_to_string(dir.join(ENVRC))
                    .await
                    .unwrap_or_default();
                Some(Phase::Asking(truncate_envrc(text)))
            }
            Some(false) => Some(Phase::Off),
            Some(true) => None,
        };
        let workspaces = self.workspaces.lock().expect("not poisoned");
        if let Some(workspace) = workspaces.get(dir) {
            match phase {
                Some(phase) => self.set(workspace, phase),
                None => self.start(workspace, direnv, dir),
            }
        }
        watch
    }

    fn set(&self, workspace: &Workspace, phase: Phase) {
        if let Some(record) = phase.record(&workspace.repo) {
            for run in &workspace.runs {
                let _ = self.records.send((run.clone(), record.clone()));
            }
        }
        workspace.phase.send_replace(phase);
    }

    fn start(
        self: &Arc<Self>,
        workspace: &Workspace,
        direnv: &Direnv,
        dir: &Path,
    ) {
        if let Phase::Loading { again, .. } = &*workspace.phase.borrow() {
            again.store(true, Ordering::Relaxed);
            return;
        }
        let (host, direnv, dir) =
            (Arc::downgrade(self), direnv.clone(), dir.to_owned());
        let job = self.cx.runtime.spawn(async move {
            loop {
                let outcome = load(&direnv, &dir).await;
                let Some(host) = host.upgrade() else { return };
                let workspaces = host.workspaces.lock().expect("not poisoned");
                let Some(workspace) = workspaces.get(&dir) else {
                    return;
                };
                {
                    let phase = workspace.phase.borrow();
                    let Phase::Loading { job, again, .. } = &*phase else {
                        return;
                    };
                    if job.0.id() != tokio::task::id() {
                        return;
                    }
                    if again.swap(false, Ordering::Relaxed) {
                        continue;
                    }
                }
                host.set(workspace, Phase::Finished(outcome));
                return;
            }
        });
        self.set(
            workspace,
            Phase::Loading {
                job: Job(job),
                since: now_ms(),
                again: AtomicBool::new(false),
            },
        );
    }
}

fn truncate_envrc(text: String) -> String {
    if text.len() <= ENVRC_SHOWN {
        return text;
    }
    let end = text.floor_char_boundary(ENVRC_SHOWN);
    format!("{}\n…", &text[..end])
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// Loads `dir`'s environment with `direnv export json`: ready, failed
/// with what direnv said, or denied when the person ran `direnv deny`.
async fn load(direnv: &Direnv, dir: &Path) -> Outcome {
    let command = |args: &[&str]| {
        let mut command = tokio::process::Command::new(&direnv.program);
        command
            .args(args)
            .current_dir(dir)
            .envs(direnv.env(dir))
            .stdin(Stdio::null())
            .kill_on_drop(true);
        command
    };
    if let Ok(out) = command(&["status", "--json"]).output().await
        && out.status.success()
        && let Ok(status) = serde_json::from_slice::<Value>(&out.stdout)
    {
        // direnv's own answer: 0 allowed, 1 not allowed, 2 denied.
        match status["state"]["foundRC"]["allowed"].as_u64() {
            Some(2) => return Outcome::Denied,
            Some(1) => {
                return Outcome::Failed {
                    status: "direnv did not allow it".into(),
                    output: format!(
                        "{} is not in heiko's whitelist ({})",
                        dir.join(ENVRC).display(),
                        direnv.config.join("direnv.toml").display()
                    ),
                };
            }
            _ => {}
        }
    }
    match command(&["export", "json"])
        .stdout(Stdio::null())
        .output()
        .await
    {
        Ok(out) if out.status.success() => Outcome::Ready,
        Ok(out) => Outcome::Failed {
            status: match out.status.code() {
                Some(code) => format!("direnv exited {code}"),
                None => "direnv was killed".into(),
            },
            output: tail(&plain(&String::from_utf8_lossy(&out.stderr))),
        },
        Err(error) => Outcome::Failed {
            status: "direnv did not start".into(),
            output: error.to_string(),
        },
    }
}

/// `text` without its terminal escape sequences (direnv colors its
/// errors).
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The last lines of `text`, as a card shows them.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(OUTPUT_LINES)..].join("\n")
}

/// A repository's launcher: commands in its workspaces start through
/// `direnv exec` once allowed and loaded.
struct RepoEnvironment {
    direnv: Direnv,
    host: Host,
    repo: RepoId,
}

#[async_trait]
impl Launcher for RepoEnvironment {
    async fn launch(&self, dir: &Path) -> Launch {
        if !has_envrc(dir).await {
            return Launch::default();
        }
        let mut watch = self.host.0.inspect(&self.repo, dir, None).await;
        match watch
            .wait_for(|phase| {
                !matches!(phase, Phase::Asking(_) | Phase::Loading { .. })
            })
            .await
        {
            Ok(phase) if matches!(*phase, Phase::Finished(Outcome::Ready)) => {
                self.direnv.launch(dir)
            }
            _ => Launch::default(),
        }
    }
}

/// heiko-direnv's agent plugin: the run hears of its workspace's
/// environment from its first turn.
pub struct DirenvPlugin {
    host: Host,
    repo: RepoId,
    dir: PathBuf,
}

#[async_trait]
impl Plugin for DirenvPlugin {
    fn name(&self) -> &str {
        NAME
    }

    async fn start(
        &self,
        _plan: &mut RunPlan,
        _ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        Ok(Box::new(Attend {
            host: self.host.clone(),
            repo: self.repo.clone(),
            dir: self.dir.clone(),
            done: false,
        }))
    }
}

struct Attend {
    host: Host,
    repo: RepoId,
    dir: PathBuf,
    done: bool,
}

#[async_trait]
impl PluginRun for Attend {
    async fn on_event(&mut self, event: &RunEvent, ctx: &PluginCtx) {
        // At its first turn: the run is stored by then, so its records
        // can be.
        let RunEvent::TurnStart { run, .. } = event else {
            return;
        };
        if self.done || run != &ctx.run {
            return;
        }
        self.done = true;
        self.host.attend(run.clone(), &self.repo, &self.dir).await;
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    /// Text with escape sequences anywhere in it reads as the text alone.
    #[hegel::test(test_cases = 500)]
    fn escapes_are_dropped(tc: TestCase) {
        let pieces: Vec<String> = tc.draw(
            gs::vecs(gs::text().exclude_characters("\u{1b}").max_size(12))
                .max_size(5),
        );
        let mut colored = String::new();
        for piece in &pieces {
            let escape = tc.draw(gs::sampled_from(vec![
                "",
                "\u{1b}[31m",
                "\u{1b}[0m",
                "\u{1b}[1;32m",
                "\u{1b}[2K",
                "\u{1b}[?25l",
            ]));
            colored.push_str(escape);
            colored.push_str(piece);
        }
        assert_eq!(plain(&colored), pieces.concat(), "{colored:?}");
    }
}

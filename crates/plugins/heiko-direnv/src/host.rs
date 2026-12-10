//! The host half: what the person allowed, each workspace's environment
//! as it loads, and the launcher commands start through.
//!
//! One [`Host`] serves every repository. Each workspace a run works in
//! is looked at once: without an `.envrc` (or without direnv) nothing
//! happens; with one, the person is asked, once per repository, then
//! `direnv export json` loads it in the background. A command waits in
//! [`Launcher::launch`] until the workspace settles, then starts through
//! `direnv exec` when it loaded ([`crate::launch::launch_for`]).
//!
//! Each change of a workspace reaches the runs working in it as a
//! [`Record`], stored with the run and pushed to the interface at once
//! (`HostCx::publish`): no run event flows while a command waits.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicU64, Ordering},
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
use heiko_ui_plugin::{HostCx, PluginHost, ProjectCtx, RepoCtx};
use serde_json::Value;
use tokio::sync::watch;

use crate::{
    NAME,
    ProjectData,
    Record,
    Settings,
    launch::{Direnv, Status, launch_for},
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
    cx: HostCx,
    /// What the person decided, by repository.
    allowed: Mutex<BTreeMap<String, bool>>,
    /// Each repository's directories that hold its workspaces (per-run and
    /// project megamerge workspace roots): what heiko's whitelist allows
    /// when the repository is allowed.
    roots: Mutex<BTreeMap<String, Vec<PathBuf>>>,
    workspaces: Mutex<HashMap<PathBuf, Workspace>>,
    /// Records to store with runs, in order, on a thread of their own.
    records: tokio::sync::mpsc::UnboundedSender<(RunId, Record)>,
}

/// A workspace heiko looked at.
struct Workspace {
    repo: String,
    status: watch::Sender<Status>,
    /// The runs working in it, which hear of its changes.
    runs: Vec<RunId>,
    /// Taken anew ([`next_generation`]) by each load and each change of
    /// where it stands: a load whose number is not the latest has
    /// nothing to say. Numbers are never reused, so a load of a
    /// workspace forgotten and looked at again is never taken for the
    /// new one's.
    generation: u64,
    /// A load was asked for while one ran: it runs again once that one
    /// ends, as the files may have changed.
    again: bool,
}

/// A generation no workspace of this process had.
fn next_generation() -> u64 {
    static GENERATIONS: AtomicU64 = AtomicU64::new(0);
    GENERATIONS.fetch_add(1, Ordering::Relaxed) + 1
}

/// Trailing-slash directory prefix for `direnv.toml`'s `[whitelist] prefix`
/// so allowing `<workspace>/app/` never matches a sibling
/// `<workspace>/app-admin/.envrc` in `direnv`'s string-prefix check.
fn dir_prefix(path: &Path) -> PathBuf {
    let text = path.display().to_string();
    if text.ends_with('/') {
        PathBuf::from(text)
    } else {
        PathBuf::from(format!("{text}/"))
    }
}

/// The workspace roots whitelisted when `repo` is allowed: its per-run
/// workspace root (`RepoCtx::workspaces`) and its project megamerge
/// workspace root (`<shared>/projects/<project-id>/workspace/<repo-name>/`,
/// ADR 0078 §1).
fn repo_whitelist_roots(shared_dir: &Path, repo: &RepoCtx) -> Vec<PathBuf> {
    let mut out = vec![dir_prefix(&repo.workspaces)];
    if !repo.project.as_str().is_empty() {
        let project_ws = dir_prefix(
            &shared_dir
                .join("projects")
                .join(repo.project.as_str())
                .join("workspace")
                .join(&repo.name),
        );
        if !out.contains(&project_ws) {
            out.push(project_ws);
        }
    }
    out
}

impl PluginHost for Host {
    async fn new(cx: &HostCx) -> anyhow::Result<Self> {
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
        self.0
            .workspaces
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(dir);
    }

    /// A host running `direnv` (none: the plugin is off), for tests and
    /// for [`PluginHost::new`].
    pub async fn with_direnv(cx: &HostCx, direnv: Option<Direnv>) -> Self {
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
            allowed: Mutex::new(settings.repos),
            roots: Mutex::new(
                cx.repos
                    .iter()
                    .map(|repo| {
                        (repo.name.clone(), repo_whitelist_roots(&cx.dir, repo))
                    })
                    .collect(),
            ),
            workspaces: Mutex::default(),
            records,
        };
        let host = Self(Arc::new(inner));
        host.0.write_config().await;
        host
    }

    /// Whether direnv is installed.
    pub fn installed(&self) -> bool {
        self.0.direnv.is_some()
    }

    /// Registers or refreshes `repo`'s workspace roots (per-run and project
    /// megamerge workspace directories), rewriting `direnv.toml` if they
    /// changed.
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
        self.0.direnv.as_ref()?;
        self.0.know(repo).await;
        Some(Arc::new(RepoEnvironment {
            host: self.clone(),
            repo: repo.name.clone(),
        }))
    }

    /// The agent plugin for a run of `repo` in `dir`.
    pub fn plugin(&self, repo: &RepoCtx, dir: PathBuf) -> DirenvPlugin {
        DirenvPlugin {
            host: self.clone(),
            repo: repo.name.clone(),
            dir,
        }
    }

    /// What the project's menu shows: each of its repositories with an
    /// `.envrc`.
    pub async fn project_data(&self, project: &ProjectCtx) -> ProjectData {
        self.0.know_all(&project.repos).await;
        let mut envrc = Vec::new();
        for repo in &project.repos {
            if tokio::fs::metadata(repo.checkout.join(ENVRC))
                .await
                .is_ok_and(|meta| meta.is_file())
            {
                envrc.push(repo.name.clone());
            }
        }
        ProjectData {
            envrc,
            direnv: self.installed(),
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
                workspace.status.borrow().clone()
            })
    }

    /// The person decided whether `repo`'s `.envrc` loads: kept, heiko's
    /// configuration written again, and its workspaces load or stop.
    pub async fn decide(&self, repo: &str, load: bool) -> anyhow::Result<()> {
        let repos = {
            let mut allowed = self.0.allowed.lock().expect("not poisoned");
            allowed.insert(repo.to_owned(), load);
            allowed.clone()
        };
        self.0.cx.save_settings(NAME, &Settings { repos }).await?;
        self.0.write_config().await;
        let dirs: Vec<(PathBuf, bool)> = self
            .0
            .workspaces
            .lock()
            .expect("not poisoned")
            .iter()
            .filter(|(_, workspace)| workspace.repo == repo)
            .map(|(dir, workspace)| {
                (dir.clone(), *workspace.status.borrow() == Status::Absent)
            })
            .collect();
        for (dir, absent) in dirs {
            // One that had no `.envrc` when first looked at may have one
            // now.
            if absent
                && !tokio::fs::metadata(dir.join(ENVRC))
                    .await
                    .is_ok_and(|meta| meta.is_file())
            {
                continue;
            }
            if load {
                self.0.load(&self.0, &dir);
            } else {
                self.0.set(&dir, Status::Off);
            }
        }
        Ok(())
    }

    /// Loads the environment of the workspace `run` works in again.
    pub fn reload(&self, run: &str) -> anyhow::Result<()> {
        let dir = self
            .0
            .workspaces
            .lock()
            .expect("not poisoned")
            .iter()
            .find(|(_, workspace)| {
                workspace.runs.iter().any(|id| &*id.0 == run)
            })
            .map(|(dir, _)| dir.clone())
            .ok_or_else(|| {
                anyhow::anyhow!("heiko has not loaded this run's environment")
            })?;
        self.0.load(&self.0, &dir);
        Ok(())
    }

    /// `run` works in `dir` of `repo`: it hears of the workspace's
    /// changes from now on, and of where it stands now, unless it
    /// loaded already or has nothing to load.
    /// The run `run` of `repo` works in `dir`, from its first turn: it
    /// hears where the workspace's environment stands as it changes.
    pub async fn attend(&self, run: RunId, repo: &str, dir: &Path) {
        let known = {
            let mut workspaces =
                self.0.workspaces.lock().expect("not poisoned");
            let workspace = self.0.entry(&mut workspaces, repo, dir);
            if !workspace.runs.contains(&run) {
                workspace.runs.push(run.clone());
            }
            *workspace.status.borrow() != Status::Unknown
        };
        // Looked at the first time, the run heard as it changed.
        let status =
            self.0.look_async(&self.0, repo, dir).await.borrow().clone();
        if known
            && !matches!(
                status,
                Status::Ready | Status::Absent | Status::Unknown
            )
            && let Some(record) = record_of_async(&status, repo, dir).await
        {
            let _ = self.0.records.send((run, record));
        }
    }
}

impl Inner {
    /// Knows `repo`'s workspace directories, writing heiko's configuration
    /// again when they changed.
    async fn know(&self, repo: &RepoCtx) {
        self.know_all(std::slice::from_ref(repo)).await;
    }

    /// Knows every repository in `repos`, rewriting heiko's configuration
    /// once when any repository's workspace roots are new or changed.
    async fn know_all(&self, repos: &[RepoCtx]) {
        let changed = {
            let mut roots = self.roots.lock().expect("not poisoned");
            let mut any = false;
            for repo in repos {
                let next = repo_whitelist_roots(&self.cx.dir, repo);
                if roots
                    .insert(repo.name.clone(), next.clone())
                    .is_none_or(|before| before != next)
                {
                    any = true;
                }
            }
            any
        };
        if changed {
            self.write_config().await;
        }
    }

    fn allowed_roots(&self) -> Vec<PathBuf> {
        let allowed = self.allowed.lock().expect("not poisoned").clone();
        let mut out = Vec::new();
        for (name, paths) in self.roots.lock().expect("not poisoned").iter() {
            if allowed.get(name) == Some(&true) {
                for path in paths {
                    if !out.contains(path) {
                        out.push(path.clone());
                    }
                }
            }
        }
        out
    }

    /// Writes heiko's direnv configuration, allowing the repositories the
    /// person allowed.
    async fn write_config(&self) {
        let Some(direnv) = &self.direnv else {
            return;
        };
        let roots = self.allowed_roots();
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

    fn entry<'a>(
        &self,
        workspaces: &'a mut HashMap<PathBuf, Workspace>,
        repo: &str,
        dir: &Path,
    ) -> &'a mut Workspace {
        workspaces
            .entry(dir.to_owned())
            .or_insert_with(|| Workspace {
                repo: repo.to_owned(),
                status: watch::Sender::new(Status::Unknown),
                runs: Vec::new(),
                generation: next_generation(),
                again: false,
            })
    }

    /// Where `dir` stands, looking at it the first time: nothing to
    /// load, the person to ask, or its load started.
    async fn look_async(
        &self,
        me: &Arc<Self>,
        repo: &str,
        dir: &Path,
    ) -> watch::Receiver<Status> {
        let status = {
            let mut workspaces = self.workspaces.lock().expect("not poisoned");
            let workspace = self.entry(&mut workspaces, repo, dir);
            workspace.status.borrow().clone()
        };
        // Looked at again when it had nothing to load and has an
        // `.envrc` now.
        let first = match status {
            Status::Unknown => true,
            Status::Absent => tokio::fs::metadata(dir.join(ENVRC))
                .await
                .is_ok_and(|meta| meta.is_file()),
            _ => false,
        };
        if first {
            let has_envrc = self.direnv.is_some()
                && tokio::fs::metadata(dir.join(ENVRC))
                    .await
                    .is_ok_and(|meta| meta.is_file());
            if !has_envrc {
                self.set(dir, Status::Absent);
            } else {
                let decision = self
                    .allowed
                    .lock()
                    .expect("not poisoned")
                    .get(repo)
                    .copied();
                match decision {
                    None => self.set_asking(dir).await,
                    Some(false) => self.set(dir, Status::Off),
                    Some(true) => self.load(me, dir),
                }
            }
        }
        self.watch(dir)
    }

    async fn set_asking(&self, dir: &Path) {
        let envrc = envrc_text_async(dir).await;
        let (repo, runs) = {
            let mut workspaces = self.workspaces.lock().expect("not poisoned");
            let Some(workspace) = workspaces.get_mut(dir) else {
                return;
            };
            workspace.generation = next_generation();
            workspace.again = false;
            workspace.status.send_replace(Status::Asking);
            (workspace.repo.clone(), workspace.runs.clone())
        };
        let record = Record::Asked { repo, envrc };
        for run in runs {
            let _ = self.records.send((run, record.clone()));
        }
    }

    /// `dir`'s status as it changes; a workspace forgotten meanwhile
    /// stays unknown.
    fn watch(&self, dir: &Path) -> watch::Receiver<Status> {
        self.workspaces
            .lock()
            .expect("not poisoned")
            .get(dir)
            .map_or_else(
                || watch::channel(Status::Unknown).1,
                |workspace| workspace.status.subscribe(),
            )
    }

    /// Changes where `dir` stands, telling the runs in it.
    fn set(&self, dir: &Path, status: Status) {
        let (repo, runs) = {
            let mut workspaces = self.workspaces.lock().expect("not poisoned");
            let Some(workspace) = workspaces.get_mut(dir) else {
                return;
            };
            // What a load still going would say is out of date now.
            workspace.generation = next_generation();
            workspace.again = false;
            workspace.status.send_replace(status.clone());
            (workspace.repo.clone(), workspace.runs.clone())
        };
        if let Some(record) = record_of(&status, &repo, dir) {
            for run in runs {
                let _ = self.records.send((run, record.clone()));
            }
        }
    }

    /// Loads `dir`'s environment in the background; asked while it
    /// loads, it loads again once that load ends.
    fn load(&self, me: &Arc<Self>, dir: &Path) {
        if self.direnv.is_none() {
            return;
        }
        let (generation, repo, runs) = {
            let mut workspaces = self.workspaces.lock().expect("not poisoned");
            let Some(workspace) = workspaces.get_mut(dir) else {
                return;
            };
            if *workspace.status.borrow() == Status::Loading {
                workspace.again = true;
                return;
            }
            workspace.generation = next_generation();
            workspace.again = false;
            workspace.status.send_replace(Status::Loading);
            (
                workspace.generation,
                workspace.repo.clone(),
                workspace.runs.clone(),
            )
        };
        if let Some(record) = record_of(&Status::Loading, &repo, dir) {
            for run in runs {
                let _ = self.records.send((run, record.clone()));
            }
        }
        self.spawn_load(me, dir, generation);
    }

    /// Runs one load of `dir`, which is loading: its result stands,
    /// unless where `dir` stands changed meanwhile (the person said no,
    /// say), or another load was asked for, which runs now instead.
    fn spawn_load(&self, me: &Arc<Self>, dir: &Path, generation: u64) {
        let Some(direnv) = self.direnv.clone() else {
            return;
        };
        let (me, dir) = (me.clone(), dir.to_owned());
        self.cx.runtime.spawn(async move {
            let status = load(&direnv, &dir).await;
            let next = {
                let mut workspaces =
                    me.workspaces.lock().expect("not poisoned");
                let Some(workspace) = workspaces.get_mut(&dir) else {
                    return;
                };
                if workspace.generation != generation {
                    return;
                }
                if std::mem::take(&mut workspace.again) {
                    None
                } else {
                    workspace.generation = next_generation();
                    workspace.status.send_replace(status.clone());
                    Some((workspace.repo.clone(), workspace.runs.clone()))
                }
            };
            match next {
                None => me.spawn_load(&me, &dir, generation),
                Some((repo, runs)) => {
                    if let Some(record) = record_of(&status, &repo, &dir) {
                        for run in runs {
                            let _ = me.records.send((run, record.clone()));
                        }
                    }
                }
            }
        });
    }
}

/// What the runs in `dir` hear of `status`; nothing for the states no
/// one sees.
fn record_of(status: &Status, repo: &str, dir: &Path) -> Option<Record> {
    Some(match status {
        Status::Unknown | Status::Absent => return None,
        Status::Asking => Record::Asked {
            repo: repo.to_owned(),
            envrc: truncate_envrc(
                std::fs::read_to_string(dir.join(ENVRC)).unwrap_or_default(),
            ),
        },
        Status::Loading => Record::Loading { since: now_ms() },
        Status::Ready => Record::Loaded,
        Status::Failed { status, output } => Record::Failed {
            status: status.clone(),
            output: output.clone(),
        },
        Status::Denied => Record::Denied,
        Status::Off => Record::Off,
    })
}

async fn record_of_async(
    status: &Status,
    repo: &str,
    dir: &Path,
) -> Option<Record> {
    if matches!(status, Status::Asking) {
        return Some(Record::Asked {
            repo: repo.to_owned(),
            envrc: envrc_text_async(dir).await,
        });
    }
    record_of(status, repo, dir)
}

/// The `.envrc` in `dir`, as much as the question shows.
async fn envrc_text_async(dir: &Path) -> String {
    let text = tokio::fs::read_to_string(dir.join(ENVRC))
        .await
        .unwrap_or_default();
    truncate_envrc(text)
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
pub async fn load(direnv: &Direnv, dir: &Path) -> Status {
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
            Some(2) => return Status::Denied,
            Some(1) => {
                return Status::Failed {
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
        Ok(out) if out.status.success() => Status::Ready,
        Ok(out) => Status::Failed {
            status: match out.status.code() {
                Some(code) => format!("direnv exited {code}"),
                None => "direnv was killed".into(),
            },
            output: tail(&plain(&String::from_utf8_lossy(&out.stderr))),
        },
        Err(error) => Status::Failed {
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
    host: Host,
    repo: String,
}

#[async_trait]
impl Launcher for RepoEnvironment {
    async fn launch(&self, dir: &Path) -> Launch {
        let inner = &self.host.0;
        let has_envrc = inner.direnv.is_some()
            && tokio::fs::metadata(dir.join(ENVRC))
                .await
                .is_ok_and(|meta| meta.is_file());
        if !has_envrc {
            return Launch::default();
        }
        let mut watch = inner.look_async(inner, &self.repo, dir).await;
        let status = match watch.wait_for(|status| !status.waits()).await {
            Ok(status) => status.clone(),
            Err(_) => return Launch::default(),
        };
        let allowed = inner
            .allowed
            .lock()
            .expect("not poisoned")
            .get(&self.repo)
            .copied();
        launch_for(inner.direnv.as_ref(), allowed, &status, dir)
    }
}

/// heiko-direnv's agent plugin: the run hears of its workspace's
/// environment from its first turn.
pub struct DirenvPlugin {
    host: Host,
    repo: String,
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
    repo: String,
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

    /// Of any number of lines, the card shows the last [`OUTPUT_LINES`],
    /// or all of them when there are fewer, whatever ends the text.
    #[hegel::test(test_cases = 300)]
    fn the_tail_is_the_last_lines(tc: TestCase) {
        let count = tc.draw(hegel::one_of!(
            gs::sampled_from(vec![
                0,
                1,
                OUTPUT_LINES - 1,
                OUTPUT_LINES,
                OUTPUT_LINES + 1
            ]),
            gs::integers::<usize>().max_value(3 * OUTPUT_LINES),
        ));
        let lines: Vec<String> = (0..count)
            .map(|_| {
                tc.draw(
                    gs::from_regex("[a-z0-9:. ]{0,10}[a-z0-9:.]")
                        .fullmatch(true),
                )
            })
            .collect();
        let end = tc.draw(gs::sampled_from(vec!["", "\n", "\n\n", "  \n"]));
        let text = format!("{}{end}", lines.join("\n"));
        let kept = &lines[count.saturating_sub(OUTPUT_LINES)..];
        assert_eq!(tail(&text), kept.join("\n"), "{text:?}");
    }
}

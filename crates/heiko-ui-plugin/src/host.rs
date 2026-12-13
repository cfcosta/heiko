//! What a plugin reaches on the machine that runs agents: the run it is
//! built for ([`RunCtx`]), and the host's services ([`HostCx`]).

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_agent::tool::RunId;
use heiko_store::{Entry, Store, TurnUsage};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::services::Services;

/// Where a run sits (ADR 0076): a chat of its project, or a sub-agent
/// of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    Chat,
    SubAgent,
}

/// A repository's own id: given once, when heiko lists it, and kept when
/// its folder moves. A plugin keys what it keeps for a repository on
/// it.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct RepoId(pub String);

impl std::fmt::Display for RepoId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A project's own id: given once, when the project is made, and kept
/// when it is renamed. A plugin keys what it keeps for a project on it:
/// its store, its settings' copy, its pages.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct ProjectId(pub String);

impl ProjectId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ProjectId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq<str> for ProjectId {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for ProjectId {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<String> for ProjectId {
    fn eq(&self, other: &String) -> bool {
        &self.0 == other
    }
}

impl From<String> for ProjectId {
    fn from(id: String) -> Self {
        Self(id)
    }
}

impl From<&str> for ProjectId {
    fn from(id: &str) -> Self {
        Self(id.to_owned())
    }
}

/// A project: what the sidebar's switcher selects, the scope of every
/// plugin's data and pages, and what a run belongs to (ADR 0075). It
/// holds one or more repositories, the first its home.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectCtx {
    pub id: ProjectId,
    /// The name the switcher lists it under; it can change.
    pub name: String,
    /// Its repositories, in the project's order.
    pub repos: Vec<RepoCtx>,
}

impl ProjectCtx {
    /// A project of the one repository `repo`, under its name and the
    /// project id it carries: heiko's own repositories of a kind are
    /// each one.
    pub fn of_one(repo: RepoCtx) -> Self {
        Self {
            id: repo.project.clone(),
            name: repo.name.clone(),
            repos: vec![repo],
        }
    }

    /// The repository listed as `name` in the project.
    pub fn repo(&self, name: &str) -> Option<&RepoCtx> {
        self.repos.iter().find(|repo| repo.name == name)
    }

    /// The project's first repository: where a hook with no run works
    /// when it needs one place.
    pub fn first(&self) -> Option<&RepoCtx> {
        self.repos.first()
    }
}

/// A repository runs work in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoCtx {
    /// Its own id, which no path is made into.
    pub id: RepoId,
    /// The project it belongs to: exactly one.
    pub project: ProjectId,
    /// The name the sidebar lists it under.
    pub name: String,
    /// Where it is fetched from and pushed to, such as
    /// `https://github.com/owner/name`, when it has a remote.
    pub remote: Option<String>,
    /// The person's own folder, for a repository heiko works on in place
    /// (ADR 0043); `None` for a clone heiko keeps.
    pub folder: Option<PathBuf>,
    /// Its checkout.
    pub checkout: PathBuf,
    /// heiko's own directory for it, outside the repository: archives,
    /// memory notes.
    pub dir: PathBuf,
    /// Where its workspaces are, main's and every chat's.
    pub workspaces: PathBuf,
}

/// The plugins a run's repository leaves out, by name, as its kind
/// says (`KindHost::without`): the host leaves its own out, and a plugin
/// that runs others, as heiko-luau-plugins runs the Luau ones heiko comes
/// with, leaves those out. The host puts it in [`RunCtx::services`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LeftOut(pub &'static [&'static str]);

/// The directory a run (or sub-agent) works in: its workspace. The
/// host puts it in [`RunCtx::services`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceDir(pub PathBuf);

/// One repository of a run's project, mounted in the run's workspace
/// (ADR 0076).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRepo {
    pub repo: RepoCtx,
    /// The run's workspace directory for this repository.
    pub dir: PathBuf,
}

/// The repositories of a run's project, all mounted together in the
/// run's workspace from the start (ADR 0076). The host puts it in
/// [`RunCtx::services`].
///
/// A tool reaches any repository's files either directly under
/// `<repo>/<path>` in the run's workspace root or by
/// `@<repository>/<path>` ([`RunRepos::place`]).
#[derive(Debug, Clone, Default)]
pub struct RunRepos(std::sync::Arc<std::sync::Mutex<Vec<RunRepo>>>);

/// Where a tool's path lies among a run's repositories
/// ([`RunRepos::place`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// Not a `@<repository>/` prefix: resolves against the run's root.
    Home,
    /// In the mounted repository named: the path there.
    In(String, PathBuf),
}

impl RunRepos {
    /// Mounts all repositories of a project into a run's workspace.
    /// Duplicate repository names are ignored (first wins).
    pub fn mounted(
        repos: impl IntoIterator<Item = (RepoCtx, PathBuf)>,
    ) -> Self {
        let mut out: Vec<RunRepo> = Vec::new();
        for (repo, dir) in repos {
            if out.iter().all(|known| known.repo.name != repo.name) {
                out.push(RunRepo { repo, dir });
            }
        }
        Self(std::sync::Arc::new(std::sync::Mutex::new(out)))
    }

    /// Every repository mounted in the run, in project order.
    pub fn all(&self) -> Vec<RunRepo> {
        self.0.lock().expect("not poisoned").clone()
    }

    /// The project's repository `name`, if mounted.
    pub fn get(&self, name: &str) -> Option<RunRepo> {
        self.all().into_iter().find(|repo| repo.repo.name == name)
    }

    /// Where `input`, a path as a model gave it, lies: a path that
    /// starts with `@<repository>/`, or is `@<repository>`, for a
    /// mounted repository of the project names that repository's files.
    /// Any other resolves against the run's workspace root.
    pub fn place(&self, input: &str) -> Place {
        let Some(rest) = input.strip_prefix('@') else {
            return Place::Home;
        };
        let (name, path) = rest.split_once('/').unwrap_or((rest, ""));
        let repos = self.0.lock().expect("not poisoned");
        match repos.iter().find(|repo| repo.repo.name == name) {
            Some(RunRepo { dir, .. }) => {
                Place::In(name.to_owned(), dir.join(path))
            }
            None => Place::Home,
        }
    }
}

/// Where the person's skills are: `~/.agents/skills`, the folder other
/// agents read them from too, or a test's own. A host service, by
/// [`crate::services::names::SKILLS_DIR`]; what a Luau plugin's
/// `uses.files` names `skills` (ADR 0050, gap K).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillsDir(pub PathBuf);

/// Where plugins put the skills heiko ships of theirs, under heiko's data
/// directory: one folder each, as in the person's folder. heiko-skills
/// offers them as `data/skills`, a skill of the person's with the same
/// name in their place.
pub const SHIPPED_SKILLS: &str = "skills";

/// How a run's commands start. The host puts it in
/// [`RunCtx::services`] for each run with a workspace.
#[derive(Clone)]
pub enum RunCommands {
    /// As they are, with no environment from plugins.
    Direct,
    /// Through the launcher plugins give the repository, joined.
    Through(Arc<dyn heiko_agent::launch::Launcher>),
    /// Not at all: an agent's repository without a sandbox (ADR 0037).
    Off,
}

impl std::fmt::Debug for RunCommands {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Direct => "Direct",
            Self::Through(_) => "Through",
            Self::Off => "Off",
        })
    }
}

/// What wakes a run with heiko's message, such as a background command's
/// end. The host puts it in [`RunCtx::services`] for main chats and
/// chats; a sub-agent has none, as it ends and lands.
#[derive(Clone)]
pub struct RunWake(pub Arc<dyn Fn(Wake) + Send + Sync>);

/// What wakes a run, or only tells its interface: heiko's message for the
/// model, and the call whose work ended, when that is what woke it.
#[derive(Debug, Clone, PartialEq)]
pub struct Wake {
    /// What the run reads, as heiko's message; none wakes nothing and
    /// only tells the interface of `ended`.
    pub text: Option<String>,
    /// The call whose work ended: its row says the end, in place of the
    /// message ([`crate::LaterEnd`]).
    pub ended: Option<crate::LaterEnd>,
}

impl RunWake {
    /// Wakes the run with `text`.
    pub fn wake(&self, text: String) {
        (self.0)(Wake {
            text: Some(text),
            ended: None,
        });
    }

    /// Wakes the run with `text`, which tells it of `ended`: the call's
    /// row draws the end, and no message stands for it.
    pub fn wake_ended(&self, text: String, ended: crate::LaterEnd) {
        (self.0)(Wake {
            text: Some(text),
            ended: Some(ended),
        });
    }

    /// Tells the interface of `ended` without waking the run: a call read
    /// the end to the model already.
    pub fn ended(&self, ended: crate::LaterEnd) {
        (self.0)(Wake {
            text: None,
            ended: Some(ended),
        });
    }
}

impl std::fmt::Debug for RunWake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RunWake")
    }
}

/// Says the run works in an agent's repository (ADR 0037), which no
/// person attends. The host puts it in [`RunCtx::services`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentRepo;

/// What a plugin adds to every run's prompt
/// ([`crate::HostHalf::prompt`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prompt {
    /// A part of the instructions, which every run shares (ADR 0022):
    /// it must not depend on the run's kind.
    pub instructions: Option<String>,
    /// Text put before the run's first message, which may.
    pub context: Option<String>,
}

/// What the repository's own commands start through, besides a run's:
/// the launcher plugins give it, joined, and the directory its servers
/// start in, the main workspace. The host puts it in
/// [`RunCtx::services`] when a plugin gives one; heiko-mcp starts the
/// repository's stdio servers through it.
#[derive(Clone)]
pub struct RepoLauncher {
    pub launcher: std::sync::Arc<dyn heiko_agent::launch::Launcher>,
    pub dir: PathBuf,
}

impl std::fmt::Debug for RepoLauncher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepoLauncher")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

/// The run a plugin is built for.
#[derive(Debug, Clone)]
pub struct RunCtx {
    pub kind: RunKind,
    /// The project the run belongs to, with all its repositories.
    pub project: ProjectCtx,
    /// The repositories the run works in as it is built, its home
    /// first. One it is allowed into later shows in its
    /// [`RunRepos`].
    pub repos: Vec<RepoCtx>,
    /// The model the run (or sub-agent) runs on.
    pub model: String,
    /// Semantic capability tier of `model`, when known.
    pub tier: Option<crate::provider::ModelTier>,
    /// The reasoning effort picked by hand; `None` is auto.
    pub effort: Option<String>,
    /// What the host has for this run, and what plugins provide: the decider when there is a
    /// key, the run's workspace, and so on.
    pub services: Services,
}

impl RunCtx {
    /// The repository the run started in, where its workspace is.
    ///
    /// # Panics
    ///
    /// When the run has no repository: the host starts none without.
    pub fn home(&self) -> &RepoCtx {
        self.repos.first().expect("a run works in a repository")
    }
}

/// What a run's turn left in its workspace: its commit, and the paths
/// it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnCommit {
    pub change_id: String,
    pub paths: Vec<String>,
}

/// What hears each turn's snapshot and each recorded commit in a run's
/// workspace. The host puts one in a run's services ([`RunCtx::services`])
/// when the run has a workspace, calling [`Self::turned`] after each turn
/// and [`Self::committed`] whenever the run actually records a commit.
#[derive(Clone, Default)]
pub struct TurnHooks(Arc<std::sync::Mutex<TurnHooksInner>>);

type TurnHook = Arc<dyn Fn(&TurnCommit) + Send + Sync>;

#[derive(Default)]
struct TurnHooksInner {
    turns: Vec<TurnHook>,
    commits: Vec<TurnHook>,
}

impl TurnHooks {
    /// Calls `hook` with each turn's commit from now on.
    pub fn on_turn(&self, hook: impl Fn(&TurnCommit) + Send + Sync + 'static) {
        self.0
            .lock()
            .expect("not poisoned")
            .turns
            .push(Arc::new(hook));
    }

    /// Tells every hook that a turn ended with `commit`.
    pub fn turned(&self, commit: &TurnCommit) {
        let hooks = self.0.lock().expect("not poisoned").turns.clone();
        for hook in hooks {
            hook(commit);
        }
    }

    /// Calls `hook` whenever the run records a real commit (`vcs_commit`
    /// or end-of-run `commit_pending`).
    pub fn on_commit(
        &self,
        hook: impl Fn(&TurnCommit) + Send + Sync + 'static,
    ) {
        self.0
            .lock()
            .expect("not poisoned")
            .commits
            .push(Arc::new(hook));
    }

    /// Tells every commit hook that the run recorded `commit`.
    pub fn committed(&self, commit: &TurnCommit) {
        let hooks = self.0.lock().expect("not poisoned").commits.clone();
        for hook in hooks {
            hook(commit);
        }
    }
}

impl std::fmt::Debug for TurnHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = self.0.lock().expect("not poisoned");
        write!(
            f,
            "TurnHooks({}, {})",
            inner.turns.len(),
            inner.commits.len()
        )
    }
}

/// The person's home directory, where the paths a plugin says it reads
/// start (`~/.claude`, [`crate::Manifest::reads`]). A host service
/// ([`HostCx::home`]): the app gives the real one; a host without it,
/// such as a test's, gives a plugin no home to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeDir(pub PathBuf);

/// The runs heiko found cut off as it started this time, by id: the last
/// heiko closed while they ran, and none of them runs again by itself. A
/// kernel value ([`HostCx::interrupted`]): what a plugin that holds
/// something for a run, such as a claim, lets go of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Interrupted(pub Vec<String>);

/// heiko's configuration directory, `~/.config/heiko`: files the user
/// writes by hand, such as heiko-mcp's `mcp.json`. A host service
/// ([`HostCx::config_dir`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigDir(pub PathBuf);

type ReadSettings =
    Arc<dyn Fn(&str, Option<&str>) -> Option<Value> + Send + Sync>;
type SaveSettings = Arc<
    dyn Fn(
            &str,
            Option<&str>,
            Value,
        ) -> crate::registry::HostFuture<'static, anyhow::Result<()>>
        + Send
        + Sync,
>;

/// The plugins' saved settings, as the host keeps them: what a plugin's
/// host half reads and saves its own settings through, when an action
/// changes them ([`HostCx::settings`], [`HostCx::save_settings`]). A
/// host service.
#[derive(Clone)]
pub struct SavedSettings {
    read: ReadSettings,
    save: SaveSettings,
}

impl SavedSettings {
    /// `read` gives a plugin's saved settings, if it has any; `save`
    /// replaces them, by plugin name. With a repository, they are that
    /// repository's copy (ADR 0029): `read` falls back to the plugin's
    /// own when the repository keeps none.
    pub fn new(
        read: impl Fn(&str, Option<&str>) -> Option<Value> + Send + Sync + 'static,
        save: impl Fn(
            &str,
            Option<&str>,
            Value,
        )
            -> crate::registry::HostFuture<'static, anyhow::Result<()>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            read: Arc::new(read),
            save: Arc::new(save),
        }
    }

    /// Settings kept in memory only: for tests, and hosts that save
    /// nothing.
    pub fn in_memory() -> Self {
        type Kept = std::collections::BTreeMap<(String, Option<String>), Value>;
        let saved: Arc<std::sync::Mutex<Kept>> = Arc::default();
        let read = saved.clone();
        Self::new(
            move |plugin, repo| {
                let kept = read.lock().expect("not poisoned");
                repo.and_then(|repo| {
                    kept.get(&(plugin.to_owned(), Some(repo.to_owned())))
                })
                .or_else(|| kept.get(&(plugin.to_owned(), None)))
                .cloned()
            },
            move |plugin, repo, value| {
                saved.lock().expect("not poisoned").insert(
                    (plugin.to_owned(), repo.map(str::to_owned)),
                    value,
                );
                Box::pin(std::future::ready(Ok(())))
            },
        )
    }

    /// `plugin`'s saved settings: `repo`'s copy when given and it keeps
    /// one, else the plugin's own.
    pub fn read(&self, plugin: &str, repo: Option<&str>) -> Option<Value> {
        (self.read)(plugin, repo)
    }

    /// Saves `plugin`'s settings, as `repo`'s copy when given; the host
    /// writes them on its runtime.
    pub async fn save(
        &self,
        plugin: &str,
        repo: Option<&str>,
        value: Value,
    ) -> anyhow::Result<()> {
        (self.save)(plugin, repo, value).await
    }
}

impl std::fmt::Debug for SavedSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SavedSettings")
    }
}

/// What the host tells the interface after a plugin acted.
#[derive(Debug, Clone, PartialEq)]
pub enum Push {
    /// A record stored with a run: the interface folds it like a
    /// published one.
    Record {
        run: RunId,
        plugin: String,
        body: Value,
    },
    /// The catalog changed (rules, notes, settings): draw it again.
    Catalog,
    Alert {
        title: String,
        message: String,
    },
    /// Opens a page in the person's browser on the computer: a sign-in.
    OpenUrl(String),
}

/// The plugin name under which the host records how each run started
/// ([`HostRecord`]).
pub const HOST_RECORD: &str = "heiko-host";

/// What the host records under [`HOST_RECORD`] as a run starts: the
/// project it belongs to, the repositories it works in (its home
/// first), and the plan a stored run shows as the live one did.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize,
)]
pub struct HostRecord {
    pub project: ProjectId,
    /// The home first, then each repository the run was allowed into
    /// by then.
    pub repos: Vec<RepoId>,
    /// The reasoning effort picked, as the plan says it: `auto`, `high`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// What the run reached models through: `ChatGPT plan`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
    /// The directory of the workspace it worked in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// The id of the issue the run works on (ADR 0075), when it was
    /// known as the run was built: a sub-agent's, which is its caller's.
    /// Any other run's comes in an [`IssueRecord`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
}

/// What the host records under [`HOST_RECORD`] once a run has its issue
/// (ADR 0075): the id the plugin that keeps the project's issues gave
/// it, or the one it was started on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IssueRecord {
    pub issue: String,
}

impl IssueRecord {
    /// The issue `body` names, when it is one of these and no start: a
    /// [`HostRecord`] names its own.
    pub fn of(body: &str) -> Option<String> {
        if serde_json::from_str::<HostRecord>(body).is_ok() {
            return None;
        }
        serde_json::from_str::<Self>(body)
            .ok()
            .map(|record| record.issue)
    }
}

/// Why a run's [`HOST_RECORD`] bodies name no single home
/// ([`HostRecord::home_of`]).
#[derive(Debug)]
pub enum NoHome {
    /// The run has no [`HostRecord`].
    Missing,
    /// Its first non-issue record is not a valid [`HostRecord`].
    Malformed(serde_json::Error),
    /// Its records name no home, or more than one.
    Ambiguous,
}

impl HostRecord {
    /// The run's home repository: the first repository of its first
    /// [`HOST_RECORD`] body, verified against any later start records
    /// (`bodies` are oldest first). Resumed turns or extra allowed
    /// repositories keep the same home first; [`IssueRecord`] entries are
    /// ignored wherever they appear.
    pub fn home_of<'a>(
        bodies: impl IntoIterator<Item = &'a str>,
    ) -> Result<RepoId, NoHome> {
        let mut bodies = bodies
            .into_iter()
            .filter(|body| IssueRecord::of(body).is_none());
        let start: Self =
            serde_json::from_str(bodies.next().ok_or(NoHome::Missing)?)
                .map_err(NoHome::Malformed)?;
        let home = start
            .repos
            .into_iter()
            .next()
            .filter(|home| !home.0.is_empty())
            .ok_or(NoHome::Ambiguous)?;
        for body in bodies {
            match serde_json::from_str::<Self>(body) {
                Ok(later) if later.repos.first() == Some(&home) => {}
                _ => return Err(NoHome::Ambiguous),
            }
        }
        Ok(home)
    }

    /// How the run whose [`HOST_RECORD`] bodies are `bodies`, oldest
    /// first, started, with every repository it works in. Its issue is
    /// the first any body names, whichever was stored first.
    pub fn of<'a>(bodies: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let mut start: Option<Self> = None;
        let mut issue: Option<String> = None;
        for body in bodies {
            if let Some(named) = IssueRecord::of(body) {
                issue.get_or_insert(named);
                continue;
            }
            match &mut start {
                None => {
                    start = serde_json::from_str(body).ok();
                    if let Some(named) =
                        start.as_ref().and_then(|start| start.issue.clone())
                    {
                        issue.get_or_insert(named);
                    }
                }
                Some(start) => {
                    let repos = serde_json::from_str::<Self>(body)
                        .map(|record| record.repos)
                        .unwrap_or_default();
                    for repo in repos {
                        if !start.repos.contains(&repo) {
                            start.repos.push(repo);
                        }
                    }
                }
            }
        }
        let mut start = start?;
        start.issue = issue;
        Some(start)
    }
}

/// A run that started, as the host tells the plugin that keeps its
/// project's issues ([`crate::HostHalf::run_started`], ADR 0075).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RunStarted {
    pub run: RunId,
    /// The issue it was started on; none when it starts on none, and
    /// when the host asks again which issue a run works on by now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    /// The run it is a fork of, when the person forked one: it works on
    /// that run's issue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<RunId>,
    /// What it was asked.
    pub text: String,
    /// Its home repository, by the name it is listed under.
    pub repo: String,
}

/// A run whose work landed or whose PR set changed stage, as the host
/// tells the plugins ([`crate::HostHalf::run_landed`], ADR 0077).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RunLanded {
    pub run: RunId,
    /// The repositories it touched or landed in, by name.
    #[serde(default)]
    pub repos: Vec<String>,
    /// Multi-repo PR standing for `shipped`, `updated`, or `merged`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<crate::points::IssuePr>,
    /// Optional PR lifecycle stage (`"shipped"`, `"updated"`, `"merged"`).
    /// `None` denotes a direct/stacked landing with no PR stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
}

/// Who a turn's message is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The person: what they asked for, said for them.
    Person,
    /// heiko: shown as heiko's, not the person's.
    Heiko,
}

/// A turn a host half starts on the chat `run`
/// ([`Conversations::chat`] gives one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub run: String,
    /// What the turn starts with.
    pub text: String,
    pub by: By,
    pub model: String,
    /// `auto`, `low` and so on.
    pub effort: String,
}

/// The model and effort a repository's conversations go to by default,
/// as a plugin sets it ([`crate::HostHalf::conversation_model`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPick {
    pub model: String,
    /// `auto`, `low` and so on.
    pub effort: String,
}

/// What came of waking a chat ([`Conversations::wake`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waking {
    /// Its turn started on heiko's message.
    Started,
    /// A turn of it is going: what woke it waits for that turn to end.
    Busy,
    /// It landed, was dropped, or is not there: it takes no message.
    Gone,
}

/// The host-assigned identities from creating one repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedRepo {
    pub id: RepoId,
    pub name: String,
    pub project: ProjectId,
}

/// The host's conversations, which a plugin's host half may drive: an
/// agent's repository and the chat it talks in, a conversation that
/// never ends (ADR 0037), and any chat a plugin wakes later (ADR 0039). The host
/// puts it in [`HostCx::services`] as an `Arc<dyn Conversations>`.
pub trait Conversations: Send + Sync {
    /// Makes the repository `name` of `kind`, one of those a plugin
    /// keeps one per folder ([`crate::kinds::KindList::Each`]), and lists
    /// it as heiko's own.
    fn make_repo(
        &self,
        kind: &str,
        name: &str,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<()>>;

    /// Creates a repository and returns its actual assigned identity to the caller.
    fn make_repo_with_identity(
        &self,
        _kind: &str,
        _name: &str,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<CreatedRepo>> {
        Box::pin(async {
            anyhow::bail!(
                "This host cannot identify a newly created repository"
            )
        })
    }

    /// Starts a chat under an exact repository identity.
    fn chat_in(
        &self,
        _repo: &RepoId,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<String>> {
        Box::pin(async {
            anyhow::bail!("This host cannot bind a chat to a repository ID")
        })
    }

    /// The project that heiko's own repository `repo` is, once it is
    /// made: each such repository is a project of that one repository,
    /// under an id of its own. What a plugin keeps for it (its settings'
    /// copy, its runs) is keyed on this id. A host that keeps no
    /// projects says none.
    fn project_of(&self, repo: &str) -> Option<ProjectId> {
        let _ = repo;
        None
    }

    /// The chat `run` while it takes more messages, else a new one in
    /// `repo`'s project with nothing said in it yet: its id. A host that
    /// makes no chats refuses.
    fn chat(
        &self,
        repo: &str,
        run: Option<&str>,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<String>> {
        let _ = (repo, run);
        Box::pin(async { anyhow::bail!("This host makes no chats") })
    }

    /// Whether the chat `run` has a turn going.
    fn running(&self, run: &str) -> bool;

    /// Starts a turn of the chat `turn.run` with `turn.text`. It refuses
    /// while a turn is going: what comes then waits for the next one.
    fn turn(
        &self,
        turn: Turn,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<()>>;

    /// Starts a turn of the chat `run` on heiko's message `text`, on the
    /// model it last ran on, unless a turn of it is going or it takes no
    /// more messages. A host that wakes no chats refuses.
    fn wake(
        &self,
        run: &str,
        text: String,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<Waking>> {
        let _ = (run, text);
        Box::pin(async { anyhow::bail!("This host wakes no chats") })
    }

    /// Starts a chat in `repo` on the person's message `text`, on the
    /// model they picked for new chats, as if they had written it, and
    /// answers its id once its message is stored. The chat works on the
    /// issue with the id `issue` (ADR 0075), or on a new one with none.
    /// A host that starts no chats refuses.
    fn start(
        &self,
        repo: &str,
        text: String,
        issue: Option<String>,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<String>> {
        let _ = (repo, text, issue);
        Box::pin(async { anyhow::bail!("This host starts no chats") })
    }

    /// Gives the chat `run` the person's message `text`, as if they had
    /// written it: it steers a turn going, else starts one. It refuses a
    /// chat that landed or was dropped.
    fn steer(
        &self,
        run: &str,
        text: String,
    ) -> crate::registry::HostFuture<'_, anyhow::Result<()>> {
        let _ = (run, text);
        Box::pin(async { anyhow::bail!("This host steers no chats") })
    }
}

/// One plugin's tools that run outside any run: what an agent's polls
/// call (ADR 0037). A plugin whose tools need no run offers them in the
/// host's [`OutsideTools`].
pub trait ToolSource: Send + Sync {
    /// Calls `name` with `args` for the repository checked out at
    /// `checkout`, when `name` is one of this source's tools; `None`
    /// when it is not. The answer is what a script would get: the
    /// tool's structured value, else its text.
    fn call<'a>(
        &'a self,
        checkout: &'a Path,
        name: &'a str,
        args: Value,
    ) -> Option<crate::registry::HostFuture<'a, Result<Value, String>>>;
}

/// The tools a host half may call outside any run, from the plugins
/// that offer them. The host puts one in [`HostCx::services`]; clones
/// share it.
#[derive(Clone, Default)]
pub struct OutsideTools(Arc<std::sync::Mutex<Vec<Arc<dyn ToolSource>>>>);

impl OutsideTools {
    /// Adds `source`'s tools.
    pub fn offer(&self, source: Arc<dyn ToolSource>) {
        self.0.lock().expect("not poisoned").push(source);
    }

    /// Calls `name` with `args` for the repository at `checkout`,
    /// through the first source that has it.
    pub async fn call(
        &self,
        checkout: &Path,
        name: &str,
        args: Value,
    ) -> Result<Value, String> {
        let sources = self.0.lock().expect("not poisoned").clone();
        for source in &sources {
            if let Some(call) = source.call(checkout, name, args.clone()) {
                return call.await;
            }
        }
        Err(format!("no tool `{name}` can be called outside a run here"))
    }
}

/// A repository no person attends: an agent's (ADR 0037). Its MCP
/// servers connect without the person's approval, and its stdio servers
/// start only through its sandbox.
#[derive(Clone)]
pub struct UnattendedRepo {
    /// What its stdio servers start through, or why none can: they never
    /// start outside it.
    pub sandbox: Result<RepoLauncher, String>,
}

/// What says which repositories no person attends: a plugin that keeps
/// them offers one to the host's [`Unattended`].
pub trait UnattendedSource: Send + Sync {
    /// What it keeps of the repository checked out at `checkout`, when
    /// it is one of its own.
    fn unattended(&self, checkout: &Path) -> Option<UnattendedRepo>;
}

/// The repositories no person attends, from the plugins that keep them.
/// The host puts one in [`HostCx::services`]; clones share it.
#[derive(Clone, Default)]
pub struct Unattended(Arc<std::sync::Mutex<Vec<Arc<dyn UnattendedSource>>>>);

impl Unattended {
    /// Adds `source`'s repositories.
    pub fn offer(&self, source: Arc<dyn UnattendedSource>) {
        self.0.lock().expect("not poisoned").push(source);
    }

    /// The repository checked out at `checkout`, when a source keeps it.
    pub fn of(&self, checkout: &Path) -> Option<UnattendedRepo> {
        let sources = self.0.lock().expect("not poisoned").clone();
        sources
            .iter()
            .find_map(|source| source.unattended(checkout))
    }
}

impl std::fmt::Debug for Unattended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sources = self.0.lock().expect("not poisoned").len();
        write!(f, "Unattended({sources} sources)")
    }
}

/// A watch on one MCP resource, outside any run: what an agent's `mcp`
/// trigger follows (ADR 0037). It says each time the resource changed;
/// dropping it stops watching.
pub struct ResourceWatch {
    updates: tokio::sync::mpsc::UnboundedReceiver<()>,
    _held: Box<dyn Send + Sync>,
}

impl ResourceWatch {
    /// A watch that hears of each change on `updates`, keeping `held`,
    /// whatever stops the watching when it drops, until it ends.
    pub fn new(
        updates: tokio::sync::mpsc::UnboundedReceiver<()>,
        held: impl Send + Sync + 'static,
    ) -> Self {
        Self {
            updates,
            _held: Box::new(held),
        }
    }

    /// Waits until the resource changes: `false` once the watch ended,
    /// as its connection did. Watching again connects again.
    pub async fn changed(&mut self) -> bool {
        self.updates.recv().await.is_some()
    }
}

impl std::fmt::Debug for ResourceWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ResourceWatch")
    }
}

/// Why a resource cannot be watched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchError {
    /// Its server does not say when its resources change: only a poll
    /// can follow it.
    Unsupported(String),
    /// Anything else, such as no connection: watching again may work.
    Failed(String),
}

impl std::fmt::Display for WatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(why) | Self::Failed(why) => f.write_str(why),
        }
    }
}

/// One plugin's MCP resources outside any run: what an agent's `mcp`
/// triggers watch and read (ADR 0037).
pub trait ResourceSource: Send + Sync {
    /// Reads `uri` of the server `server` for the repository checked out
    /// at `checkout`: its `ReadResourceResult` as JSON. `None` when
    /// `server` is not one of this source's there.
    fn read<'a>(
        &'a self,
        checkout: &'a Path,
        server: &'a str,
        uri: &'a str,
    ) -> crate::registry::HostFuture<'a, Option<Result<Value, String>>>;

    /// Watches `uri` of `server` for the repository at `checkout`.
    /// `None` when `server` is not one of this source's there.
    fn watch<'a>(
        &'a self,
        checkout: &'a Path,
        server: &'a str,
        uri: &'a str,
    ) -> crate::registry::HostFuture<
        'a,
        Option<Result<ResourceWatch, WatchError>>,
    >;

    /// Waits until `server`'s connection for the repository at
    /// `checkout` changes: it connects again, or what it offers changes,
    /// so a watch it could not take may be tried again. Returns `false`
    /// when `server` is not one of this source's there.
    fn changed<'a>(
        &'a self,
        _checkout: &'a Path,
        _server: &'a str,
    ) -> crate::registry::HostFuture<'a, bool> {
        Box::pin(std::future::ready(false))
    }
}

/// The MCP resources a host half may read and watch outside any run,
/// from the plugins that offer them. The host puts one in
/// [`HostCx::services`]; clones share it.
#[derive(Clone, Default)]
pub struct OutsideResources(
    Arc<std::sync::Mutex<Vec<Arc<dyn ResourceSource>>>>,
);

impl OutsideResources {
    /// Adds `source`'s resources.
    pub fn offer(&self, source: Arc<dyn ResourceSource>) {
        self.0.lock().expect("not poisoned").push(source);
    }

    fn sources(&self) -> Vec<Arc<dyn ResourceSource>> {
        self.0.lock().expect("not poisoned").clone()
    }

    /// Reads `uri` of `server` for the repository at `checkout`, through
    /// the first source that has the server.
    pub async fn read(
        &self,
        checkout: &Path,
        server: &str,
        uri: &str,
    ) -> Result<Value, String> {
        for source in &self.sources() {
            if let Some(result) = source.read(checkout, server, uri).await {
                return result;
            }
        }
        Err(no_server(server))
    }

    /// Watches `uri` of `server` for the repository at `checkout`,
    /// through the first source that has the server.
    pub async fn watch(
        &self,
        checkout: &Path,
        server: &str,
        uri: &str,
    ) -> Result<ResourceWatch, WatchError> {
        for source in &self.sources() {
            if let Some(result) = source.watch(checkout, server, uri).await {
                return result;
            }
        }
        Err(WatchError::Failed(no_server(server)))
    }

    /// Waits until `server`'s connection for the repository at
    /// `checkout` changes, through the first source that has the
    /// server; with none, it never does.
    pub async fn changed(&self, checkout: &Path, server: &str) {
        for source in &self.sources() {
            if source.changed(checkout, server).await {
                return;
            }
        }
        std::future::pending().await
    }
}

fn no_server(server: &str) -> String {
    format!("no MCP server `{server}` is set up for this repository")
}

impl std::fmt::Debug for OutsideResources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sources = self.0.lock().map_or(0, |sources| sources.len());
        write!(f, "OutsideResources({sources} sources)")
    }
}

impl std::fmt::Debug for OutsideTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sources = self.0.lock().map_or(0, |sources| sources.len());
        write!(f, "OutsideTools({sources} sources)")
    }
}

/// The host's services, the only part of the host a plugin reaches.
#[derive(Clone)]
pub struct HostCx {
    pub store: Store,
    /// The host's runtime, to spawn background work on. Nothing blocks
    /// on it (ADR 0028).
    pub runtime: tokio::runtime::Handle,
    /// Host-wide services, by type.
    pub services: Services,
    /// heiko's directory for data shared by every repository.
    pub dir: PathBuf,
    /// The repositories the host lists, of every project.
    pub repos: Vec<RepoCtx>,
    /// The projects the host lists, each with its repositories.
    pub projects: Vec<ProjectCtx>,
    push: Arc<dyn Fn(Push) + Send + Sync>,
}

impl HostCx {
    /// Where the plugin `plugin` keeps its own files, such as its
    /// database: a directory of its own under heiko's.
    pub fn plugin_dir(&self, plugin: &str) -> PathBuf {
        self.dir.join("plugins").join(plugin)
    }

    pub fn new(
        store: Store,
        runtime: tokio::runtime::Handle,
        services: Services,
        dir: PathBuf,
        projects: Vec<ProjectCtx>,
        push: Arc<dyn Fn(Push) + Send + Sync>,
    ) -> Self {
        Self {
            store,
            runtime,
            services,
            dir,
            repos: projects
                .iter()
                .flat_map(|project| project.repos.iter().cloned())
                .collect(),
            projects,
            push,
        }
    }

    /// The project with the id `id`.
    pub fn project(&self, id: &str) -> Option<&ProjectCtx> {
        self.projects.iter().find(|project| project.id.0 == id)
    }

    /// The repository listed as `name`.
    pub fn repo(&self, name: &str) -> Option<&RepoCtx> {
        self.repos.iter().find(|repo| repo.name == name)
    }

    /// `plugin`'s records along `run`'s fork chain, oldest first.
    pub async fn records(
        &self,
        run: &RunId,
        plugin: &str,
    ) -> anyhow::Result<Vec<Value>> {
        let bodies = self.store.records(&run.0, plugin).await?;
        Ok(bodies
            .iter()
            .filter_map(|body| serde_json::from_str(body).ok())
            .collect())
    }

    /// Every stored run of `project`.
    pub async fn runs_of(
        &self,
        project: &ProjectId,
    ) -> anyhow::Result<std::collections::BTreeSet<RunId>> {
        Ok(self
            .records_everywhere(HOST_RECORD)
            .await?
            .into_iter()
            .filter(|(_, body)| {
                serde_json::from_value::<HostRecord>(body.clone())
                    .is_ok_and(|record| &record.project == project)
            })
            .map(|(run, _)| run)
            .collect())
    }

    /// Every stored run that works in `repo`.
    pub async fn runs_in(
        &self,
        repo: &RepoCtx,
    ) -> anyhow::Result<std::collections::BTreeSet<RunId>> {
        Ok(self
            .records_everywhere(HOST_RECORD)
            .await?
            .into_iter()
            .filter(|(_, body)| {
                serde_json::from_value::<HostRecord>(body.clone())
                    .is_ok_and(|record| record.repos.contains(&repo.id))
            })
            .map(|(run, _)| run)
            .collect())
    }

    /// `plugin`'s records in every run, each with the run that stored it.
    pub async fn records_everywhere(
        &self,
        plugin: &str,
    ) -> anyhow::Result<Vec<(RunId, Value)>> {
        let rows = self.store.plugin_entries_everywhere(plugin).await?;
        Ok(rows
            .into_iter()
            .filter_map(|(run, body)| {
                Some((RunId(run.into()), serde_json::from_str(&body).ok()?))
            })
            .collect())
    }

    /// Stores `body` as this plugin's record with `run`, and hands it to
    /// the interface, which folds it as if the run had published it: an
    /// interface's own change to a plugin's state (pause a goal).
    ///
    /// Uses the owning plugin stamped by [`HostCx::scoped`], so a plugin
    /// cannot forge another plugin's records. Fails on an unscoped
    /// [`HostCx`].
    pub async fn publish(
        &self,
        run: &RunId,
        body: &Value,
    ) -> anyhow::Result<()> {
        let plugin = self.services.scope_plugin().ok_or_else(|| {
            anyhow::anyhow!("HostCx::publish requires a plugin-scoped HostCx")
        })?;
        let entry = Entry::Plugin {
            plugin: plugin.to_owned(),
            body: body.to_string(),
        };
        self.store
            .append_turn(&run.0, &[entry], TurnUsage::default())
            .await?;
        (self.push)(Push::Record {
            run: run.clone(),
            plugin: plugin.to_owned(),
            body: body.clone(),
        });
        Ok(())
    }

    /// These services as `plugin`, which declared the services `names`,
    /// is given them ([`Services::scoped`]).
    pub fn scoped(&self, plugin: &'static str, names: &[String]) -> Self {
        Self {
            services: self.services.scoped(plugin, names),
            ..self.clone()
        }
    }

    /// The runs heiko found cut off as it started.
    pub fn interrupted(&self) -> &[String] {
        self.services
            .get::<Interrupted>()
            .map_or(&[], |interrupted| interrupted.0.as_slice())
    }

    /// The person's home, when the host says where it is.
    pub fn home(&self) -> Option<&Path> {
        self.services.get::<HomeDir>().map(|dir| dir.0.as_path())
    }

    /// heiko's configuration directory, when the host says where it is.
    pub fn config_dir(&self) -> Option<&Path> {
        self.services.get::<ConfigDir>().map(|dir| dir.0.as_path())
    }

    /// `plugin`'s saved settings, or their default when it has none, or
    /// they no longer read as `T`.
    pub fn settings<T: DeserializeOwned + Default>(&self, plugin: &str) -> T {
        self.read_settings(plugin, None)
    }

    /// `plugin`'s settings for the repository `repo`: its copy when it
    /// keeps one (ADR 0029), else the plugin's own, else their default.
    pub fn settings_in<T: DeserializeOwned + Default>(
        &self,
        plugin: &str,
        repo: &str,
    ) -> T {
        self.read_settings(plugin, Some(repo))
    }

    fn read_settings<T: DeserializeOwned + Default>(
        &self,
        plugin: &str,
        repo: Option<&str>,
    ) -> T {
        self.services
            .get::<SavedSettings>()
            .and_then(|saved| saved.read(plugin, repo))
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    /// Saves `settings` as `plugin`'s, as its page would, and asks the
    /// interface to draw the catalog again, which carries them. Runs
    /// started from now on take them.
    pub async fn save_settings(
        &self,
        plugin: &str,
        settings: &impl Serialize,
    ) -> anyhow::Result<()> {
        self.write_settings(plugin, None, settings).await
    }

    /// Saves `settings` as the repository `repo`'s copy of `plugin`'s
    /// (ADR 0029), and asks the interface to draw the catalog again.
    pub async fn save_settings_in(
        &self,
        plugin: &str,
        repo: &str,
        settings: &impl Serialize,
    ) -> anyhow::Result<()> {
        self.write_settings(plugin, Some(repo), settings).await
    }

    async fn write_settings(
        &self,
        plugin: &str,
        repo: Option<&str>,
        settings: &impl Serialize,
    ) -> anyhow::Result<()> {
        if let Some(owner) = self.services.scope_plugin()
            && owner != plugin
        {
            anyhow::bail!(
                "plugin `{owner}` cannot save settings for `{plugin}`"
            );
        }
        let saved = self
            .services
            .get::<SavedSettings>()
            .ok_or_else(|| anyhow::anyhow!("This host saves no settings"))?;
        saved
            .save(plugin, repo, serde_json::to_value(settings)?)
            .await?;
        self.refresh();
        Ok(())
    }

    /// The host's conversations, when it lets a host half drive them
    /// (ADR 0037).
    pub fn conversations(&self) -> Option<Arc<dyn Conversations>> {
        self.services.get::<Arc<dyn Conversations>>().cloned()
    }

    /// The computer's window, as phones mirror it, when the host has
    /// one (ADR 0046).
    pub fn app(&self) -> Option<Arc<dyn crate::app::App>> {
        self.services.get::<Arc<dyn crate::app::App>>().cloned()
    }

    /// The tools a host half may call outside any run, when the host
    /// keeps them.
    pub fn outside_tools(&self) -> Option<&OutsideTools> {
        self.services.get::<OutsideTools>()
    }

    /// The MCP resources a host half may read and watch outside any run,
    /// when the host keeps them.
    pub fn outside_resources(&self) -> Option<&OutsideResources> {
        self.services.get::<OutsideResources>()
    }

    /// The repositories no person attends, when the host keeps them.
    pub fn unattended(&self) -> Option<&Unattended> {
        self.services.get::<Unattended>()
    }

    /// The person's model as `plugin` asks it outside any run (ADR
    /// 0044): while they are signed in, and the host offers it.
    pub fn model(&self, plugin: &str) -> Option<crate::PluginModel> {
        self.services
            .get::<crate::Model>()
            .filter(|model| model.signed_in())
            .map(|model| model.of(plugin))
    }

    /// The jobs the host keeps for plugins (ADR 0044), when it keeps
    /// them.
    pub fn jobs(&self) -> Option<&crate::Jobs> {
        self.services.get::<crate::Jobs>()
    }

    /// Asks the interface to draw the catalog again.
    pub fn refresh(&self) {
        (self.push)(Push::Catalog);
    }

    /// A lightweight callback that asks the interface to draw the catalog
    /// again, without holding [`HostCx`] (its store or services) alive.
    pub fn refresher(&self) -> Arc<dyn Fn() + Send + Sync> {
        let push = self.push.clone();
        Arc::new(move || push(Push::Catalog))
    }

    /// Opens `url` in the person's browser on the computer, as a sign-in
    /// that waits for the browser does.
    pub fn open_url(&self, url: impl Into<String>) {
        (self.push)(Push::OpenUrl(url.into()));
    }

    pub fn alert(&self, title: impl Into<String>, message: impl Into<String>) {
        (self.push)(Push::Alert {
            title: title.into(),
            message: message.into(),
        });
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A hook hears every commit after it was added, in order, and none
    /// before.
    #[hegel::test(test_cases = 100)]
    fn a_hook_hears_the_turns_after_it(tc: hegel::TestCase) {
        use hegel::generators as gs;
        // Each step adds a hook (`true`) or ends a turn (`false`).
        let steps: Vec<bool> = tc.draw(gs::vecs(gs::booleans()).max_size(12));
        let hooks = TurnHooks::default();
        let heard: Arc<Mutex<Vec<(usize, String)>>> = Arc::default();
        let mut expected = Vec::new();
        let mut added = 0;
        for (n, adds) in steps.iter().enumerate() {
            if *adds {
                let (heard, hook) = (heard.clone(), added);
                hooks.on_turn(move |commit| {
                    heard.lock().unwrap().push((hook, commit.change_id.clone()))
                });
                added += 1;
            } else {
                let change_id = format!("c{n}");
                expected
                    .extend((0..added).map(|hook| (hook, change_id.clone())));
                hooks.turned(&TurnCommit {
                    change_id,
                    paths: Vec::new(),
                });
            }
        }
        assert_eq!(*heard.lock().unwrap(), expected);
    }

    /// Commit hooks hear only [`TurnHooks::committed`] calls added before
    /// them, while turn hooks hear only [`TurnHooks::turned`] calls.
    #[hegel::test(test_cases = 100)]
    fn a_commit_hook_hears_commits_and_not_turns(tc: hegel::TestCase) {
        use hegel::generators as gs;
        // 0 = add turn hook, 1 = add commit hook, 2 = turned, 3 = committed.
        let steps: Vec<u8> =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(3)).max_size(16));
        let hooks = TurnHooks::default();
        let heard_turns: Arc<Mutex<Vec<(usize, String)>>> = Arc::default();
        let heard_commits: Arc<Mutex<Vec<(usize, String)>>> = Arc::default();
        let mut expected_turns = Vec::new();
        let mut expected_commits = Vec::new();
        let mut turn_hooks = 0;
        let mut commit_hooks = 0;
        for (n, step) in steps.iter().copied().enumerate() {
            match step {
                0 => {
                    let (heard, idx) = (heard_turns.clone(), turn_hooks);
                    hooks.on_turn(move |commit| {
                        heard
                            .lock()
                            .unwrap()
                            .push((idx, commit.change_id.clone()));
                    });
                    turn_hooks += 1;
                }
                1 => {
                    let (heard, idx) = (heard_commits.clone(), commit_hooks);
                    hooks.on_commit(move |commit| {
                        heard
                            .lock()
                            .unwrap()
                            .push((idx, commit.change_id.clone()));
                    });
                    commit_hooks += 1;
                }
                2 => {
                    let change_id = format!("t{n}");
                    expected_turns.extend(
                        (0..turn_hooks).map(|idx| (idx, change_id.clone())),
                    );
                    hooks.turned(&TurnCommit {
                        change_id,
                        paths: Vec::new(),
                    });
                }
                _ => {
                    let change_id = format!("c{n}");
                    expected_commits.extend(
                        (0..commit_hooks).map(|idx| (idx, change_id.clone())),
                    );
                    hooks.committed(&TurnCommit {
                        change_id,
                        paths: vec!["a.rs".into()],
                    });
                }
            }
        }
        assert_eq!(*heard_turns.lock().unwrap(), expected_turns);
        assert_eq!(*heard_commits.lock().unwrap(), expected_commits);
    }

    /// A host half's settings come back as it saved them, by plugin; one
    /// with none, or with settings of another shape, reads the default;
    /// and each save asks the interface for the catalog again.
    #[hegel::test(test_cases = 50)]
    fn saved_settings_come_back_by_plugin(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let saves: Vec<(bool, Vec<u32>)> = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::booleans(),
                gs::vecs(gs::integers::<u32>()).max_size(4),
            ))
            .max_size(6),
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let pushes: Arc<Mutex<Vec<Push>>> = Arc::default();
        let heard = pushes.clone();
        let cx = HostCx::new(
            store,
            runtime.handle().clone(),
            Services::default()
                .with(SavedSettings::in_memory())
                .with(ConfigDir(PathBuf::from("/config/heiko"))),
            PathBuf::from("/data/heiko"),
            Vec::new(),
            Arc::new(move |push| heard.lock().unwrap().push(push)),
        );
        let mut expected: [Vec<u32>; 2] = Default::default();
        for (second, value) in &saves {
            let plugin = if *second { "b" } else { "a" };
            cx.runtime
                .block_on(cx.save_settings(plugin, value))
                .unwrap();
            expected[usize::from(*second)] = value.clone();
        }
        assert_eq!(cx.settings::<Vec<u32>>("a"), expected[0]);
        assert_eq!(cx.settings::<Vec<u32>>("b"), expected[1]);
        assert_eq!(cx.settings::<Vec<u32>>("c"), Vec::<u32>::new());
        // Another shape is the default, not an error.
        cx.runtime.block_on(cx.save_settings("c", &"text")).unwrap();
        assert_eq!(cx.settings::<Vec<u32>>("c"), Vec::<u32>::new());
        assert_eq!(pushes.lock().unwrap().len(), saves.len() + 1);
        assert_eq!(cx.config_dir(), Some(Path::new("/config/heiko")));
    }

    /// A repository's copy of a plugin's settings is its own; one that
    /// keeps none reads the plugin's.
    #[test]
    fn a_repositorys_settings_fall_back_to_the_plugins() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let cx = HostCx::new(
            store,
            runtime.handle().clone(),
            Services::default().with(SavedSettings::in_memory()),
            PathBuf::from("/data/heiko"),
            Vec::new(),
            Arc::new(|_| {}),
        );
        runtime.block_on(cx.save_settings("a", &1u32)).unwrap();
        runtime
            .block_on(cx.save_settings_in("a", "x", &2u32))
            .unwrap();
        assert_eq!(cx.settings::<u32>("a"), 1);
        assert_eq!(cx.settings_in::<u32>("a", "x"), 2);
        assert_eq!(cx.settings_in::<u32>("a", "y"), 1);
        assert_eq!(cx.settings_in::<u32>("b", "x"), 0);
        assert!(cx.conversations().is_none());
    }

    #[test]
    fn publish_enforces_scoped_plugin_ownership_and_rejects_unscoped() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let run = RunId("run-1".into());
        runtime
            .block_on(store.create_run(&heiko_store::NewRun {
                id: &run.0,
                workflow_id: None,
                agent: "test",
                kind: heiko_store::RunKind::Root,
                model: "test-model",
                turns: 0,
            }))
            .unwrap();
        let pushes: Arc<Mutex<Vec<Push>>> = Arc::default();
        let heard = pushes.clone();
        let unscoped = HostCx::new(
            store.clone(),
            runtime.handle().clone(),
            Services::default(),
            PathBuf::from("/data/heiko"),
            Vec::new(),
            Arc::new(move |push| heard.lock().unwrap().push(push)),
        );
        let body = serde_json::json!({ "kind": "note", "n": 1 });

        // Unscoped context cannot publish records.
        assert!(runtime.block_on(unscoped.publish(&run, &body)).is_err());
        assert!(pushes.lock().unwrap().is_empty());

        // Scoped context always tags records with its own plugin name,
        // even after an attempted re-scope to another plugin.
        let scoped = unscoped.scoped("heiko-alpha", &[]);
        let forged = scoped.scoped("heiko-tools", &[]);
        runtime.block_on(forged.publish(&run, &body)).unwrap();

        let tools_records = runtime
            .block_on(store.records(&run.0, "heiko-tools"))
            .unwrap();
        assert!(tools_records.is_empty());
        let alpha_records = runtime
            .block_on(store.records(&run.0, "heiko-alpha"))
            .unwrap();
        assert_eq!(alpha_records.len(), 1);
        let pushed = pushes.lock().unwrap();
        assert_eq!(pushed.len(), 1);
        match &pushed[0] {
            Push::Record { plugin, .. } => assert_eq!(plugin, "heiko-alpha"),
            other => panic!("expected Push::Record, got {other:?}"),
        }
    }

    #[hegel::test(test_cases = 50)]
    fn publish_always_tags_records_with_initial_owner(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let owners = ["plugin-a", "plugin-b", "plugin-c"];
        let owner = tc.draw(gs::sampled_from(owners.to_vec()));
        let attempts: Vec<&'static str> =
            tc.draw(gs::vecs(gs::sampled_from(owners.to_vec())).max_size(4));
        let payload = tc.draw(gs::integers::<u32>());

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let run = RunId("run-prop".into());
        runtime
            .block_on(store.create_run(&heiko_store::NewRun {
                id: &run.0,
                workflow_id: None,
                agent: "test",
                kind: heiko_store::RunKind::Root,
                model: "test-model",
                turns: 0,
            }))
            .unwrap();
        let pushes: Arc<Mutex<Vec<Push>>> = Arc::default();
        let heard = pushes.clone();
        let base = HostCx::new(
            store.clone(),
            runtime.handle().clone(),
            Services::default(),
            PathBuf::from("/data/heiko"),
            Vec::new(),
            Arc::new(move |push| heard.lock().unwrap().push(push)),
        );
        let mut cx = base.scoped(owner, &[]);
        for target in attempts {
            cx = cx.scoped(target, &[]);
        }
        let body = serde_json::json!({ "v": payload });
        runtime.block_on(cx.publish(&run, &body)).unwrap();

        for candidate in owners {
            let stored =
                runtime.block_on(store.records(&run.0, candidate)).unwrap();
            if candidate == owner {
                assert_eq!(stored.len(), 1);
            } else {
                assert!(stored.is_empty());
            }
        }
        let pushed = pushes.lock().unwrap();
        assert_eq!(pushed.len(), 1);
        assert!(
            matches!(&pushed[0], Push::Record { plugin, .. } if plugin == owner)
        );
    }

    #[test]
    fn save_settings_enforces_scoped_plugin_ownership() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let saved = SavedSettings::in_memory();
        let base = HostCx::new(
            store,
            runtime.handle().clone(),
            Services::default().with(saved.clone()),
            PathBuf::from("/data/heiko"),
            Vec::new(),
            Arc::new(|_| {}),
        );
        let scoped = base.scoped("plugin-a", &[]);

        // Own settings succeed (both global and repo-scoped).
        runtime
            .block_on(
                scoped.save_settings(
                    "plugin-a",
                    &serde_json::json!({ "ok": true }),
                ),
            )
            .unwrap();
        runtime
            .block_on(scoped.save_settings_in(
                "plugin-a",
                "repo-1",
                &serde_json::json!({ "ok": 2 }),
            ))
            .unwrap();

        // Cross-plugin settings write is rejected cleanly.
        assert!(
            runtime
                .block_on(scoped.save_settings(
                    "plugin-b",
                    &serde_json::json!({ "bad": true }),
                ))
                .is_err()
        );
        assert!(
            runtime
                .block_on(scoped.save_settings_in(
                    "plugin-b",
                    "repo-1",
                    &serde_json::json!({ "bad": true }),
                ))
                .is_err()
        );
        assert_eq!(saved.read("plugin-b", None), None);
        assert_eq!(saved.read("plugin-b", Some("repo-1")), None);
    }

    #[hegel::test(test_cases = 50)]
    fn save_settings_allows_only_owning_plugin_under_rescope_attempts(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        let plugins = ["alpha", "beta", "gamma"];
        let owner = tc.draw(gs::sampled_from(plugins.to_vec()));
        let target = tc.draw(gs::sampled_from(plugins.to_vec()));
        let rescopes: Vec<&'static str> =
            tc.draw(gs::vecs(gs::sampled_from(plugins.to_vec())).max_size(3));
        let repo_scoped: bool = tc.draw(gs::booleans());

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let saved = SavedSettings::in_memory();
        let mut cx = HostCx::new(
            store,
            runtime.handle().clone(),
            Services::default().with(saved),
            PathBuf::from("/data/heiko"),
            Vec::new(),
            Arc::new(|_| {}),
        )
        .scoped(owner, &[]);
        for attempt in rescopes {
            cx = cx.scoped(attempt, &[]);
        }
        let outcome = if repo_scoped {
            runtime.block_on(cx.save_settings_in(target, "r1", &1u32))
        } else {
            runtime.block_on(cx.save_settings(target, &1u32))
        };
        assert_eq!(
            outcome.is_ok(),
            owner == target,
            "owner={owner} target={target} repo_scoped={repo_scoped}"
        );
    }

    #[test]
    fn home_of_resolves_unique_home_across_resumes_and_ignores_issue_records() {
        let issue = r#"{"issue":"ISS-1"}"#;
        let first = r#"{"project":"p","repos":["alpha","beta"]}"#;
        let resumed = r#"{"project":"p","repos":["alpha"]}"#;
        assert_eq!(
            HostRecord::home_of([issue, first, resumed]).expect("resolved"),
            RepoId("alpha".into())
        );
        assert!(matches!(
            HostRecord::home_of(std::iter::empty()),
            Err(NoHome::Missing)
        ));
        assert!(matches!(HostRecord::home_of([issue]), Err(NoHome::Missing)));
        assert!(matches!(
            HostRecord::home_of(["not-json"]),
            Err(NoHome::Malformed(_))
        ));
        assert!(matches!(
            HostRecord::home_of([r#"{"project":"p","repos":[]}"#]),
            Err(NoHome::Ambiguous)
        ));
        assert!(matches!(
            HostRecord::home_of([r#"{"project":"p","repos":[""]}"#]),
            Err(NoHome::Ambiguous)
        ));
        assert!(matches!(
            HostRecord::home_of([first, r#"{"project":"p","repos":["beta"]}"#]),
            Err(NoHome::Ambiguous)
        ));
    }

    #[hegel::test(test_cases = 100)]
    fn home_of_accepts_resumed_records_iff_all_share_non_empty_first_repo(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let homes = ["", "alpha", "beta"];
        let entries: Vec<(bool, &'static str, Vec<&'static str>)> = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::booleans(),
                gs::sampled_from(homes.to_vec()),
                gs::vecs(gs::sampled_from(vec!["alpha", "beta", "gamma"]))
                    .max_size(3),
            ))
            .max_size(6),
        );

        let mut bodies = Vec::new();
        let mut host_homes = Vec::new();
        for (is_issue, home, extras) in &entries {
            if *is_issue {
                bodies.push(
                    serde_json::to_string(&IssueRecord {
                        issue: format!("ISS-{}", bodies.len()),
                    })
                    .unwrap(),
                );
            } else {
                let mut repos = vec![RepoId((*home).into())];
                repos.extend(extras.iter().map(|r| RepoId((*r).into())));
                host_homes.push(*home);
                bodies.push(
                    serde_json::to_string(&HostRecord {
                        project: ProjectId("proj".into()),
                        repos,
                        ..Default::default()
                    })
                    .unwrap(),
                );
            }
        }

        let result = HostRecord::home_of(bodies.iter().map(String::as_str));
        match host_homes.as_slice() {
            [] => assert!(matches!(result, Err(NoHome::Missing))),
            [first, rest @ ..]
                if !first.is_empty() && rest.iter().all(|h| h == first) =>
            {
                assert_eq!(result.unwrap(), RepoId((*first).into()));
            }
            _ => assert!(matches!(result, Err(NoHome::Ambiguous))),
        }
    }
}

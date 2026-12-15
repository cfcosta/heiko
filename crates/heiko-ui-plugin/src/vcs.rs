//! What the kernel knows of version control (ADR 0045): a run lands on
//! its parent (ADR 0009), and the VCS slot's plugin (heiko-vcs, on jj)
//! says how. These are the shapes a landing has, the tools a run
//! proposes its landing and starts a sub-agent with, and the [`VCS`]
//! slot the host reaches a repository's code through.

use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_agent::{event::LimitKind, plugin::Plugin, tool::RunId};
use serde::{Deserialize, Serialize};

use crate::{
    CallData,
    ProjectId,
    RunKind,
    TurnHooks,
    registry::HostFuture,
    slots::Slot,
};

/// The tool a run proposes its landing with (ADR 0014).
pub const LAND: &str = "vcs_land";
/// The tool the model starts a sub-agent with.
pub const SPAWN: &str = "spawn";

/// The sub-agent a `spawn` call started.
pub fn spawned(data: &CallData) -> Option<RunId> {
    let result = data.result.as_ref().filter(|result| !result.error)?;
    let run = result.details.as_ref()?.get("run")?.as_str()?;
    Some(RunId(run.into()))
}

/// One change, as the tools describe it in `details`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ChangeInfo {
    /// The full change id, in jj's `k`-`z` letters.
    #[n(0)]
    pub change_id: String,
    /// The full commit id, in hex.
    #[n(1)]
    pub commit_id: String,
    #[n(2)]
    pub description: String,
    /// The change touches no files.
    #[n(3)]
    pub empty: bool,
    #[n(4)]
    pub conflict: bool,
    #[n(5)]
    pub immutable: bool,
    /// The change is this workspace's working copy (`@`).
    #[n(6)]
    pub working_copy: bool,
    /// More than one visible commit has this change id, so the change id
    /// names none of them: pass a commit id.
    #[n(7)]
    pub divergent: bool,
    /// The local bookmarks on this commit, such as `main`, sorted.
    #[n(8)]
    pub bookmarks: Vec<String>,
}

/// What landing a child did, or would do.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Landing {
    /// The child's changes as they are on the parent's stack after the
    /// landing, newest first. Empty when the child had nothing the
    /// parent lacks.
    #[n(0)]
    pub changes: Vec<ChangeInfo>,
    /// Unresolved paths in the parent's new newest commit, whether jj's
    /// native materialization contains markers or not.
    #[n(1)]
    pub conflicts: Vec<String>,
    /// The parent's newest commit after the landing, in hex.
    #[n(2)]
    pub head: String,
}

/// The record a landing leaves in its parent:
/// enough to draw its card again when the parent comes back from
/// history.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct LandingRecord {
    #[n(0)]
    pub from: String,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub landing: Landing,
    /// heiko closed in the middle of the landing, and finished it at its
    /// next start.
    #[n(3)]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recovered: bool,
    /// The chat landed what it had and went on (ADR 0034): it did not
    /// close.
    #[n(4)]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept: bool,
    /// The repository it landed in, by id, when that is not the home
    /// of the chat that landed but one it was allowed into (ADR 0075).
    #[n(5)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

pub use heiko_ui_data::diff::ChangeKind;

/// One changed path.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct FileChange {
    #[n(0)]
    pub path: String,
    #[n(1)]
    pub kind: ChangeKind,
}

/// One file's change between two commits ([`Repository::diff`]).
#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct FileDiff {
    #[n(0)]
    pub path: String,
    #[n(1)]
    pub kind: ChangeKind,
    #[n(2)]
    pub added: usize,
    #[n(3)]
    pub removed: usize,
    /// The file's unified diff, as `git diff` writes it.
    #[n(4)]
    pub text: String,
}

/// One change on a run's stack, or on trunk.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct StackChange {
    #[n(0)]
    pub commit_id: String,
    #[n(1)]
    pub change_id: String,
    #[n(2)]
    pub description: String,
    #[n(3)]
    pub conflict: bool,
}

/// Canonical jj workspace name for `project`'s always-on megamerge
/// workspace (`heiko-megamerge-<project-id>`, ADR 0078 §1).
pub fn megamerge_workspace_name(project: &ProjectId) -> String {
    format!("heiko-megamerge-{}", project.0)
}

/// Resolution readiness of a conflicted path in the Workspace working copy.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolutionState {
    /// Working copy still has conflict markers or an unresolved tree value.
    #[default]
    #[n(0)]
    Unresolved,
    /// Working copy has clean resolved bytes on disk ready to fold into `M`.
    #[n(1)]
    ReadyToApply,
    /// Conflict is markerless (e.g. modify/delete, binary, symlink, or mode)
    /// and requires choosing an explicit resolution side.
    #[n(2)]
    MarkerlessNeedsChoice,
}

/// Explicit choice when applying a manual Workspace conflict resolution.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "snake_case")]
pub enum ManualConflictChoice {
    /// Fold the resolved bytes currently saved in the Workspace working copy.
    #[n(0)]
    WorkingCopy,
    /// Keep the present file version (for markerless conflicts).
    #[n(1)]
    KeepPresent,
    /// Remove the file in the resolved integration tree.
    #[n(2)]
    Delete,
}

/// Exact `(m_commit_id, wc_commit_id)` commits pinned at preflight or queue
/// time so later disk edits never silently join a confirmed route.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct PinnedPatch {
    #[n(0)]
    pub m_commit_id: String,
    #[n(1)]
    pub wc_commit_id: String,
}

/// A new file on disk omitted from a Jujutsu snapshot because it exceeded
/// `snapshot.max-new-file-size`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct OmittedLargeFile {
    #[n(0)]
    pub path: String,
    #[n(1)]
    pub size: u64,
    #[n(2)]
    pub max_size: u64,
}

/// One conflicted path in `M` with the active runs whose changes collide on it.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct MegamergeConflict {
    #[n(0)]
    pub path: String,
    #[n(1)]
    pub colliding_runs: Vec<RunId>,
    #[n(2)]
    #[serde(default)]
    pub resolution_state: ConflictResolutionState,
}

/// One changed path in `trunk..M` with the active runs that modified it.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct AttributedFileChange {
    #[n(0)]
    pub change: FileChange,
    #[n(1)]
    pub touched_by: Vec<RunId>,
}

/// Snapshot of a repository's megamerge commit `M` and user working range `M..=@`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct MegamergeStatus {
    #[n(0)]
    pub megamerge_commit_id: String,
    #[n(1)]
    pub megamerge_change_id: String,
    #[n(2)]
    pub wc_commit_id: String,
    #[n(3)]
    pub trunk_commit_id: String,
    #[n(4)]
    pub included_parents: Vec<(RunId, String)>,
    #[n(5)]
    pub conflicts: Vec<MegamergeConflict>,
    #[n(6)]
    pub dirty_changes: Vec<FileChange>,
    #[n(7)]
    pub user_commits_above_m: usize,
    #[n(8)]
    pub combined_changes: Vec<AttributedFileChange>,
    #[n(9)]
    #[serde(default)]
    pub un_rebased_runs: Vec<RunId>,
    #[n(10)]
    #[serde(default)]
    pub behind_commits: usize,
    #[n(11)]
    #[serde(default)]
    pub too_large: Vec<OmittedLargeFile>,
    /// Tracked paths living inside directories normally skipped by the
    /// filesystem watcher (`build`, `dist`, `target`, etc.).
    #[n(12)]
    #[serde(default)]
    pub tracked_ignored_paths: Vec<String>,
}

/// Non-mutating preflight check for routing `M..=@` onto `target_run`
/// (used to verify multi-repository atomicity before mutating any repo).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum MoveToRunPreflight {
    #[n(0)]
    Clean {
        #[n(0)]
        paths: Vec<String>,
        #[n(1)]
        status: MegamergeStatus,
    },
    #[n(1)]
    Empty {
        #[n(0)]
        status: MegamergeStatus,
    },
    #[n(2)]
    Conflicted {
        #[n(0)]
        paths: Vec<String>,
        #[n(1)]
        blocking_runs: Vec<RunId>,
    },
}

/// Outcome of routing `M..=@` onto `target_run` by minting a new commit.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum MoveToRunOutcome {
    #[n(0)]
    Moved {
        #[n(0)]
        commit_id: String,
        #[n(1)]
        change_id: String,
        #[n(2)]
        paths: Vec<String>,
        #[n(3)]
        status: MegamergeStatus,
    },
    #[n(1)]
    Empty {
        #[n(0)]
        status: MegamergeStatus,
    },
    #[n(2)]
    Conflicted {
        #[n(0)]
        paths: Vec<String>,
        #[n(1)]
        blocking_runs: Vec<RunId>,
    },
}

/// Outcome of extracting `M..=@` into a brand-new `Root` run off `trunk`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum ExtractToRunOutcome {
    #[n(0)]
    Extracted {
        #[n(0)]
        commit_id: String,
        #[n(1)]
        change_id: String,
        #[n(2)]
        paths: Vec<String>,
        #[n(3)]
        status: MegamergeStatus,
    },
    #[n(1)]
    Empty {
        #[n(0)]
        status: MegamergeStatus,
    },
    #[n(2)]
    DependsOnRuns {
        #[n(0)]
        paths: Vec<String>,
        #[n(1)]
        runs: Vec<RunId>,
    },
}

/// Outcome of rebasing idle runs onto `trunk` and refreshing `M`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct UpdateFromMainOutcome {
    #[n(0)]
    pub rebased_runs: Vec<RunId>,
    #[n(1)]
    pub conflicted_runs: Vec<(RunId, Vec<String>)>,
    #[n(2)]
    pub status: MegamergeStatus,
}

/// Where to push: the remote's URL, and the token that signs in to it
/// over HTTPS (GitHub reads it as the password of any user).
#[derive(Debug, Clone)]
pub struct Remote {
    pub url: String,
    pub token: Option<String>,
}

/// Where a run's later commits replay ([`Repository::replay_run`]): the
/// remote branch they went to before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct After {
    /// The branch's commit on the remote, in hex.
    pub head: String,
    /// The change id of the run's last commit in it.
    pub change_id: String,
    /// Source `commit_id`s (oldest first) of the commits already published to
    /// the pull request up to and including `change_id`.
    pub published_commits: Vec<String>,
}

/// Returned by [`Repository::replay_run`] when one or more commits that were
/// already published to an open pull request have been amended, rewritten, or
/// dropped from the run's stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedHistoryRewritten {
    pub expected: usize,
    pub matched: usize,
}

impl std::fmt::Display for PublishedHistoryRewritten {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Published pull request history was rewritten or dropped \
             (expected {} published commit(s), matched {}); cannot push \
             incrementally without reconciling the PR branch",
            self.expected, self.matched
        )
    }
}

impl std::error::Error for PublishedHistoryRewritten {}

/// Returned by [`Repository::replay_run`] when the requested incremental
/// replay base (`after.head`) is not present in the local checkout yet (for
/// example, an external commit pushed to the pull request branch on the forge).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingReplayBase {
    pub revision: String,
}

impl std::fmt::Display for MissingReplayBase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Pull request base revision {} is not present in the local checkout",
            self.revision
        )
    }
}

impl std::error::Error for MissingReplayBase {}

/// A run's commits replayed for a pull request
/// ([`Repository::replay_run`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replayed {
    /// The commit they went onto, in hex.
    pub onto: String,
    /// The commits that replayed, oldest first.
    pub commits: Vec<ReplayedCommit>,
    /// How many files the copies change, all together.
    pub changed: usize,
}

/// One of a run's commits, and its copy on the remote's trunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayedCommit {
    pub change: StackChange,
    /// The copy, in hex.
    pub copy: String,
    /// The lines the copy adds and removes.
    pub added: u32,
    pub removed: u32,
}

/// The trunk before and after an update, as full commit ids in hex, along
/// with the default branch name before and after when known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Updated {
    pub before: String,
    pub after: String,
    pub before_branch: Option<String>,
    pub after_branch: Option<String>,
}

impl Updated {
    pub fn changed(&self) -> bool {
        self.before != self.after || self.before_branch != self.after_branch
    }
}

/// The record namespace under which the active `heiko.vcs` slot filler
/// stores a run's [`Link`] records: the slot's own name, independent of
/// which plugin fills `heiko.vcs`.
pub const WORKSPACE_PLUGIN: &str = "heiko.vcs";

/// A turn, and the commit that holds the files it left. Stored as the
/// plugin's record after each turn, and for each change a landing
/// brought.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Link {
    #[n(0)]
    pub turn: u32,
    #[n(1)]
    pub workspace: String,
    #[n(2)]
    pub commit_id: String,
    #[n(3)]
    pub change_id: String,
    /// The turn changed files.
    #[n(4)]
    pub changed: bool,
    /// The child run whose landing put this change on the run's stack
    /// (ADR 0009); none for the run's own turns. A landing stores one
    /// link per change it brought, all with the run's latest turn.
    #[n(5)]
    pub from: Option<String>,
    /// The commit is a snapshot of `@` at the end of the turn, found by
    /// its commit id: `@` moves on under the same change id (ADR 0014).
    /// Otherwise it is a change, found by its change id.
    #[n(6)]
    #[serde(default)]
    pub snapshot: bool,
    /// The repository the commit is in, by id, when it is not the run's
    /// home: one the run was allowed into (ADR 0075).
    #[n(7)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

impl Link {
    /// Reads a link back from a stored record body.
    pub fn parse(body: &str) -> Option<Self> {
        serde_json::from_str(body).ok()
    }
}

/// The slot of the plugin that keeps the repositories' code.
pub const VCS: Slot<dyn Vcs> = Slot::new("heiko.vcs");

/// How [`Vcs::open`] comes to a repository's checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Open {
    /// The checkout is there already: a clone heiko made.
    Existing,
    /// Made empty the first time, with these files, by path and text:
    /// heiko's own repositories.
    OrInit(Vec<(String, String)>),
    /// Made the first time from the repository at this path.
    OrImport(PathBuf),
    /// A repository the person works on in place, set up before (ADR
    /// 0043): its folder, the main chat's workspace and where runs'
    /// workspaces go.
    Local {
        folder: PathBuf,
        main_dir: PathBuf,
        runs_dir: PathBuf,
    },
}

/// A folder on this computer that can be added as a repository worked
/// in place ([`Vcs::inspect`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalFolder {
    /// The repository's folder, with symbolic links resolved.
    pub root: PathBuf,
    /// The URL of its `origin` remote, when it has one.
    pub origin: Option<String>,
}

/// An existing in-place local setup recorded in a folder, e.g. left by a
/// prior setup whose catalog write failed or crashed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingLocalSetup {
    pub main_dir: PathBuf,
    pub runs_dir: PathBuf,
}

/// A step of setting a repository up in place ([`Vcs::setup_local`]),
/// heard before it starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupStep {
    /// Which step it is, from 0.
    pub at: usize,
    /// How many steps a setup has.
    pub of: usize,
    /// What it does, such as "snapshotting the working copy".
    pub doing: String,
}

/// A path and its raw bytes inside a repository tree.
pub type RepoFile = (String, Vec<u8>);

/// What keeps the repositories' code: what fills [`VCS`].
pub trait Vcs: Send + Sync {
    /// The checkout at `root`, opened, or made as `how` says.
    fn open<'a>(
        &'a self,
        root: &'a Path,
        how: Open,
    ) -> HostFuture<'a, anyhow::Result<Arc<dyn Repository>>>;

    /// Whether `root` holds a checkout.
    fn is_checkout(&self, root: &Path) -> bool;

    /// Makes a checkout at `root`, which holds none, by cloning `from`.
    /// On failure `root` is removed.
    fn clone_repository<'a>(
        &'a self,
        from: Remote,
        root: &'a Path,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// What the folder `folder` is, as a repository to add in place, or
    /// why it cannot be added: the plugin's refusal, which says what to
    /// add instead.
    fn inspect<'a>(
        &'a self,
        folder: &'a Path,
    ) -> HostFuture<'a, anyhow::Result<LocalFolder>>;

    /// A name for the runs' directory of the repository at `root`, under
    /// `runs`, which no directory there has.
    fn runs_dir_name(&self, runs: &Path, root: &Path) -> String;

    /// Sets the repository at `folder` up to work in where it is (ADR
    /// 0043), all or nothing: the main chat's workspace at `main_dir`
    /// and runs' under `runs_dir`. `progress` hears of each step before
    /// it starts, and stops the setup by breaking.
    fn setup_local<'a>(
        &'a self,
        folder: &'a Path,
        main_dir: PathBuf,
        runs_dir: PathBuf,
        progress: Box<dyn FnMut(SetupStep) -> ControlFlow<()> + Send>,
    ) -> HostFuture<'a, anyhow::Result<Arc<dyn Repository>>>;

    /// Reads an existing local setup recorded in `folder`, if any.
    fn existing_local_setup<'a>(
        &'a self,
        _folder: &'a Path,
    ) -> HostFuture<'a, anyhow::Result<Option<ExistingLocalSetup>>> {
        Box::pin(async { Ok(None) })
    }

    /// What a caller reads about its sub-agent's landing, after the
    /// sub-agent's answer: whether `limit` cut it short, how many changes
    /// landed, and the paths it left in conflict (`brought`).
    fn landing_note(
        &self,
        landing: &Landing,
        brought: &[String],
        limit: Option<LimitKind>,
    ) -> String;

    /// What a caller reads about a sub-agent kept off its work, after its
    /// answer: whether `limit` cut it short, and its `changes`.
    fn kept_note(&self, changes: &[String], limit: Option<LimitKind>)
    -> String;

    /// The VCS's words in the description of the kernel's `spawn` tool.
    fn spawn_notes(&self) -> SpawnNotes;
}

/// What the description of `spawn` says in the VCS's words
/// ([`Vcs::spawn_notes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnNotes {
    /// What the caller does before it spawns, such as "commit your work
    /// with `vcs_commit` first".
    pub commit_first: String,
    /// What the caller does with the commits of a sub-agent spawned not
    /// to land, and when they go.
    pub kept: String,
}

/// A run to make a workspace for ([`Repository::run_workspace`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSpec {
    /// The workspace's name, which no other run's workspace has.
    pub name: String,
    pub kind: RunKind,
}

/// A sub-agent's workspace ([`RunWorkspace::fork_child`]), and the
/// commit it starts on, in hex.
#[derive(Clone)]
pub struct ChildWorkspace {
    pub workspace: Arc<dyn RunWorkspace>,
    pub base: String,
}

/// A run's own workspace in a repository: where its files are, the
/// VCS's parts of its agent, and what becomes of its work as it ends.
pub trait RunWorkspace: Send + Sync {
    /// The workspace's name.
    fn name(&self) -> &str;

    /// Where the run's files are, once it has started.
    fn dir(&self) -> PathBuf;

    /// The run's turn hooks, which hear each turn's commit: the same the
    /// run's services hold.
    fn turns(&self) -> TurnHooks;

    /// The VCS's parts of the run's agent, in the order they go on it:
    /// its tools, with the landing tool the run's kind calls for, then
    /// the plugin that makes the workspace as the run starts, snapshots
    /// it each turn and commits what is left at the end.
    fn agent_plugins(&self) -> Vec<Box<dyn Plugin>>;

    /// Records the listed repository name of this workspace so VCS tools
    /// can address it by name (ADR 0076), not only by omitting
    /// `repository`.
    fn set_home_name(&self, _name: &str) {}

    /// Takes `other`, the run's workspace in the repository `repo` (its
    /// id) of the same VCS, which the run may work in beside this one,
    /// its home (ADR 0075): `other` is made now when the run is going,
    /// else as it starts. From then on the run's turns snapshot it and
    /// link to it too, its end commits what is left there, and the
    /// VCS's tools reach it by `name`, as the repository is listed.
    fn enter<'a>(
        &'a self,
        repo: &'a str,
        name: &'a str,
        other: Arc<dyn RunWorkspace>,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// This workspace, for the VCS that made it to know its own
    /// ([`RunWorkspace::enter`]).
    fn as_any(&self) -> &dyn std::any::Any;

    /// The paths the workspace's working copy holds in conflict.
    fn conflicts(&self) -> HostFuture<'_, anyhow::Result<Vec<String>>>;

    /// A workspace named `name` for a sub-agent of this run, on this
    /// run's newest commit; or why the run cannot spawn now, in the
    /// VCS's words.
    fn fork_child(
        &self,
        name: String,
    ) -> HostFuture<'_, Result<ChildWorkspace, String>>;

    /// Why the run's work cannot land, if it cannot: its end did not
    /// commit everything.
    fn unlandable(&self) -> HostFuture<'_, Option<String>>;

    /// Keeps `run`'s commits since `base` under its head and closes the
    /// workspace. Returns its changes, oldest first, by change id.
    fn keep_work<'a>(
        &'a self,
        run: &'a RunId,
        base: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>>;

    /// Drops `run`'s own changes since `base`, and closes it: its
    /// workspace and head go.
    fn drop_work<'a>(
        &'a self,
        run: &'a RunId,
        base: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// Zero-copy read-only tree reader over this workspace's VCS object store
    /// (for recursive RLM subsessions that inspect repo files without checking
    /// out a workspace).
    fn tree_reader(&self) -> Option<Arc<dyn RepoTreeReader>> {
        None
    }
}

/// Result of listing tracked repository files at a revision.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct RepoFileList {
    /// Resolved change ID of the revision that was read.
    #[n(0)]
    pub rev: String,
    /// Sorted repository-relative paths matching the requested prefix.
    #[n(1)]
    pub files: Vec<String>,
    /// Whether more paths existed beyond the requested limit.
    #[n(2)]
    pub truncated: bool,
}

/// Result of reading a line slice of a tracked repository file at a revision.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct RepoFileSlice {
    /// Resolved change ID of the revision that was read.
    #[n(0)]
    pub rev: String,
    /// Repository-relative path that was read.
    #[n(1)]
    pub path: String,
    /// UTF-8 text of the requested slice.
    #[n(2)]
    pub content: String,
    /// 1-based inclusive start line returned (0 if the file is empty).
    #[n(3)]
    pub start_line: usize,
    /// 1-based inclusive end line returned (0 if the file is empty).
    #[n(4)]
    pub end_line: usize,
    /// Total line count of the file.
    #[n(5)]
    pub total_lines: usize,
    /// Whether the slice was truncated by the byte cap or line range.
    #[n(6)]
    pub truncated: bool,
}

/// Zero-copy, read-only view of a repository's committed/working VCS tree
/// (no workspace checkout required).
pub trait RepoTreeReader: Send + Sync {
    /// Lists tracked file paths at `rev` (or the caller's workspace `@` when
    /// `None`), optionally filtered by path `prefix`, up to `limit` entries.
    fn list_files<'a>(
        &'a self,
        prefix: Option<&'a str>,
        rev: Option<&'a str>,
        limit: usize,
    ) -> HostFuture<'a, Result<RepoFileList, String>>;

    /// Reads a UTF-8 text slice of `path` at `rev` (or `@` when `None`),
    /// using 1-based inclusive `start_line..=end_line`.
    fn read_file<'a>(
        &'a self,
        path: &'a str,
        start_line: Option<usize>,
        end_line: Option<usize>,
        rev: Option<&'a str>,
    ) -> HostFuture<'a, Result<RepoFileSlice, String>>;
}

/// What a run's commits land on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Onto {
    /// Trunk's branch: the main chat's, which commits on it.
    Trunk,
    /// The run's own head.
    Run(RunId),
}

/// A run's newest commit, as a landing reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Newest {
    /// Its id, in hex.
    Commit(String),
    /// Its workspace holds work not committed, or files too large to
    /// keep: it has none to land yet.
    Uncommitted,
}

/// A landing to read or carry out ([`Repository::land`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Land {
    /// The child's newest commit, in hex.
    pub child: String,
    /// The parent's workspace, by name, where it lands.
    pub workspace: String,
    /// The parent's head, which moves to the landed commits.
    pub onto: Onto,
    /// It lands; otherwise it changes nothing and says what landing
    /// would do.
    pub confirm: bool,
}

/// A run thrown away ([`Repository::discard`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discard {
    pub run: RunId,
    /// Its parent's head: what the parent has stays.
    pub onto: Onto,
    /// Its workspace, by name, if it has one: it goes.
    pub workspace: Option<String>,
}

/// Where a run stands, as far as its workspaces and head go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It keeps them: running, or open, as a chat that can go on, or a
    /// sub-agent whose workspace was kept for recovery.
    Kept,
    /// Its work is on its parent now: they go, its commits stay.
    Landed,
    /// Its work is thrown away, as for a dropped chat or a sub-agent
    /// that failed or was cut off: they go, and so do its own commits.
    Discarded,
}

/// What a discarded run's commits are measured against: what its
/// parent has stays, and so does trunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keep {
    /// What this run's head has: the parent run's.
    Run(RunId),
    /// What this workspace's working copy has: the main chat's, which
    /// commits on trunk, and whose own commits trunk may be past.
    Workspace(String),
}

/// One run that may own workspaces and a head in a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    /// The run's id.
    pub run: String,
    pub standing: Standing,
    /// The workspaces it worked in, by name.
    pub workspaces: Vec<String>,
    /// For a discarded run: what stays when its commits go.
    pub keep: Keep,
}

/// What a repository holds of runs: the workspaces they work in, never
/// the main chat's nor one the person made, and the names of their
/// heads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Held {
    pub workspaces: Vec<String>,
    pub heads: Vec<String>,
}

/// Outcome of checking whether a landing for a given `child_head` already
/// committed in the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LandingLookup {
    /// A durable receipt or operation-log entry proved the landing committed
    /// and returned its [`Landing`] payload.
    Found(Landing),
    /// The entire reachable operation history was inspected and no landing
    /// for `child_head` exists.
    NotFound,
    /// No durable receipt was present and the operation history could not be
    /// exhaustively inspected; callers must not treat this as authorization
    /// to replay the landing.
    Inconclusive,
}

/// One repository's checkout, as the kernel asks it: its workspaces, and
/// its runs' landings.
pub trait Repository: Send + Sync {
    /// The name of the main chat's workspace.
    fn main_workspace(&self) -> &str;

    /// Where the workspace `name` is, whether or not it exists.
    fn workspace_dir(&self, name: &str) -> PathBuf;

    /// Where the checkout keeps its repository and runs' workspaces.
    fn root(&self) -> &Path;

    /// The name of trunk's branch, such as `main`.
    fn trunk_name(&self) -> HostFuture<'_, anyhow::Result<String>>;

    /// The commit `run`'s head names, in hex: none when it has no head,
    /// or its work was dropped.
    fn run_head<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>>;

    /// `links` with each commit moved to where its change is now, as a
    /// rewrite leaves it. A turn's snapshot stays the commit it is.
    fn current(
        &self,
        links: Vec<Link>,
    ) -> HostFuture<'_, anyhow::Result<Vec<Link>>>;

    /// How the files differ from commit `from` to commit `to` (full hex
    /// ids): one entry per changed file, in path order.
    fn diff<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<FileDiff>>>;

    /// How one `path` differs from commit `from` to commit `to` (full hex ids),
    /// without rendering unrelated paths in the repository.
    fn diff_path<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
        path: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Option<FileDiff>>> {
        let path = path.to_owned();
        Box::pin(async move {
            let diffs = self.diff(from, to).await?;
            Ok(diffs.into_iter().find(|d| d.path == path))
        })
    }

    /// Brings in what the remote `from` has: new commits, and trunk where
    /// the remote has it now. Runs keep their workspaces and commits.
    fn update(&self, from: Remote) -> HostFuture<'_, anyhow::Result<Updated>>;

    /// `run`'s commits replayed onto the remote's trunk as the last fetch
    /// left it, so a pull request carries only the run's own work. With
    /// `after`, only the commits after the one it names replay, onto its
    /// branch. Refuses a run with no commits, and a replay that would
    /// conflict, naming its files.
    fn replay_run<'a>(
        &'a self,
        run: &'a RunId,
        after: Option<After>,
    ) -> HostFuture<'a, anyhow::Result<Replayed>>;

    /// Points the remote's branch `branch` at `head` (a full commit id in
    /// hex) if the remote has it at `expected` (absent when `None`).
    /// Returns the commit pushed, which signing on push may have copied.
    fn push_branch(
        &self,
        to: Remote,
        branch: String,
        expected: Option<String>,
        head: String,
    ) -> HostFuture<'_, anyhow::Result<String>>;

    /// The names of the workspaces runs have ([`Held::workspaces`]).
    fn workspaces(&self) -> HostFuture<'_, anyhow::Result<Vec<String>>>;

    /// Brings the workspace `workspace` up to trunk, which moves without
    /// it on an update: the checkout's default workspace mirrors trunk
    /// this way (ADR 0077). A workspace that is not there is left be.
    fn catch_up<'a>(
        &'a self,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// A new run's workspace, ready for its agent.
    fn run_workspace(
        &self,
        spec: RunSpec,
    ) -> HostFuture<'_, anyhow::Result<Arc<dyn RunWorkspace>>>;

    /// The paths `workspace`'s working copy holds in conflict.
    fn conflicts<'a>(
        &'a self,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>>;

    /// `run`'s newest commit, which works in `workspace`: its head's, or
    /// the one its working copy stands on when it has no head.
    fn newest<'a>(
        &'a self,
        run: &'a RunId,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Newest>>;

    /// Makes the workspace `name` on trunk, unless it is there.
    fn ready_workspace<'a>(
        &'a self,
        name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// Materializes a fork workspace `name` on disk standing on `parent_run`'s
    /// committed head (falling back to `trunk` when `parent_run` has no commits
    /// in this repository).
    fn ready_fork_workspace<'a>(
        &'a self,
        name: &'a str,
        parent_run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// Lands a child's commits on its parent (ADR 0009), or says what
    /// landing them would do.
    fn land(&self, land: Land) -> HostFuture<'_, anyhow::Result<Landing>>;

    /// What the confirmed landing of the child whose newest commit was
    /// `child` did, if it happened: for finishing a landing heiko closed
    /// in the middle of.
    fn landed<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<LandingLookup>>;

    /// Removes the durable landing recovery receipt for `child` after the
    /// host has durably persisted the landing record.
    fn clear_landing_receipt<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        let _ = child;
        Box::pin(async { Ok(()) })
    }

    /// Removes these run workspaces, by name. Their commits stay.
    fn forget_workspaces(
        &self,
        names: Vec<String>,
    ) -> HostFuture<'_, anyhow::Result<()>>;

    /// Removes `run`'s head. Its commits stay.
    fn forget_run<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// Throws a run's work away: its own commits, those its parent lacks,
    /// its workspace and its head.
    fn discard(&self, discard: Discard) -> HostFuture<'_, anyhow::Result<()>>;

    /// What the repository holds of runs now.
    fn held(&self) -> HostFuture<'_, anyhow::Result<Held>>;

    /// Removes from `held` what no kept run of `owners` has, and the own
    /// commits of discarded runs (`docs/reference/vcs.md`, "Sweeping at
    /// start").
    fn sweep(
        &self,
        owners: Vec<Owner>,
        held: Held,
    ) -> HostFuture<'_, anyhow::Result<()>>;

    /// The commit id of the repository's trunk branch.
    fn trunk(&self) -> HostFuture<'_, anyhow::Result<String>>;

    /// Every file under `prefix` at `commit`, as `(path, bytes)` pairs.
    fn files_under<'a>(
        &'a self,
        commit: &'a str,
        prefix: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<RepoFile>>>;

    /// The commit description of `commit`.
    fn description_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>>;

    /// The reverse-hex jj change id of `commit` (a full commit id in hex).
    fn change_id_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>>;

    /// Replaces `folder` on trunk with `files` (or removes it when
    /// `files` is empty) in a single commit with `description`, returning
    /// the new trunk commit id.
    fn commit_folder_on_trunk<'a>(
        &'a self,
        folder: &'a str,
        files: &'a [RepoFile],
        description: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>>;

    /// Whether the remote has an upstream default branch (`origin/<trunk>`)
    /// that a pull request can target.
    fn has_upstream(&self) -> HostFuture<'_, anyhow::Result<bool>> {
        Box::pin(async { Ok(true) })
    }

    /// Commits on `run`'s stack ahead of trunk, oldest first.
    fn run_stack<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Vec<StackChange>>> {
        let _ = run;
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Local bookmarks whose names start with `prefix`, sorted.
    fn local_bookmarks<'a>(
        &'a self,
        prefix: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>> {
        let _ = prefix;
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Whether `run` has at least one commit ahead of trunk in this
    /// repository (ADR 0077). Used to skip untouched repositories when
    /// shipping a multi-repo run.
    fn has_run_commits<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        Box::pin(async move { Ok(self.run_head(run).await?.is_some()) })
    }

    /// Creates or advances a local bookmark `bookmark` at `run`'s head in
    /// a local-only repository without touching `main`/trunk (ADR 0077).
    /// Returns `Ok(Some(commit_hex))` when `run` had commits, `Ok(None)`
    /// when `run` had no commits in this repository.
    fn keep_local_bookmark<'a>(
        &'a self,
        run: &'a RunId,
        bookmark: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        self.keep_local_bookmark_cas(run, bookmark, None)
    }

    /// Creates (when `expected` is `None`) or advances (when `expected`
    /// matches the current bookmark target) a local bookmark `bookmark` at
    /// `run`'s head without overwriting a different run's bookmark.
    fn keep_local_bookmark_cas<'a>(
        &'a self,
        run: &'a RunId,
        bookmark: &'a str,
        expected: Option<&'a str>,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        let _ = (run, bookmark, expected);
        Box::pin(async {
            anyhow::bail!(
                "this repository does not support `keep_local_bookmark`"
            )
        })
    }

    /// Provisions (if missing) or incrementally updates `project`'s
    /// always-on megamerge workspace at `dir` over the committed heads of
    /// `included_runs` (ADR 0078).
    fn refresh_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        let _ = (project, dir, included_runs);
        Box::pin(async {
            anyhow::bail!("this repository does not support megamerge")
        })
    }

    /// Snapshots external disk edits in `project`'s megamerge workspace at
    /// `dir` and returns its current [`MegamergeStatus`] without rewriting `M`.
    fn snapshot_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        let _ = (project, dir, included_runs);
        Box::pin(async {
            anyhow::bail!("this repository does not support megamerge")
        })
    }

    /// Folds conflict resolutions for explicit `paths` from the working copy at
    /// `dir` (or an explicit `choice` for markerless conflicts) into `M` while
    /// preserving unrelated dirty edits, unresolved conflicts, and user commits
    /// in `M..=@`.
    fn resolve_megamerge_from_working_copy(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
        paths: Vec<String>,
        choice: Option<ManualConflictChoice>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        let _ = (project, dir, included_runs, paths, choice);
        Box::pin(async {
            anyhow::bail!("this repository does not support megamerge")
        })
    }

    /// Discards uncommitted and user-stacked edits above `M` (`M..=@`) in
    /// `project`'s megamerge workspace at `dir`.
    fn discard_megamerge_edits(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        let _ = (project, dir, included_runs);
        Box::pin(async {
            anyhow::bail!("this repository does not support megamerge")
        })
    }

    /// Non-mutating preflight check for routing `M..=@` (or an explicit
    /// `pinned` patch) onto `target_run`.
    fn preflight_move_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunPreflight>> {
        let _ = (project, dir, target_run, included_runs, pinned);
        Box::pin(async {
            anyhow::bail!("this repository does not support megamerge")
        })
    }

    /// Routes `M..=@` (or an explicit `pinned` patch, preserving any later live
    /// edits in `Your changes`) onto `target_run` by minting a new commit on
    /// `target_run`'s committed head and refreshing `M`.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors CheckoutRepo::move_megamerge_to_run"
    )]
    fn move_megamerge_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        target_run_dir: Option<PathBuf>,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunOutcome>> {
        let _ = (
            project,
            dir,
            target_run,
            target_run_dir,
            message,
            included_runs,
            pinned,
        );
        Box::pin(async {
            anyhow::bail!("this repository does not support megamerge")
        })
    }

    /// Extracts `M..=@` (or an explicit `pinned` patch, preserving any later
    /// live edits in `Your changes`) into a brand-new `Root` run workspace off
    /// `trunk` and refreshes `M`.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors CheckoutRepo::extract_megamerge_to_new_run"
    )]
    fn extract_megamerge_to_new_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        new_run: RunId,
        new_workspace_name: String,
        new_workspace_dir: PathBuf,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<ExtractToRunOutcome>> {
        let _ = (
            project,
            dir,
            new_run,
            new_workspace_name,
            new_workspace_dir,
            message,
            included_runs,
            pinned,
        );
        Box::pin(async {
            anyhow::bail!("this repository does not support megamerge")
        })
    }

    /// Rebases clean `idle_runs` onto `trunk` and refreshes `M`.
    fn update_megamerge_from_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        idle_runs: Vec<RunId>,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<UpdateFromMainOutcome>> {
        let _ = (project, dir, idle_runs, included_runs);
        Box::pin(async {
            anyhow::bail!("this repository does not support megamerge")
        })
    }

    /// Force-rebases a single idle `run` onto `trunk` (materializing any
    /// first-class conflict markers in `run`'s isolated workspace so `run` can
    /// resolve them) and refreshes `M`. Returns `(conflicted_paths, status)`.
    fn rebase_run_onto_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        run: RunId,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<(Vec<String>, MegamergeStatus)>> {
        let _ = (project, dir, run, included_runs);
        Box::pin(async {
            anyhow::bail!("this repository does not support megamerge")
        })
    }

    /// Detaches `dropping_run` from `M`'s parents before its commits are
    /// abandoned, returning `Ok(None)` when `project` has no megamerge yet.
    fn detach_run_from_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        dropping_run: RunId,
        remaining_included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<Option<MegamergeStatus>>> {
        let _ = (project, dir, dropping_run, remaining_included_runs);
        Box::pin(async {
            anyhow::bail!("this repository does not support megamerge")
        })
    }

    /// Forgets `project`'s megamerge workspace at `dir` and removes its
    /// megamerge head ref.
    fn forget_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        let _ = (project, dir);
        Box::pin(async {
            anyhow::bail!("this repository does not support megamerge")
        })
    }
}

/// Narrow VCS port for multi-repository pull request shipping, keep-pushing,
/// unshipped-work detection, and shipped workspace cleanup.
///
/// Any [`Repository`] automatically implements [`ShipVcs`] via the blanket
/// implementation below; coordinators and model tests can accept `&dyn ShipVcs`
/// or `Arc<dyn ShipVcs>` with small in-memory fakes.
pub trait ShipVcs: Send + Sync {
    fn workspace_dir(&self, name: &str) -> PathBuf;

    fn trunk_name(&self) -> HostFuture<'_, anyhow::Result<String>>;

    fn run_head<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>>;

    fn run_stack<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Vec<StackChange>>>;

    fn has_run_commits<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<bool>>;

    fn newest<'a>(
        &'a self,
        run: &'a RunId,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Newest>>;

    fn update(&self, from: Remote) -> HostFuture<'_, anyhow::Result<Updated>>;

    fn has_upstream(&self) -> HostFuture<'_, anyhow::Result<bool>>;

    fn replay_run<'a>(
        &'a self,
        run: &'a RunId,
        after: Option<After>,
    ) -> HostFuture<'a, anyhow::Result<Replayed>>;

    fn push_branch(
        &self,
        to: Remote,
        branch: String,
        expected: Option<String>,
        head: String,
    ) -> HostFuture<'_, anyhow::Result<String>>;

    fn local_bookmarks<'a>(
        &'a self,
        prefix: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>>;

    fn keep_local_bookmark_cas<'a>(
        &'a self,
        run: &'a RunId,
        bookmark: &'a str,
        expected: Option<&'a str>,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>>;

    fn forget_workspaces(
        &self,
        names: Vec<String>,
    ) -> HostFuture<'_, anyhow::Result<()>>;

    fn forget_run<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>>;
}

impl<T: Repository + ?Sized> ShipVcs for T {
    fn workspace_dir(&self, name: &str) -> PathBuf {
        Repository::workspace_dir(self, name)
    }

    fn trunk_name(&self) -> HostFuture<'_, anyhow::Result<String>> {
        Repository::trunk_name(self)
    }

    fn run_head<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        Repository::run_head(self, run)
    }

    fn run_stack<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Vec<StackChange>>> {
        Repository::run_stack(self, run)
    }

    fn has_run_commits<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        Repository::has_run_commits(self, run)
    }

    fn newest<'a>(
        &'a self,
        run: &'a RunId,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Newest>> {
        Repository::newest(self, run, workspace)
    }

    fn update(&self, from: Remote) -> HostFuture<'_, anyhow::Result<Updated>> {
        Repository::update(self, from)
    }

    fn has_upstream(&self) -> HostFuture<'_, anyhow::Result<bool>> {
        Repository::has_upstream(self)
    }

    fn replay_run<'a>(
        &'a self,
        run: &'a RunId,
        after: Option<After>,
    ) -> HostFuture<'a, anyhow::Result<Replayed>> {
        Repository::replay_run(self, run, after)
    }

    fn push_branch(
        &self,
        to: Remote,
        branch: String,
        expected: Option<String>,
        head: String,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        Repository::push_branch(self, to, branch, expected, head)
    }

    fn local_bookmarks<'a>(
        &'a self,
        prefix: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>> {
        Repository::local_bookmarks(self, prefix)
    }

    fn keep_local_bookmark_cas<'a>(
        &'a self,
        run: &'a RunId,
        bookmark: &'a str,
        expected: Option<&'a str>,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        Repository::keep_local_bookmark_cas(self, run, bookmark, expected)
    }

    fn forget_workspaces(
        &self,
        names: Vec<String>,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Repository::forget_workspaces(self, names)
    }

    fn forget_run<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Repository::forget_run(self, run)
    }
}

/// Narrow VCS port for always-on project megamerge orchestration (ADR 0078).
///
/// Any [`Repository`] automatically implements [`MegamergeVcs`] via the
/// blanket implementation below.
pub trait MegamergeVcs: Send + Sync {
    fn workspace_dir(&self, name: &str) -> PathBuf;

    fn run_head<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>>;

    fn has_run_commits<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<bool>>;

    fn diff<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<FileDiff>>>;

    fn description_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>>;

    fn change_id_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>>;

    fn ready_workspace<'a>(
        &'a self,
        name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    fn ready_fork_workspace<'a>(
        &'a self,
        name: &'a str,
        parent_run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    fn refresh_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>>;

    fn snapshot_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>>;

    fn resolve_megamerge_from_working_copy(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
        paths: Vec<String>,
        choice: Option<ManualConflictChoice>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>>;

    fn discard_megamerge_edits(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>>;

    fn preflight_move_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunPreflight>>;

    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors Repository::move_megamerge_to_run"
    )]
    fn move_megamerge_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        target_run_dir: Option<PathBuf>,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunOutcome>>;

    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors Repository::extract_megamerge_to_new_run"
    )]
    fn extract_megamerge_to_new_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        new_run: RunId,
        new_workspace_name: String,
        new_workspace_dir: PathBuf,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<ExtractToRunOutcome>>;

    fn update_megamerge_from_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        idle_runs: Vec<RunId>,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<UpdateFromMainOutcome>>;

    fn rebase_run_onto_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        run: RunId,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<(Vec<String>, MegamergeStatus)>>;

    fn detach_run_from_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        dropping_run: RunId,
        remaining_included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<Option<MegamergeStatus>>>;

    fn forget_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
    ) -> HostFuture<'_, anyhow::Result<()>>;
}

impl<T: Repository + ?Sized> MegamergeVcs for T {
    fn workspace_dir(&self, name: &str) -> PathBuf {
        Repository::workspace_dir(self, name)
    }

    fn run_head<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        Repository::run_head(self, run)
    }

    fn has_run_commits<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        Repository::has_run_commits(self, run)
    }

    fn diff<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<FileDiff>>> {
        Repository::diff(self, from, to)
    }

    fn description_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        Repository::description_of(self, commit)
    }

    fn change_id_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        Repository::change_id_of(self, commit)
    }

    fn ready_workspace<'a>(
        &'a self,
        name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Repository::ready_workspace(self, name)
    }

    fn ready_fork_workspace<'a>(
        &'a self,
        name: &'a str,
        parent_run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Repository::ready_fork_workspace(self, name, parent_run)
    }

    fn refresh_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        Repository::refresh_megamerge(self, project, dir, included_runs)
    }

    fn snapshot_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        Repository::snapshot_megamerge(self, project, dir, included_runs)
    }

    fn resolve_megamerge_from_working_copy(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
        paths: Vec<String>,
        choice: Option<ManualConflictChoice>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        Repository::resolve_megamerge_from_working_copy(
            self,
            project,
            dir,
            included_runs,
            paths,
            choice,
        )
    }

    fn discard_megamerge_edits(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        Repository::discard_megamerge_edits(self, project, dir, included_runs)
    }

    fn preflight_move_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunPreflight>> {
        Repository::preflight_move_to_run(
            self,
            project,
            dir,
            target_run,
            included_runs,
            pinned,
        )
    }

    fn move_megamerge_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        target_run_dir: Option<PathBuf>,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunOutcome>> {
        Repository::move_megamerge_to_run(
            self,
            project,
            dir,
            target_run,
            target_run_dir,
            message,
            included_runs,
            pinned,
        )
    }

    fn extract_megamerge_to_new_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        new_run: RunId,
        new_workspace_name: String,
        new_workspace_dir: PathBuf,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<ExtractToRunOutcome>> {
        Repository::extract_megamerge_to_new_run(
            self,
            project,
            dir,
            new_run,
            new_workspace_name,
            new_workspace_dir,
            message,
            included_runs,
            pinned,
        )
    }

    fn update_megamerge_from_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        idle_runs: Vec<RunId>,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<UpdateFromMainOutcome>> {
        Repository::update_megamerge_from_main(
            self,
            project,
            dir,
            idle_runs,
            included_runs,
        )
    }

    fn rebase_run_onto_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        run: RunId,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<(Vec<String>, MegamergeStatus)>> {
        Repository::rebase_run_onto_main(self, project, dir, run, included_runs)
    }

    fn detach_run_from_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        dropping_run: RunId,
        remaining_included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<Option<MegamergeStatus>>> {
        Repository::detach_run_from_megamerge(
            self,
            project,
            dir,
            dropping_run,
            remaining_included_runs,
        )
    }

    fn forget_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Repository::forget_megamerge(self, project, dir)
    }
}

/// Narrow VCS port for child-run landing, recovery, and discard flows.
///
/// Any [`Repository`] automatically implements [`LandVcs`] via the blanket
/// implementation below.
pub trait LandVcs: Send + Sync {
    fn workspace_dir(&self, name: &str) -> PathBuf;

    fn workspaces(&self) -> HostFuture<'_, anyhow::Result<Vec<String>>>;

    fn newest<'a>(
        &'a self,
        run: &'a RunId,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Newest>>;

    fn ready_workspace<'a>(
        &'a self,
        name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    fn land(&self, land: Land) -> HostFuture<'_, anyhow::Result<Landing>>;

    fn landed<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<LandingLookup>>;

    fn clear_landing_receipt<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    fn forget_workspaces(
        &self,
        names: Vec<String>,
    ) -> HostFuture<'_, anyhow::Result<()>>;

    fn forget_run<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    fn discard(&self, discard: Discard) -> HostFuture<'_, anyhow::Result<()>>;
}

impl<T: Repository + ?Sized> LandVcs for T {
    fn workspace_dir(&self, name: &str) -> PathBuf {
        Repository::workspace_dir(self, name)
    }

    fn workspaces(&self) -> HostFuture<'_, anyhow::Result<Vec<String>>> {
        Repository::workspaces(self)
    }

    fn newest<'a>(
        &'a self,
        run: &'a RunId,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Newest>> {
        Repository::newest(self, run, workspace)
    }

    fn ready_workspace<'a>(
        &'a self,
        name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Repository::ready_workspace(self, name)
    }

    fn land(&self, land: Land) -> HostFuture<'_, anyhow::Result<Landing>> {
        Repository::land(self, land)
    }

    fn landed<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<LandingLookup>> {
        Repository::landed(self, child)
    }

    fn clear_landing_receipt<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Repository::clear_landing_receipt(self, child)
    }

    fn forget_workspaces(
        &self,
        names: Vec<String>,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Repository::forget_workspaces(self, names)
    }

    fn forget_run<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Repository::forget_run(self, run)
    }

    fn discard(&self, discard: Discard) -> HostFuture<'_, anyhow::Result<()>> {
        Repository::discard(self, discard)
    }
}

/// Thin owned adapter letting an `Arc<dyn Repository>` be passed wherever an
/// owned `Arc<dyn ShipVcs>`, `Arc<dyn MegamergeVcs>`, or `Arc<dyn LandVcs>` is
/// expected without duplicating `Repository` implementations.
#[derive(Clone)]
pub struct RepositoryPort(pub Arc<dyn Repository>);

impl ShipVcs for RepositoryPort {
    fn workspace_dir(&self, name: &str) -> PathBuf {
        self.0.workspace_dir(name)
    }

    fn trunk_name(&self) -> HostFuture<'_, anyhow::Result<String>> {
        self.0.trunk_name()
    }

    fn run_head<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        self.0.run_head(run)
    }

    fn run_stack<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Vec<StackChange>>> {
        self.0.run_stack(run)
    }

    fn has_run_commits<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        self.0.has_run_commits(run)
    }

    fn newest<'a>(
        &'a self,
        run: &'a RunId,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Newest>> {
        self.0.newest(run, workspace)
    }

    fn update(&self, from: Remote) -> HostFuture<'_, anyhow::Result<Updated>> {
        self.0.update(from)
    }

    fn has_upstream(&self) -> HostFuture<'_, anyhow::Result<bool>> {
        self.0.has_upstream()
    }

    fn replay_run<'a>(
        &'a self,
        run: &'a RunId,
        after: Option<After>,
    ) -> HostFuture<'a, anyhow::Result<Replayed>> {
        self.0.replay_run(run, after)
    }

    fn push_branch(
        &self,
        to: Remote,
        branch: String,
        expected: Option<String>,
        head: String,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        self.0.push_branch(to, branch, expected, head)
    }

    fn local_bookmarks<'a>(
        &'a self,
        prefix: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>> {
        self.0.local_bookmarks(prefix)
    }

    fn keep_local_bookmark_cas<'a>(
        &'a self,
        run: &'a RunId,
        bookmark: &'a str,
        expected: Option<&'a str>,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        self.0.keep_local_bookmark_cas(run, bookmark, expected)
    }

    fn forget_workspaces(
        &self,
        names: Vec<String>,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        self.0.forget_workspaces(names)
    }

    fn forget_run<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        self.0.forget_run(run)
    }
}

impl MegamergeVcs for RepositoryPort {
    fn workspace_dir(&self, name: &str) -> PathBuf {
        self.0.workspace_dir(name)
    }

    fn run_head<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        self.0.run_head(run)
    }

    fn has_run_commits<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        self.0.has_run_commits(run)
    }

    fn diff<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<FileDiff>>> {
        self.0.diff(from, to)
    }

    fn description_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        self.0.description_of(commit)
    }

    fn change_id_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        self.0.change_id_of(commit)
    }

    fn ready_workspace<'a>(
        &'a self,
        name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        self.0.ready_workspace(name)
    }

    fn ready_fork_workspace<'a>(
        &'a self,
        name: &'a str,
        parent_run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        self.0.ready_fork_workspace(name, parent_run)
    }

    fn refresh_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        self.0.refresh_megamerge(project, dir, included_runs)
    }

    fn snapshot_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        self.0.snapshot_megamerge(project, dir, included_runs)
    }

    fn resolve_megamerge_from_working_copy(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
        paths: Vec<String>,
        choice: Option<ManualConflictChoice>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        self.0.resolve_megamerge_from_working_copy(
            project,
            dir,
            included_runs,
            paths,
            choice,
        )
    }

    fn discard_megamerge_edits(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        self.0.discard_megamerge_edits(project, dir, included_runs)
    }

    fn preflight_move_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunPreflight>> {
        self.0.preflight_move_to_run(
            project,
            dir,
            target_run,
            included_runs,
            pinned,
        )
    }

    fn move_megamerge_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        target_run_dir: Option<PathBuf>,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunOutcome>> {
        self.0.move_megamerge_to_run(
            project,
            dir,
            target_run,
            target_run_dir,
            message,
            included_runs,
            pinned,
        )
    }

    fn extract_megamerge_to_new_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        new_run: RunId,
        new_workspace_name: String,
        new_workspace_dir: PathBuf,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<ExtractToRunOutcome>> {
        self.0.extract_megamerge_to_new_run(
            project,
            dir,
            new_run,
            new_workspace_name,
            new_workspace_dir,
            message,
            included_runs,
            pinned,
        )
    }

    fn update_megamerge_from_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        idle_runs: Vec<RunId>,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<UpdateFromMainOutcome>> {
        self.0.update_megamerge_from_main(
            project,
            dir,
            idle_runs,
            included_runs,
        )
    }

    fn rebase_run_onto_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        run: RunId,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<(Vec<String>, MegamergeStatus)>> {
        self.0
            .rebase_run_onto_main(project, dir, run, included_runs)
    }

    fn detach_run_from_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        dropping_run: RunId,
        remaining_included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<Option<MegamergeStatus>>> {
        self.0.detach_run_from_megamerge(
            project,
            dir,
            dropping_run,
            remaining_included_runs,
        )
    }

    fn forget_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        self.0.forget_megamerge(project, dir)
    }
}

impl LandVcs for RepositoryPort {
    fn workspace_dir(&self, name: &str) -> PathBuf {
        self.0.workspace_dir(name)
    }

    fn workspaces(&self) -> HostFuture<'_, anyhow::Result<Vec<String>>> {
        self.0.workspaces()
    }

    fn newest<'a>(
        &'a self,
        run: &'a RunId,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Newest>> {
        self.0.newest(run, workspace)
    }

    fn ready_workspace<'a>(
        &'a self,
        name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        self.0.ready_workspace(name)
    }

    fn land(&self, land: Land) -> HostFuture<'_, anyhow::Result<Landing>> {
        self.0.land(land)
    }

    fn landed<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<LandingLookup>> {
        self.0.landed(child)
    }

    fn clear_landing_receipt<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        self.0.clear_landing_receipt(child)
    }

    fn forget_workspaces(
        &self,
        names: Vec<String>,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        self.0.forget_workspaces(names)
    }

    fn forget_run<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        self.0.forget_run(run)
    }

    fn discard(&self, discard: Discard) -> HostFuture<'_, anyhow::Result<()>> {
        self.0.discard(discard)
    }
}

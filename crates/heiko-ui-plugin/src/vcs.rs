//! The version-control slot and the contracts shared by checkout,
//! publication, and the session's model-facing tools.

use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_agent::{plugin::Plugin, tool::RunId};
use serde::{Deserialize, Serialize};

use crate::{TurnHooks, registry::HostFuture, slots::Slot};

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
pub struct ChangedPath {
    #[n(0)]
    pub path: String,
    #[n(1)]
    pub kind: ChangeKind,
}

/// One file's structured diff between two commits ([`Repository::diff`]).
pub use heiko_ui_data::diff::FileDiff;

/// Both ends of an immutable, conflict-free stack. A review compares
/// this range even when the repository's trunk has moved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeRange {
    pub base: String,
    pub head: String,
}

/// Everything a run changed so far, committed or not.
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
pub struct RunChange {
    /// The commit the run started from, and the last one it has, in hex.
    #[n(0)]
    pub base: String,
    #[n(1)]
    pub head: String,
    /// The working copy holds edits that no commit has.
    #[n(2)]
    pub uncommitted: bool,
    /// One entry for each changed file, in path order.
    #[n(3)]
    pub files: Vec<FileDiff>,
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

/// Where to push: the remote's URL, and the token that signs in to it
/// over HTTPS (GitHub reads it as the password of any user).
#[derive(Debug, Clone)]
pub struct Remote {
    pub url: String,
    pub token: Option<String>,
}

/// One immutable ref update, including the exact commit after signing.
/// Credentials belong to the transport and never enter the journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedPush {
    pub branch: String,
    /// None creates a branch. Otherwise the remote must still have this tip.
    pub expected: Option<String>,
    pub commit: String,
}

/// Where a run's later commits replay ([`Repository::replay_run`]): the
/// remote branch they went to before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct After {
    /// The branch's commit on the remote, in hex.
    pub head: String,
    /// The exact original commits published through the previous push.
    pub published: PublishedStack,
}

/// Nonempty. Rewriting a jj change preserves its change ID but changes
/// the commit ID that was actually reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedStack {
    pub earlier: Vec<String>,
    pub tip: String,
}

impl PublishedStack {
    /// Return only the new suffix, refusing any amendment or dropped commit.
    pub fn remaining<'a>(
        &self,
        current: &'a [StackChange],
    ) -> Result<&'a [StackChange], PublishedHistoryRewritten> {
        let expected = self.earlier.len() + 1;
        let matched = self
            .earlier
            .iter()
            .chain([&self.tip])
            .zip(current)
            .take_while(|(id, change)| **id == change.commit_id)
            .count();
        if matched != expected {
            return Err(PublishedHistoryRewritten { matched, expected });
        }
        Ok(&current[matched..])
    }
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
    /// The whole original stack, including commits already published.
    pub source: PublishedStack,
    /// The tip produced by replaying only the new suffix.
    pub copy: String,
    pub commits: Vec<crate::pr_draft::PrCommit>,
    pub changed: usize,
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
    /// Open the person's checkout using the catalog ID and application root.
    Local { storage: PathBuf, id: uuid::Uuid },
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
    ) -> HostFuture<'a, anyhow::Result<PathBuf>>;

    /// Open a completed local setup or initialize one under `storage`.
    /// The returned ID is recorded with the checkout before it is listed.
    fn setup_local<'a>(
        &'a self,
        folder: &'a Path,
        storage: PathBuf,
        progress: Box<dyn FnMut(SetupStep) -> ControlFlow<()> + Send>,
    ) -> HostFuture<'a, anyhow::Result<(uuid::Uuid, Arc<dyn Repository>)>>;
}

/// A repository grants the host exactly one checkout. The file root,
/// snapshot source, hooks and plugins travel together.
pub struct SessionCheckout {
    pub dir: PathBuf,
    pub turns: TurnHooks,
    pub tree: Arc<dyn RepoTreeSource>,
    pub plugins: Vec<Box<dyn Plugin>>,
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
    /// Immutable commit ID of the revision that was read.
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
    /// Immutable commit ID of the revision that was read.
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

/// Pin a repository view once for an inference call. A helper gets only
/// the resulting reader, so a nested call cannot refresh the snapshot.
pub trait RepoTreeSource: Send + Sync {
    fn snapshot(
        &self,
    ) -> HostFuture<'_, Result<Arc<dyn RepoTreeReader>, String>>;
}

/// An immutable view of one repository. Explicit revisions resolve in
/// the same view as the captured working copy.
pub trait RepoTreeReader: Send + Sync {
    /// Lists tracked file paths at `rev` (or the captured working copy when
    /// `None`), optionally filtered by path `prefix`, up to `limit` entries.
    fn list_files<'a>(
        &'a self,
        prefix: Option<&'a str>,
        rev: Option<&'a str>,
        limit: usize,
    ) -> HostFuture<'a, Result<RepoFileList, String>>;

    /// Reads a UTF-8 text slice of `path` at `rev` (or the captured working copy when `None`),
    /// using 1-based inclusive `start_line..=end_line`.
    fn read_file<'a>(
        &'a self,
        path: &'a str,
        start_line: Option<usize>,
        end_line: Option<usize>,
        rev: Option<&'a str>,
    ) -> HostFuture<'a, Result<RepoFileSlice, String>>;
}

/// One reserved local bookmark per session. The checkout chooses the ref
/// from the same identity it uses to look up the reviewed head.
pub fn local_bookmark(run: &RunId) -> String {
    format!("ship/{}", run.storage_key())
}

/// A checkout provides session workspaces, snapshots and publication.
pub trait Repository: Send + Sync {
    /// Where the workspace `name` is, whether or not it exists.
    fn workspace_dir(&self, name: &str) -> PathBuf;

    /// The name of trunk's branch, such as `main`.
    fn trunk_name(&self) -> HostFuture<'_, anyhow::Result<String>>;

    /// The commit `run`'s head names, in hex: none when it has no head,
    /// or its work was dropped.
    fn run_head<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>>;

    /// Brings in what the remote `from` has: new commits, and trunk where
    /// the remote has it now. Runs keep their workspaces and commits.
    fn update(&self, from: Remote) -> HostFuture<'_, anyhow::Result<Updated>>;

    /// `run`'s commits replayed onto the remote's trunk as the last fetch
    /// left it, so a pull request carries only the run's own work. With
    /// `after`, only the commits after the one it names replay, onto its
    /// branch. Returns None when there is no new work. Refuses a replay that would
    /// conflict, naming its files.
    fn replay_run<'a>(
        &'a self,
        run: &'a RunId,
        after: Option<After>,
    ) -> HostFuture<'a, anyhow::Result<Option<Replayed>>>;

    /// Finish signing before the caller records its push intent.
    fn prepare_push(
        &self,
        branch: String,
        expected: Option<String>,
        copy: String,
    ) -> HostFuture<'_, anyhow::Result<PreparedPush>>;

    /// Deliver the exact prepared object under its expected-head lease.
    fn push_branch(
        &self,
        to: Remote,
        push: PreparedPush,
    ) -> HostFuture<'_, anyhow::Result<()>>;

    /// Whether the checkout contains local edits outside the committed change.
    fn has_local_edits<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<bool>>;

    /// Whether the remote has an upstream default branch.
    fn has_upstream(&self) -> HostFuture<'_, anyhow::Result<bool>>;

    /// What the session changed against its base, with the edits its
    /// workspace has not committed: none when it changed nothing.
    fn change<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<RunChange>>>;

    /// The tip of this session's changes ahead of its recorded base.
    fn change_tip<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>>;

    /// The committed change available for review, excluding trunk and
    /// any upstream commits present before this session began.
    fn review_range<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<ChangeRange>>>;

    /// Record the reviewed revision only if it is still this session's head.
    fn record_bookmark<'a>(
        &'a self,
        run: &'a RunId,
        reviewed: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// The default workspace mirrors the repository's trunk.
    fn main_workspace(&self) -> &str;

    /// Where the checkout keeps its repository and runs' workspaces.
    fn root(&self) -> &Path;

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

    /// Brings the workspace `workspace` up to trunk, which moves without
    /// it on an update: the checkout's default workspace mirrors trunk
    /// this way (ADR 0077). A workspace that is not there is left be.
    fn catch_up<'a>(
        &'a self,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// Bind the session to a single checkout.
    fn run_workspace(&self, name: String) -> anyhow::Result<SessionCheckout>;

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
}

#[cfg(test)]
#[test]
fn an_incremental_replay_requires_the_exact_published_prefix() {
    let version = |commit: &str| StackChange {
        change_id: "same change".into(),
        commit_id: commit.into(),
        description: String::new(),
        conflict: false,
    };
    let published = PublishedStack {
        earlier: vec!["a".into()],
        tip: "b".into(),
    };
    let all = [version("a"), version("b"), version("c")];
    assert_eq!(published.remaining(&all).unwrap(), &all[2..]);
    assert!(published.remaining(&all[..2]).unwrap().is_empty());
    for (stack, matched) in [
        (vec![], 0),
        (vec![version("a")], 1),
        (vec![version("a"), version("c")], 1),
        (vec![version("amended"), version("b"), version("c")], 0),
    ] {
        assert_eq!(
            published.remaining(&stack),
            Err(PublishedHistoryRewritten {
                expected: 2,
                matched
            })
        );
    }
}

//! Pure serializable wire types for a project's always-on workspace (ADR 0078).
//!
//! Every type in this module is wire-safe (`Serialize + Deserialize`, zero host
//! filesystem `PathBuf`s) so `Synced` replicates [`ProjectWorkspaceSnapshot`]s
//! identically across desktop, `heiko serve`, and `heiko-phone` over canonical
//! CBOR and JSON.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_data::diff::{ChangeKind, FileDiff};
use heiko_ui_plugin::ProjectId;
pub use heiko_ui_plugin::vcs::{ConflictResolutionState, ManualConflictChoice};
use serde::{Deserialize, Serialize};

/// Lifecycle standing of a top-level run participating in a project workspace
/// (ADR 0078 §2, §6).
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
#[serde(rename_all = "snake_case")]
pub enum WorkspaceRunStatus {
    #[n(0)]
    InProgress,
    #[n(1)]
    InReview,
}

impl WorkspaceRunStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::InProgress => "in progress",
            Self::InReview => "in review",
        }
    }
}

/// Compact motivated indicator shown on the Workspace sidebar entry only when
/// conflicted or dirty (ADR 0078 §6).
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
#[serde(rename_all = "snake_case")]
pub enum WorkspaceSidebarIndicator {
    /// Highest priority: two or more included runs (or an un-rebased run
    /// against `main`) conflict in the workspace.
    #[n(0)]
    Conflict,
    /// Local edits or user commits exist in the workspace (`Your changes`).
    #[n(1)]
    Dirty,
}

/// Priority-ordered contextual surface rendered in the right column of the
/// Workspace screen (ADR 0078 §6).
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
#[serde(rename_all = "snake_case")]
pub enum ProjectWorkspaceSurface {
    /// Project has 0 listed repositories, so no workspace exists on disk.
    #[n(0)]
    EmptyNoRepos,
    /// Highest priority: unresolved integration conflicts exist.
    #[n(1)]
    Conflicts,
    /// Clean of conflicts, with local edits (`Your changes`) ready to move to a
    /// run, extract into a new run, or discard.
    #[n(2)]
    YourChanges,
    /// Clean of conflicts and local edits: combined diff of all included runs
    /// against `main`.
    #[n(3)]
    CombinedDiff,
}

/// Summary of one active or in-review top-level run in a project's workspace.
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
pub struct ProjectWorkspaceRun {
    #[n(0)]
    pub run: RunId,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub status: WorkspaceRunStatus,
    #[n(3)]
    pub running: bool,
    #[n(4)]
    pub excluded: bool,
    #[n(5)]
    #[serde(default)]
    pub touched_repos: Vec<String>,
    #[n(6)]
    pub conflicted: bool,
}

/// One conflicted file in a project's integrated workspace (ADR 0078 §5, §6).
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
pub struct ProjectWorkspaceConflict {
    #[n(0)]
    pub repo: String,
    #[n(1)]
    pub path: String,
    #[n(2)]
    #[serde(default)]
    pub colliding_runs: Vec<RunId>,
    #[n(3)]
    #[serde(default)]
    pub resolution_state: ConflictResolutionState,
    #[n(4)]
    #[serde(default)]
    pub diff: Option<FileDiff>,
}

/// One new file on disk omitted by Jujutsu's `snapshot.max-new-file-size`
/// limit, surfaced before Workspace routing so edits are never silently skipped.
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
pub struct ProjectWorkspaceOmittedFile {
    #[n(0)]
    pub repo: String,
    #[n(1)]
    pub path: String,
    #[n(2)]
    pub size: u64,
    #[n(3)]
    pub max_size: u64,
}

/// One locally modified file in `Your changes` above the integrated workspace.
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
pub struct ProjectWorkspaceDirtyFile {
    #[n(0)]
    pub repo: String,
    #[n(1)]
    pub path: String,
    #[n(2)]
    pub kind: ChangeKind,
    #[n(3)]
    pub added: usize,
    #[n(4)]
    pub removed: usize,
    #[n(5)]
    #[serde(default)]
    pub diff: Option<FileDiff>,
}

/// Lightweight per-file summary in the combined diff of included runs against
/// `main` (ADR 0078 §6 bounded wire payload rule).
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
pub struct ProjectWorkspaceCombinedFile {
    #[n(0)]
    pub repo: String,
    #[n(1)]
    pub path: String,
    #[n(2)]
    pub kind: ChangeKind,
    #[n(3)]
    pub added: usize,
    #[n(4)]
    pub removed: usize,
    #[n(5)]
    #[serde(default)]
    pub touched_by: Vec<RunId>,
}

/// Cancellable `Move to run` patch queued while its target run executes a turn
/// (ADR 0078 §4.2, ADR 0024).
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
pub struct QueuedWorkspaceRoute {
    #[n(0)]
    pub target_run: RunId,
    #[n(1)]
    pub commit_title: String,
    #[n(2)]
    pub file_count: usize,
}

/// Inline dependency prompt surfaced when `Start new run` detects that local
/// edits depend on hunks owned by one or more included sibling runs
/// (ADR 0078 §4.3).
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
pub struct WorkspaceDependencyBlock {
    #[n(0)]
    #[serde(default)]
    pub blocking_runs: Vec<RunId>,
    #[n(1)]
    #[serde(default)]
    pub paths: Vec<String>,
    #[n(2)]
    pub commit_title: String,
}

/// Standing of the project's local `main` and included runs relative to
/// `origin` (ADR 0078 §4.1, §6).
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
pub struct WorkspaceOriginSync {
    #[n(0)]
    pub up_to_date: bool,
    #[n(1)]
    pub behind_commits: usize,
    #[n(2)]
    #[serde(default)]
    pub un_rebased_runs: Vec<RunId>,
    #[n(3)]
    #[serde(default)]
    pub main_conflicted_runs: Vec<(RunId, Vec<String>)>,
    #[n(4)]
    #[serde(default)]
    pub fetch_errors: Vec<(String, String)>,
}

impl Default for WorkspaceOriginSync {
    fn default() -> Self {
        Self {
            up_to_date: true,
            behind_commits: 0,
            un_rebased_runs: Vec::new(),
            main_conflicted_runs: Vec::new(),
            fetch_errors: Vec::new(),
        }
    }
}

/// Exact working-copy and saved-change identity of one repository in a
/// [`ProjectWorkspaceSnapshot`], used to bind destructive confirmations (such
/// as Discard) to the exact edits shown.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct WorkspaceRepoEditIdentity {
    #[n(0)]
    pub megamerge_commit_id: String,
    #[n(1)]
    pub wc_commit_id: String,
    #[n(2)]
    #[serde(default)]
    pub user_commits_above_megamerge: usize,
}

/// Reviewed scope bound to a Workspace Discard confirmation so stale
/// confirmations are invalidated in the UI and rejected under the host
/// operation lock if edits changed after the user clicked Discard.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct WorkspaceDiscardScope {
    #[n(0)]
    #[serde(default)]
    pub repo_identities: BTreeMap<String, WorkspaceRepoEditIdentity>,
    #[n(1)]
    #[serde(default)]
    pub dirty_files: Vec<(String, String, ChangeKind, usize, usize)>,
    #[n(2)]
    #[serde(default)]
    pub user_commits_above_megamerge: usize,
}

/// Which Workspace operation a host rejection answers.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceOperation {
    #[n(0)]
    Move,
    #[n(1)]
    Extract,
}

/// Authoritative backend snapshot of a project's always-on workspace
/// replicated inside [`crate::workspace::Synced::project_workspaces`].
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ProjectWorkspaceSnapshot {
    #[n(0)]
    pub project: ProjectId,
    #[n(1)]
    pub revision: u64,
    #[n(2)]
    #[serde(default)]
    pub repo_names: Vec<String>,
    #[n(3)]
    #[serde(default)]
    pub runs: Vec<ProjectWorkspaceRun>,
    #[n(4)]
    #[serde(default)]
    pub conflicts: Vec<ProjectWorkspaceConflict>,
    #[n(5)]
    #[serde(default)]
    pub dirty_files: Vec<ProjectWorkspaceDirtyFile>,
    #[n(6)]
    #[serde(default)]
    pub dirty_added: usize,
    #[n(7)]
    #[serde(default)]
    pub dirty_removed: usize,
    #[n(8)]
    #[serde(default)]
    pub user_commits_above_megamerge: usize,
    #[n(9)]
    #[serde(default)]
    pub combined_files: Vec<ProjectWorkspaceCombinedFile>,
    /// Per-repository `(trunk_commit_id, megamerge_commit_id)` identity used to
    /// key and invalidate on-demand combined file diffs.
    #[n(10)]
    #[serde(default)]
    pub repo_revisions: BTreeMap<String, (String, String)>,
    /// Per-repository working-copy and saved-change identities used to bind
    /// Discard confirmations to the exact edits shown.
    #[n(11)]
    #[serde(default)]
    pub repo_edit_identities: BTreeMap<String, WorkspaceRepoEditIdentity>,
    /// Files omitted by Jujutsu's `snapshot.max-new-file-size` limit.
    #[n(12)]
    #[serde(default)]
    pub omitted_large_files: Vec<ProjectWorkspaceOmittedFile>,
    /// Per-repository refresh/snapshot errors isolated from healthy repos.
    #[n(13)]
    #[serde(default)]
    pub repo_errors: Vec<(String, String)>,
    #[n(14)]
    #[serde(default)]
    pub queued_route: Option<QueuedWorkspaceRoute>,
    #[n(15)]
    #[serde(default)]
    pub dependency_block: Option<WorkspaceDependencyBlock>,
    #[n(16)]
    #[serde(default)]
    pub origin_sync: WorkspaceOriginSync,
    #[n(17)]
    #[serde(default)]
    pub resolving_with_agent: bool,
    #[n(18)]
    #[serde(default)]
    pub last_notice: Option<String>,
}

impl ProjectWorkspaceSnapshot {
    pub fn surface(&self) -> ProjectWorkspaceSurface {
        if self.has_conflicts() {
            ProjectWorkspaceSurface::Conflicts
        } else if self.is_dirty() {
            ProjectWorkspaceSurface::YourChanges
        } else if self.repo_names.is_empty() {
            ProjectWorkspaceSurface::EmptyNoRepos
        } else {
            ProjectWorkspaceSurface::CombinedDiff
        }
    }

    /// Returns the `(trunk_commit_id, megamerge_commit_id)` diff key for
    /// `repo`, defaulting to `("", "")` when not present.
    pub fn diff_key_for(&self, repo: &str) -> (String, String) {
        self.repo_revisions.get(repo).cloned().unwrap_or_default()
    }

    /// Captures the exact reviewed scope of `Your changes` in this snapshot
    /// for binding a Discard confirmation.
    pub fn discard_scope(&self) -> WorkspaceDiscardScope {
        let mut dirty_files: Vec<(String, String, ChangeKind, usize, usize)> =
            self.dirty_files
                .iter()
                .map(|f| {
                    (f.repo.clone(), f.path.clone(), f.kind, f.added, f.removed)
                })
                .collect();
        dirty_files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        WorkspaceDiscardScope {
            repo_identities: self.repo_edit_identities.clone(),
            dirty_files,
            user_commits_above_megamerge: self.user_commits_above_megamerge,
        }
    }

    /// Whether the integrated workspace currently has unresolved conflicts.
    pub fn has_conflicts(&self) -> bool {
        !self.conflicts.is_empty()
    }

    /// Whether `Your changes` holds uncommitted edits or user commits above the
    /// integrated workspace.
    pub fn is_dirty(&self) -> bool {
        !self.dirty_files.is_empty() || self.user_commits_above_megamerge > 0
    }

    /// Motivated sidebar indicator (`Conflict` > `Dirty` > `None`, ADR 0078 §6).
    pub fn sidebar_indicator(&self) -> Option<WorkspaceSidebarIndicator> {
        if self.has_conflicts() {
            Some(WorkspaceSidebarIndicator::Conflict)
        } else if self.is_dirty() {
            Some(WorkspaceSidebarIndicator::Dirty)
        } else {
            None
        }
    }

    /// Active queued route, filtering out any orphaned route whose target run is
    /// no longer open or excluded in `self.runs`.
    pub fn active_queued_route(&self) -> Option<&QueuedWorkspaceRoute> {
        self.queued_route.as_ref().filter(|queued| {
            self.runs
                .iter()
                .any(|run| run.run == queued.target_run && !run.excluded)
        })
    }

    /// Drops orphaned `queued_route` or `dependency_block` references whose
    /// participating runs are no longer open and included in `self.runs`.
    pub fn sanitize(&mut self) {
        if self.active_queued_route().is_none() {
            self.queued_route = None;
        }
        if !self.is_dirty()
            || self.has_conflicts()
            || self.queued_route.is_some()
        {
            self.dependency_block = None;
        } else if let Some(block) = &mut self.dependency_block {
            block.blocking_runs.retain(|blocking| {
                self.runs
                    .iter()
                    .any(|run| &run.run == blocking && !run.excluded)
            });
            if block.blocking_runs.is_empty() {
                self.dependency_block = None;
            }
        }
    }

    /// Returns `self` with orphaned `queued_route` and `dependency_block`
    /// references pruned.
    pub fn sanitized(mut self) -> Self {
        self.sanitize();
        self
    }
}

//! Pure serializable state, view model, and reducer for a project's always-on
//! workspace (ADR 0078, ADR 0045).
//!
//! Every type in this module is wire-safe (`Serialize + Deserialize`, zero host
//! filesystem `PathBuf`s) so `Synced` replicates [`ProjectWorkspaceSnapshot`]s
//! identically across desktop, `heiko serve`, and `heiko-phone` over canonical
//! CBOR and JSON.

use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ui_data::diff::{ChangeKind, FileDiff};
use heiko_ui_plugin::ProjectId;
pub use heiko_ui_plugin::vcs::{ConflictResolutionState, ManualConflictChoice};
use serde::{Deserialize, Serialize};

use crate::{models::ModelChoice, workspace::WorkspaceEvent};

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

/// Contextual primary action shown in the Workspace header strip (ADR 0078 §6).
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
pub enum WorkspacePrimaryAction {
    #[n(0)]
    ResolveConflicts,
    #[n(1)]
    MoveToRun,
    #[n(2)]
    OpenTerminal,
}

impl WorkspacePrimaryAction {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ResolveConflicts => "Resolve conflicts",
            Self::MoveToRun => "Move to run",
            Self::OpenTerminal => "Open terminal",
        }
    }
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

/// On-demand combined file diff load state for the selected `(repo, path)` at
/// the current snapshot revision.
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
#[serde(rename_all = "snake_case")]
pub enum CombinedDiffLoadState {
    #[n(0)]
    Loading,
    #[n(1)]
    Loaded(#[n(0)] FileDiff),
    #[n(2)]
    Unavailable {
        #[n(0)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    #[n(3)]
    Failed {
        #[n(0)]
        message: String,
    },
}

/// Non-loaded terminal outcome for an on-demand combined file diff request.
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
#[serde(rename_all = "snake_case")]
pub enum CombinedDiffOutcome {
    #[n(0)]
    Unavailable {
        #[n(0)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    #[n(1)]
    Failed {
        #[n(0)]
        message: String,
    },
}

/// Cached non-loaded combined diff outcome tagged with the exact
/// `(trunk_commit_id, megamerge_commit_id)` revision pair it belongs to.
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
pub struct CachedCombinedDiffOutcome {
    #[n(0)]
    #[serde(default)]
    pub diff_key: (String, String),
    #[n(1)]
    pub outcome: CombinedDiffOutcome,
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

/// In-flight `Move to run` submission awaiting host acknowledgment.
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
pub struct PendingWorkspaceMove {
    #[n(0)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    #[n(1)]
    pub target_run: RunId,
    #[n(2)]
    pub title: String,
    #[n(3)]
    pub submitted_revision: u64,
}

/// User-visible lifecycle state for a `Move to run` operation.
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
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMoveFeedback {
    #[n(0)]
    Pending {
        #[n(0)]
        target_run: RunId,
    },
    #[n(1)]
    Queued {
        #[n(0)]
        target_run: RunId,
        #[n(1)]
        file_count: usize,
    },
    #[n(2)]
    Applied {
        #[n(0)]
        target_run: RunId,
    },
    #[n(3)]
    Failed {
        #[n(0)]
        target_run: RunId,
        #[n(1)]
        message: String,
    },
}

/// In-flight `Create run from changes` submission awaiting host
/// acknowledgment and correlated `HostUpdate::Run`.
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
pub struct PendingWorkspaceExtract {
    #[n(0)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub file_count: usize,
    #[n(3)]
    pub submitted_revision: u64,
}

/// User-visible handoff receipt or error for `Create run from changes`.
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
#[serde(rename_all = "snake_case")]
pub enum WorkspaceExtractOutcome {
    #[n(0)]
    Pending,
    #[n(1)]
    Created {
        #[n(0)]
        run: RunId,
        #[n(1)]
        title: String,
        #[n(2)]
        file_count: usize,
    },
    #[n(2)]
    Failed {
        #[n(0)]
        message: String,
    },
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
    pub(crate) fn surface(&self) -> ProjectWorkspaceSurface {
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

/// Pure UI intents dispatched by the Workspace screen reducer.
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
pub enum ProjectWorkspaceIntent {
    #[n(0)]
    ToggleExclude {
        #[n(0)]
        run: RunId,
    },
    #[n(1)]
    SelectFile(#[n(0)] Option<(String, String)>),
    #[n(2)]
    SetRepoFilter(#[n(0)] Option<String>),
    #[n(3)]
    SetRunFilter(#[n(0)] Option<RunId>),
    #[n(4)]
    ClearFilters,
    #[n(5)]
    RetryFileDiff {
        #[n(0)]
        repo: String,
        #[n(1)]
        path: String,
    },
    #[n(6)]
    EditCommitTitle(#[n(0)] String),
    #[n(7)]
    PickTargetRun(#[n(0)] RunId),
    #[n(8)]
    ClickMoveToRun,
    #[n(9)]
    ClickStartNewRun {
        #[n(0)]
        model: ModelChoice,
        #[n(1)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    #[n(10)]
    ChooseDependencyFork {
        #[n(0)]
        parent_run: RunId,
        #[n(1)]
        model: ModelChoice,
    },
    #[n(11)]
    ChooseDependencyMove {
        #[n(0)]
        target_run: RunId,
    },
    #[n(12)]
    DismissDependency,
    #[n(13)]
    CancelQueuedRoute,
    #[n(14)]
    ClickUpdateFromMain,
    #[n(15)]
    ClickRebaseConflictedRun {
        #[n(0)]
        run: RunId,
    },
    #[n(16)]
    ClickDiscard,
    #[n(17)]
    ConfirmDiscard,
    #[n(18)]
    CancelDiscard,
    #[n(19)]
    ClickResolveWithAgent {
        #[n(0)]
        model: ModelChoice,
    },
    #[n(20)]
    ApplyManualResolution {
        #[n(0)]
        repo: String,
        #[n(1)]
        path: String,
        #[n(2)]
        choice: ManualConflictChoice,
    },
    #[n(21)]
    RetryRefresh,
    #[n(22)]
    ToggleTerminalPicker,
    #[n(23)]
    CloseTerminalPicker,
    #[n(24)]
    ClickOpenTerminal {
        #[n(0)]
        repo: Option<String>,
    },
    #[n(25)]
    ClickOpenInEditor {
        #[n(0)]
        file: Option<(String, String)>,
    },
}

/// Projected row for one run in the Workspace screen's left rail, combining
/// backend snapshot truth with optimistic toggle state.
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
pub struct ProjectWorkspaceRunRow {
    #[n(0)]
    pub run: RunId,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub status: WorkspaceRunStatus,
    #[n(3)]
    pub running: bool,
    /// Displayed excluded state (`optimistic_excluded` overriding `snapshot`
    /// until a newer snapshot revision arrives).
    #[n(4)]
    pub effective_excluded: bool,
    /// Whether an optimistic toggle is currently awaiting backend confirmation.
    #[n(5)]
    pub optimistic_pending: bool,
    #[n(6)]
    pub touched_repos: Vec<String>,
    #[n(7)]
    pub conflicted: bool,
    #[n(8)]
    pub queued_route: Option<QueuedWorkspaceRoute>,
    #[n(9)]
    pub needs_rebase: bool,
    #[n(10)]
    pub main_conflict_paths: Vec<String>,
}

/// Pure derived view model rendered by the Workspace screen (ADR 0045, ADR 0078 §6).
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
pub struct ProjectWorkspaceViewModel {
    #[n(0)]
    pub project: Option<ProjectId>,
    /// `true` once an authoritative [`ProjectWorkspaceSnapshot`] has arrived
    /// from the host; `false` while waiting for the first snapshot.
    #[n(1)]
    pub snapshot_loaded: bool,
    #[n(2)]
    pub surface: ProjectWorkspaceSurface,
    #[n(3)]
    pub primary_action: Option<WorkspacePrimaryAction>,
    #[n(4)]
    pub sidebar_indicator: Option<WorkspaceSidebarIndicator>,
    #[n(5)]
    pub repo_names: Vec<String>,
    #[n(6)]
    pub runs: Vec<ProjectWorkspaceRunRow>,
    #[n(7)]
    pub included_run_count: usize,
    #[n(8)]
    pub target_run: Option<RunId>,
    #[n(9)]
    pub selected_file: Option<(String, String)>,
    #[n(10)]
    pub selected_diff: Option<FileDiff>,
    #[n(11)]
    pub selected_diff_state: Option<CombinedDiffLoadState>,
    #[n(12)]
    pub conflicts: Vec<ProjectWorkspaceConflict>,
    #[n(13)]
    pub dirty_files: Vec<ProjectWorkspaceDirtyFile>,
    #[n(14)]
    pub dirty_repo_count: usize,
    #[n(15)]
    pub dirty_file_count: usize,
    #[n(16)]
    pub dirty_added: usize,
    #[n(17)]
    pub dirty_removed: usize,
    #[n(18)]
    pub user_commits_above_megamerge: usize,
    #[n(19)]
    pub visible_combined_files: Vec<ProjectWorkspaceCombinedFile>,
    #[n(20)]
    pub total_combined_file_count: usize,
    #[n(21)]
    pub omitted_large_files: Vec<ProjectWorkspaceOmittedFile>,
    #[n(22)]
    pub repo_errors: Vec<(String, String)>,
    #[n(23)]
    pub repo_filter: Option<String>,
    #[n(24)]
    pub run_filter: Option<RunId>,
    #[n(25)]
    pub commit_title: String,
    #[n(26)]
    pub queued_route: Option<QueuedWorkspaceRoute>,
    #[n(27)]
    pub move_feedback: Option<WorkspaceMoveFeedback>,
    #[n(28)]
    pub extract_outcome: Option<WorkspaceExtractOutcome>,
    #[n(29)]
    pub dependency_block: Option<WorkspaceDependencyBlock>,
    #[n(30)]
    pub origin_sync: WorkspaceOriginSync,
    #[n(31)]
    pub resolving_with_agent: bool,
    #[n(32)]
    pub last_notice: Option<String>,
    #[n(33)]
    pub confirming_discard: bool,
    #[n(34)]
    pub terminal_picker_open: bool,
    #[n(35)]
    pub can_move_to_run: bool,
    #[n(36)]
    pub can_start_new_run: bool,
    #[n(37)]
    pub can_discard: bool,
}

/// Serde adapter encoding `BTreeMap<(String, String), V>` as a native CBOR map
/// in binary formats (`heiko_crdt::canonical`) and as a sorted sequence of
/// `((String, String), V)` pairs in human-readable formats (`serde_json`).
mod tuple_key_map {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<K, V, S>(
        map: &BTreeMap<K, V>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        K: Serialize + Ord,
        V: Serialize,
        S: Serializer,
    {
        if serializer.is_human_readable() {
            serializer.collect_seq(map.iter())
        } else {
            map.serialize(serializer)
        }
    }

    pub fn deserialize<'de, K, V, D>(
        deserializer: D,
    ) -> Result<BTreeMap<K, V>, D::Error>
    where
        K: Deserialize<'de> + Ord,
        V: Deserialize<'de>,
        D: Deserializer<'de>,
    {
        if deserializer.is_human_readable() {
            let pairs = Vec::<(K, V)>::deserialize(deserializer)?;
            Ok(pairs.into_iter().collect())
        } else {
            BTreeMap::<K, V>::deserialize(deserializer)
        }
    }
}

/// Cached on-demand combined [`FileDiff`] tagged with the exact
/// `(trunk_commit_id, megamerge_commit_id)` revision pair it was rendered from.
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
pub struct CachedCombinedDiff {
    #[n(0)]
    #[serde(default)]
    pub diff_key: (String, String),
    #[n(1)]
    pub diff: FileDiff,
}

/// Device-local, pure serializable UI view state for one project's Workspace
/// screen (ADR 0045, ADR 0078 §6).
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
pub struct ProjectWorkspaceViewState {
    #[n(0)]
    #[serde(default)]
    pub selected_file: Option<(String, String)>,
    #[n(1)]
    #[serde(default)]
    pub repo_filter: Option<String>,
    #[n(2)]
    #[serde(default)]
    pub run_filter: Option<RunId>,
    #[n(3)]
    #[serde(default)]
    pub target_run: Option<RunId>,
    #[n(4)]
    #[serde(default)]
    pub commit_title: String,
    /// Optimistic `(toggle_snapshot_revision, excluded)` overrides per run.
    #[n(5)]
    #[serde(default)]
    pub optimistic_excluded: BTreeMap<RunId, (u64, bool)>,
    /// On-demand expanded `FileDiff`s for `CombinedDiff` entries keyed by
    /// `(repo, path)` and validated against `snapshot.repo_revisions`.
    #[n(6)]
    #[serde(default, with = "tuple_key_map")]
    pub loaded_combined_diffs: BTreeMap<(String, String), CachedCombinedDiff>,
    /// Reads still in flight, keyed by file and the revision requested.
    #[n(7)]
    #[serde(default, with = "tuple_key_map")]
    pending_combined_diffs: BTreeMap<(String, String), (String, String)>,
    /// Terminal non-loaded outcomes (`Unavailable` or `Failed`) for on-demand
    /// `CombinedDiff` requests, keyed by `(repo, path)` and validated against
    /// `snapshot.repo_revisions`.
    #[n(8)]
    #[serde(default, with = "tuple_key_map")]
    pub combined_diff_outcomes:
        BTreeMap<(String, String), CachedCombinedDiffOutcome>,
    /// Exact reviewed edit scope bound to the open inline Discard confirmation.
    #[n(9)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirming_discard: Option<WorkspaceDiscardScope>,
    /// Local notice surfaced when an open Discard confirmation is invalidated
    /// by newer edits before the user confirms.
    #[n(10)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_notice: Option<String>,
    /// In-flight `Move to run` submission awaiting host acknowledgment.
    #[n(11)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_move: Option<PendingWorkspaceMove>,
    /// User-visible status of the latest `Move to run` attempt.
    #[n(12)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_feedback: Option<WorkspaceMoveFeedback>,
    /// In-flight `Create run from changes` submission awaiting host reply.
    #[n(13)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_extract: Option<PendingWorkspaceExtract>,
    /// User-visible handoff receipt or error for `Create run from changes`.
    #[n(14)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract_outcome: Option<WorkspaceExtractOutcome>,
    /// Tracks whether the multi-repo terminal picker strip is open.
    #[n(15)]
    #[serde(default)]
    pub terminal_picker_open: bool,
    /// Tracks whether the view has observed dirty edits or an active queued
    /// route so `commit_title` resets cleanly once edits finish or are
    /// discarded, while surviving mid-turn collision returns.
    #[n(16)]
    #[serde(default)]
    had_dirty_or_queued: bool,
}

fn sanitize_single_line(raw: &str) -> String {
    raw.chars().filter(|&ch| ch != '\n' && ch != '\r').collect()
}

fn surface_of(
    snapshot: Option<&ProjectWorkspaceSnapshot>,
) -> ProjectWorkspaceSurface {
    snapshot.map_or(
        ProjectWorkspaceSurface::EmptyNoRepos,
        ProjectWorkspaceSnapshot::surface,
    )
}

fn primary_action_for(
    surface: ProjectWorkspaceSurface,
) -> Option<WorkspacePrimaryAction> {
    match surface {
        ProjectWorkspaceSurface::EmptyNoRepos => None,
        ProjectWorkspaceSurface::Conflicts => {
            Some(WorkspacePrimaryAction::ResolveConflicts)
        }
        ProjectWorkspaceSurface::YourChanges => {
            Some(WorkspacePrimaryAction::MoveToRun)
        }
        ProjectWorkspaceSurface::CombinedDiff => {
            Some(WorkspacePrimaryAction::OpenTerminal)
        }
    }
}

impl ProjectWorkspaceViewState {
    /// Effective excluded flag for `run`, applying any pending optimistic toggle
    /// over `snapshot`'s backend truth.
    pub fn effective_excluded(
        &self,
        snapshot: &ProjectWorkspaceSnapshot,
        run: &RunId,
    ) -> bool {
        if let Some((_, excluded)) = self.optimistic_excluded.get(run) {
            return *excluded;
        }
        snapshot
            .runs
            .iter()
            .find(|entry| &entry.run == run)
            .is_none_or(|entry| entry.excluded)
    }

    fn effective_queued_route<'a>(
        &self,
        snapshot: &'a ProjectWorkspaceSnapshot,
    ) -> Option<&'a QueuedWorkspaceRoute> {
        snapshot.queued_route.as_ref().filter(|queued| {
            snapshot.runs.iter().any(|entry| {
                entry.run == queued.target_run
                    && !self.effective_excluded(snapshot, &entry.run)
            })
        })
    }

    fn effective_dependency_block(
        &self,
        snapshot: &ProjectWorkspaceSnapshot,
    ) -> Option<WorkspaceDependencyBlock> {
        if !snapshot.is_dirty()
            || snapshot.has_conflicts()
            || self.effective_queued_route(snapshot).is_some()
        {
            return None;
        }
        let block = snapshot.dependency_block.as_ref()?;
        let blocking_runs: Vec<RunId> = block
            .blocking_runs
            .iter()
            .filter(|run_id| {
                snapshot.runs.iter().any(|entry| {
                    &entry.run == *run_id
                        && !self.effective_excluded(snapshot, &entry.run)
                })
            })
            .cloned()
            .collect();
        (!blocking_runs.is_empty()).then(|| WorkspaceDependencyBlock {
            blocking_runs,
            paths: block.paths.clone(),
            commit_title: block.commit_title.clone(),
        })
    }

    fn sanitized_repo_filter(
        &self,
        snapshot: Option<&ProjectWorkspaceSnapshot>,
    ) -> Option<String> {
        let snap = snapshot?;
        self.repo_filter
            .as_ref()
            .filter(|repo| snap.repo_names.contains(repo))
            .cloned()
    }

    fn sanitized_run_filter(
        &self,
        snapshot: Option<&ProjectWorkspaceSnapshot>,
    ) -> Option<RunId> {
        let snap = snapshot?;
        self.run_filter
            .as_ref()
            .filter(|run| snap.runs.iter().any(|entry| &entry.run == *run))
            .cloned()
    }

    fn sanitized_target_run(
        &self,
        snapshot: Option<&ProjectWorkspaceSnapshot>,
    ) -> Option<RunId> {
        let snap = snapshot?;
        if let Some(current) = &self.target_run
            && snap.runs.iter().any(|entry| {
                &entry.run == current
                    && !self.effective_excluded(snap, &entry.run)
            })
        {
            return Some(current.clone());
        }
        snap.runs
            .iter()
            .find(|entry| !self.effective_excluded(snap, &entry.run))
            .map(|entry| entry.run.clone())
    }

    fn visible_combined_files<'a>(
        snapshot: &'a ProjectWorkspaceSnapshot,
        repo_filter: Option<&str>,
        run_filter: Option<&RunId>,
    ) -> Vec<&'a ProjectWorkspaceCombinedFile> {
        snapshot
            .combined_files
            .iter()
            .filter(|file| {
                repo_filter.is_none_or(|repo| file.repo == repo)
                    && run_filter
                        .is_none_or(|run| file.touched_by.contains(run))
            })
            .collect()
    }

    fn file_exists_on_surface(
        snapshot: Option<&ProjectWorkspaceSnapshot>,
        surface: ProjectWorkspaceSurface,
        repo_filter: Option<&str>,
        run_filter: Option<&RunId>,
        repo: &str,
        path: &str,
    ) -> bool {
        let Some(snap) = snapshot else {
            return false;
        };
        match surface {
            ProjectWorkspaceSurface::EmptyNoRepos => false,
            ProjectWorkspaceSurface::Conflicts => snap
                .conflicts
                .iter()
                .any(|c| c.repo == repo && c.path == path),
            ProjectWorkspaceSurface::YourChanges => snap
                .dirty_files
                .iter()
                .any(|f| f.repo == repo && f.path == path),
            ProjectWorkspaceSurface::CombinedDiff => {
                Self::visible_combined_files(snap, repo_filter, run_filter)
                    .into_iter()
                    .any(|f| f.repo == repo && f.path == path)
            }
        }
    }

    fn sanitized_selected_file(
        &self,
        snapshot: Option<&ProjectWorkspaceSnapshot>,
        surface: ProjectWorkspaceSurface,
        repo_filter: Option<&str>,
        run_filter: Option<&RunId>,
    ) -> Option<(String, String)> {
        let (repo, path) = self.selected_file.as_ref()?;
        Self::file_exists_on_surface(
            snapshot,
            surface,
            repo_filter,
            run_filter,
            repo,
            path,
        )
        .then(|| (repo.clone(), path.clone()))
    }

    fn sanitize(&mut self, snapshot: Option<&ProjectWorkspaceSnapshot>) {
        self.commit_title = sanitize_single_line(&self.commit_title);
        self.repo_filter = self.sanitized_repo_filter(snapshot);
        self.run_filter = self.sanitized_run_filter(snapshot);
        self.target_run = self.sanitized_target_run(snapshot);
        let surface = surface_of(snapshot);
        self.selected_file = self.sanitized_selected_file(
            snapshot,
            surface,
            self.repo_filter.as_deref(),
            self.run_filter.as_ref(),
        );
        match snapshot {
            Some(snap) => {
                self.pending_combined_diffs
                    .retain(|(repo, path), revision| {
                        *revision == snap.diff_key_for(repo)
                            && snap
                                .combined_files
                                .iter()
                                .any(|f| &f.repo == repo && &f.path == path)
                    });
                self.loaded_combined_diffs.retain(|(repo, path), cached| {
                    cached.diff_key == snap.diff_key_for(repo)
                        && snap.combined_files.iter().any(|f| {
                            &f.repo == repo
                                && &f.path == path
                                && f.kind == cached.diff.kind
                                && f.added == cached.diff.added
                                && f.removed == cached.diff.removed
                        })
                });
                self.combined_diff_outcomes.retain(|(repo, path), cached| {
                    cached.diff_key == snap.diff_key_for(repo)
                        && snap
                            .combined_files
                            .iter()
                            .any(|f| &f.repo == repo && &f.path == path)
                });
                if let Some(scope) = &self.confirming_discard {
                    if snap.repo_names.is_empty()
                        || !snap.is_dirty()
                        || snap.has_conflicts()
                        || self.effective_queued_route(snap).is_some()
                        || self.pending_move.is_some()
                        || self.pending_extract.is_some()
                    {
                        self.confirming_discard = None;
                    } else if *scope != snap.discard_scope() {
                        self.confirming_discard = None;
                        self.local_notice = Some(
                            "Your changes updated — review the latest changes before discarding."
                                .to_owned(),
                        );
                    }
                }
                if !snap.is_dirty() {
                    self.local_notice = None;
                }
                if snap.repo_names.len() <= 1 {
                    self.terminal_picker_open = false;
                }
            }
            None => {
                self.optimistic_excluded.clear();
                self.loaded_combined_diffs.clear();
                self.pending_combined_diffs.clear();
                self.combined_diff_outcomes.clear();
                self.confirming_discard = None;
                self.local_notice = None;
                self.pending_move = None;
                self.move_feedback = None;
                self.pending_extract = None;
                self.extract_outcome = None;
                self.terminal_picker_open = false;
            }
        }
    }

    /// Reconciles local view state when an authoritative
    /// [`ProjectWorkspaceSnapshot`] arrives from the host.
    ///
    /// Returns any follow-up [`WorkspaceEvent`]s needed (such as re-requesting
    /// the selected `CombinedDiff` file whose cached revision was invalidated).
    pub fn on_snapshot(
        &mut self,
        snapshot: &ProjectWorkspaceSnapshot,
    ) -> Vec<WorkspaceEvent> {
        self.optimistic_excluded
            .retain(|run_id, (toggle_rev, desired)| {
                if snapshot.revision > *toggle_rev {
                    return false;
                }
                let Some(entry) =
                    snapshot.runs.iter().find(|r| &r.run == run_id)
                else {
                    return snapshot.revision < *toggle_rev;
                };
                !(snapshot.revision == *toggle_rev
                    && entry.excluded == *desired)
            });

        if let Some(pending) = self.pending_move.clone() {
            if let Some(queued) = self.effective_queued_route(snapshot)
                && queued.target_run == pending.target_run
            {
                self.pending_move = None;
                self.move_feedback = Some(WorkspaceMoveFeedback::Queued {
                    target_run: queued.target_run.clone(),
                    file_count: queued.file_count,
                });
            } else if !snapshot.is_dirty()
                && snapshot.revision > pending.submitted_revision
            {
                self.pending_move = None;
                self.move_feedback = Some(WorkspaceMoveFeedback::Applied {
                    target_run: pending.target_run,
                });
            } else if snapshot.revision > pending.submitted_revision
                || !snapshot.runs.iter().any(|r| {
                    r.run == pending.target_run
                        && !self.effective_excluded(snapshot, &r.run)
                })
            {
                self.pending_move = None;
                self.move_feedback = Some(WorkspaceMoveFeedback::Failed {
                    target_run: pending.target_run,
                    message: snapshot.last_notice.clone().unwrap_or_else(
                        || {
                            "Move did not complete — your changes are still here."
                                .to_owned()
                        },
                    ),
                });
            }
        } else if let Some(WorkspaceMoveFeedback::Queued { target_run, .. }) =
            self.move_feedback.clone()
            && self.effective_queued_route(snapshot).is_none()
        {
            if !snapshot.is_dirty() {
                self.move_feedback =
                    Some(WorkspaceMoveFeedback::Applied { target_run });
            } else {
                self.move_feedback = None;
            }
        }

        if let Some(pending) = &self.pending_extract {
            if snapshot.dependency_block.is_some() {
                self.pending_extract = None;
                self.extract_outcome = None;
            } else if snapshot.revision > pending.submitted_revision
                && snapshot.is_dirty()
                && snapshot.last_notice.is_some()
            {
                let message =
                    snapshot.last_notice.clone().unwrap_or_else(|| {
                        "Could not create a new run.".to_owned()
                    });
                self.pending_extract = None;
                self.extract_outcome =
                    Some(WorkspaceExtractOutcome::Failed { message });
            }
        }

        let has_pending_edits = snapshot.is_dirty()
            || self.effective_queued_route(snapshot).is_some()
            || self.pending_move.is_some()
            || self.pending_extract.is_some();
        if has_pending_edits {
            self.had_dirty_or_queued = true;
        } else if self.had_dirty_or_queued {
            self.commit_title.clear();
            self.had_dirty_or_queued = false;
        }

        let had_requested_selection =
            self.selected_file.as_ref().is_some_and(|key| {
                self.loaded_combined_diffs.contains_key(key)
                    || self.pending_combined_diffs.contains_key(key)
                    || self.combined_diff_outcomes.contains_key(key)
            });

        self.sanitize(Some(snapshot));

        let mut events = Vec::new();
        if had_requested_selection
            && surface_of(Some(snapshot))
                == ProjectWorkspaceSurface::CombinedDiff
            && let Some(key) = self.selected_file.clone()
            && !self.combined_diff_outcomes.contains_key(&key)
        {
            events.extend(self.request_combined_diff(snapshot, key));
        }
        events
    }

    fn request_combined_diff(
        &mut self,
        snap: &ProjectWorkspaceSnapshot,
        key: (String, String),
    ) -> Option<WorkspaceEvent> {
        if self.loaded_combined_diffs.contains_key(&key)
            || self.pending_combined_diffs.contains_key(&key)
        {
            return None;
        }
        self.combined_diff_outcomes.remove(&key);
        let diff_key = snap.diff_key_for(&key.0);
        self.pending_combined_diffs
            .insert(key.clone(), diff_key.clone());
        let (repo, path) = key;
        Some(WorkspaceEvent::LoadProjectWorkspaceFileDiff {
            project: snap.project.clone(),
            repo,
            path,
            diff_key,
        })
    }

    /// Records a host failure for an in-flight `Move to run` request, clearing
    /// the pending guard while preserving local edits and the typed summary.
    pub fn on_move_failed(&mut self, request: Option<&str>, message: String) {
        if !self
            .pending_move
            .as_ref()
            .is_some_and(|pending| pending.request.as_deref() == request)
        {
            return;
        }

        if let Some(pending) = self.pending_move.take() {
            self.move_feedback = Some(WorkspaceMoveFeedback::Failed {
                target_run: pending.target_run,
                message,
            });
        }
    }

    /// Correlates a newly created [`RunView`] with an in-flight `Create run
    /// from changes` request. Returns `true` when the request matched.
    pub fn on_extracted_run(
        &mut self,
        run: &RunId,
        title: &str,
        request: Option<&str>,
    ) -> bool {
        let Some(pending) = &self.pending_extract else {
            return false;
        };
        let matches = match (pending.request.as_deref(), request) {
            (Some(expected), Some(actual)) => expected == actual,
            _ => false,
        };
        if !matches {
            return false;
        }
        let pending = self.pending_extract.take().expect("checked");
        let resolved_title = if !title.trim().is_empty() {
            title.trim().to_owned()
        } else if !pending.title.trim().is_empty() {
            pending.title
        } else {
            run.0.to_string()
        };
        self.extract_outcome = Some(WorkspaceExtractOutcome::Created {
            run: run.clone(),
            title: resolved_title,
            file_count: pending.file_count,
        });
        true
    }

    /// Records a host failure for an in-flight `Create run from changes`
    /// request, preserving local edits and the typed summary.
    pub fn on_extract_failed(
        &mut self,
        request: Option<&str>,
        message: String,
    ) {
        if !self
            .pending_extract
            .as_ref()
            .is_some_and(|pending| pending.request.as_deref() == request)
        {
            return;
        }

        if self.pending_extract.take().is_some() {
            self.extract_outcome =
                Some(WorkspaceExtractOutcome::Failed { message });
        }
    }

    /// Applies an on-demand [`FileDiff`] response for `(repo, path)` in the
    /// combined diff against `main`, rejecting replies whose `diff_key` does
    /// not match the current snapshot revision.
    pub fn on_file_diff(
        &mut self,
        snapshot: Option<&ProjectWorkspaceSnapshot>,
        repo: String,
        path: String,
        diff_key: (String, String),
        diff: Option<FileDiff>,
        error: Option<String>,
    ) {
        let key = (repo, path);
        let Some(snap) = snapshot else {
            self.pending_combined_diffs.remove(&key);
            self.loaded_combined_diffs.remove(&key);
            self.combined_diff_outcomes.remove(&key);
            return;
        };
        let expected_key = snap.diff_key_for(&key.0);
        if diff_key != expected_key {
            // Stale out-of-order reply for a previous revision: ignore without
            // disturbing any newer cached diff or status.
            return;
        }
        self.pending_combined_diffs.remove(&key);
        let matching_entry = snap
            .combined_files
            .iter()
            .find(|f| f.repo == key.0 && f.path == key.1);
        let Some(entry) = matching_entry else {
            self.loaded_combined_diffs.remove(&key);
            self.combined_diff_outcomes.remove(&key);
            return;
        };
        let matches_entry = |diff: &FileDiff| {
            diff.path == key.1
                && entry.kind == diff.kind
                && entry.added == diff.added
                && entry.removed == diff.removed
        };
        if self.loaded_combined_diffs.get(&key).is_some_and(|cached| {
            cached.diff_key == diff_key && matches_entry(&cached.diff)
        }) {
            return;
        }

        if let Some(message) = error {
            self.loaded_combined_diffs.remove(&key);
            self.combined_diff_outcomes.insert(
                key,
                CachedCombinedDiffOutcome {
                    diff_key,
                    outcome: CombinedDiffOutcome::Failed { message },
                },
            );
            return;
        }
        match diff {
            Some(file_diff) if matches_entry(&file_diff) => {
                self.combined_diff_outcomes.remove(&key);
                self.loaded_combined_diffs.insert(
                    key,
                    CachedCombinedDiff {
                        diff_key,
                        diff: file_diff,
                    },
                );
            }
            _ => {
                self.loaded_combined_diffs.remove(&key);
                self.combined_diff_outcomes.insert(
                    key,
                    CachedCombinedDiffOutcome {
                        diff_key,
                        outcome: CombinedDiffOutcome::Unavailable {
                            reason: None,
                        },
                    },
                );
            }
        }
    }

    /// Pure reducer handling one [`ProjectWorkspaceIntent`] against the latest
    /// [`ProjectWorkspaceSnapshot`] and returning any resulting
    /// [`WorkspaceEvent`]s for the host.
    pub fn reduce(
        &mut self,
        snapshot: Option<&ProjectWorkspaceSnapshot>,
        intent: ProjectWorkspaceIntent,
    ) -> Vec<WorkspaceEvent> {
        self.sanitize(snapshot);
        let mut events = Vec::new();

        match intent {
            ProjectWorkspaceIntent::ToggleExclude { run } => {
                if let Some(snap) = snapshot
                    && snap.runs.iter().any(|entry| entry.run == run)
                {
                    let next_excluded = !self.effective_excluded(snap, &run);
                    self.optimistic_excluded
                        .insert(run.clone(), (snap.revision, next_excluded));
                    events.push(WorkspaceEvent::SetRunWorkspaceExcluded {
                        project: snap.project.clone(),
                        run,
                        excluded: next_excluded,
                    });
                }
            }
            ProjectWorkspaceIntent::SelectFile(selection) => match selection {
                None => {
                    self.selected_file = None;
                }
                Some((repo, path)) => {
                    let surface = surface_of(snapshot);
                    if Self::file_exists_on_surface(
                        snapshot,
                        surface,
                        self.repo_filter.as_deref(),
                        self.run_filter.as_ref(),
                        &repo,
                        &path,
                    ) {
                        self.selected_file = Some((repo.clone(), path.clone()));
                        if surface == ProjectWorkspaceSurface::CombinedDiff
                            && let Some(snap) = snapshot
                        {
                            events.extend(
                                self.request_combined_diff(snap, (repo, path)),
                            );
                        }
                    }
                }
            },
            ProjectWorkspaceIntent::SetRepoFilter(filter) => {
                self.repo_filter = filter.filter(|repo| {
                    snapshot.is_some_and(|s| s.repo_names.contains(repo))
                });
            }
            ProjectWorkspaceIntent::SetRunFilter(filter) => {
                self.run_filter = filter.filter(|run| {
                    snapshot.is_some_and(|s| {
                        s.runs.iter().any(|entry| &entry.run == run)
                    })
                });
            }
            ProjectWorkspaceIntent::ClearFilters => {
                self.repo_filter = None;
                self.run_filter = None;
            }
            ProjectWorkspaceIntent::RetryFileDiff { repo, path } => {
                if let Some(snap) = snapshot
                    && surface_of(Some(snap))
                        == ProjectWorkspaceSurface::CombinedDiff
                    && Self::file_exists_on_surface(
                        Some(snap),
                        ProjectWorkspaceSurface::CombinedDiff,
                        self.repo_filter.as_deref(),
                        self.run_filter.as_ref(),
                        &repo,
                        &path,
                    )
                {
                    let key = (repo, path);
                    self.selected_file = Some(key.clone());
                    events.extend(self.request_combined_diff(snap, key));
                }
            }
            ProjectWorkspaceIntent::EditCommitTitle(title) => {
                self.commit_title = sanitize_single_line(&title);
            }
            ProjectWorkspaceIntent::PickTargetRun(run) => {
                if let Some(snap) = snapshot
                    && snap.runs.iter().any(|entry| {
                        entry.run == run
                            && !self.effective_excluded(snap, &entry.run)
                    })
                {
                    self.target_run = Some(run);
                }
            }
            ProjectWorkspaceIntent::ClickMoveToRun => {
                if let Some(snap) = snapshot
                    && self.can_act_on_dirty(snap)
                    && let Some(target_run) = self.target_run.clone()
                {
                    let title = self.commit_title.trim().to_owned();
                    self.begin_move_to_run(
                        snap,
                        target_run,
                        title,
                        &mut events,
                    );
                }
            }
            ProjectWorkspaceIntent::ClickStartNewRun { model, request } => {
                if let Some(snap) = snapshot
                    && self.can_act_on_dirty(snap)
                {
                    let title = self.commit_title.trim().to_owned();
                    self.had_dirty_or_queued = true;
                    self.confirming_discard = None;
                    self.local_notice = None;
                    self.pending_extract = Some(PendingWorkspaceExtract {
                        request: request.clone(),
                        title: title.clone(),
                        file_count: snap.dirty_files.len(),
                        submitted_revision: snap.revision,
                    });
                    self.extract_outcome =
                        Some(WorkspaceExtractOutcome::Pending);
                    events.push(WorkspaceEvent::StartRunFromWorkspace {
                        project: snap.project.clone(),
                        title,
                        model,
                        request,
                    });
                }
            }
            ProjectWorkspaceIntent::ChooseDependencyFork {
                parent_run,
                model,
            } => {
                if let Some(snap) = snapshot
                    && !snap.repo_names.is_empty()
                    && self.pending_move.is_none()
                    && self.pending_extract.is_none()
                    && let Some(block) = self.effective_dependency_block(snap)
                    && block.blocking_runs.contains(&parent_run)
                {
                    let typed = self.commit_title.trim();
                    let title = if typed.is_empty() {
                        block.commit_title
                    } else {
                        typed.to_owned()
                    };
                    self.had_dirty_or_queued = true;
                    events.push(
                        WorkspaceEvent::ForkRunFromWorkspaceDependency {
                            project: snap.project.clone(),
                            parent_run,
                            title,
                            model,
                            request: None,
                        },
                    );
                }
            }
            ProjectWorkspaceIntent::ChooseDependencyMove { target_run } => {
                if let Some(snap) = snapshot
                    && !snap.repo_names.is_empty()
                    && self.pending_move.is_none()
                    && self.pending_extract.is_none()
                    && let Some(block) = self.effective_dependency_block(snap)
                    && block.blocking_runs.contains(&target_run)
                {
                    let typed = self.commit_title.trim();
                    let title = if typed.is_empty() {
                        block.commit_title
                    } else {
                        typed.to_owned()
                    };
                    self.target_run = Some(target_run.clone());
                    self.begin_move_to_run(
                        snap,
                        target_run,
                        title,
                        &mut events,
                    );
                }
            }
            ProjectWorkspaceIntent::DismissDependency => {
                if let Some(snap) = snapshot
                    && snap.dependency_block.is_some()
                {
                    events.push(WorkspaceEvent::DismissWorkspaceDependency {
                        project: snap.project.clone(),
                    });
                }
            }
            ProjectWorkspaceIntent::CancelQueuedRoute => {
                if let Some(snap) = snapshot
                    && self.effective_queued_route(snap).is_some()
                {
                    events.push(WorkspaceEvent::CancelQueuedWorkspaceRoute {
                        project: snap.project.clone(),
                    });
                }
            }
            ProjectWorkspaceIntent::ClickUpdateFromMain => {
                if let Some(snap) = snapshot
                    && !snap.repo_names.is_empty()
                {
                    events.push(WorkspaceEvent::UpdateProjectFromMain {
                        project: snap.project.clone(),
                    });
                }
            }
            ProjectWorkspaceIntent::ClickRebaseConflictedRun { run } => {
                if let Some(snap) = snapshot
                    && !snap.repo_names.is_empty()
                    && snap.runs.iter().any(|entry| entry.run == run)
                    && (snap
                        .origin_sync
                        .main_conflicted_runs
                        .iter()
                        .any(|(r, _)| r == &run)
                        || snap.origin_sync.un_rebased_runs.contains(&run))
                {
                    events.push(WorkspaceEvent::RebaseConflictedWorkspaceRun {
                        project: snap.project.clone(),
                        run,
                    });
                }
            }
            ProjectWorkspaceIntent::ClickDiscard => {
                if let Some(snap) = snapshot
                    && self.can_act_on_dirty(snap)
                {
                    self.local_notice = None;
                    self.confirming_discard = Some(snap.discard_scope());
                }
            }
            ProjectWorkspaceIntent::ConfirmDiscard => {
                let confirmed_scope = self.confirming_discard.take();
                if let Some(scope) = confirmed_scope
                    && let Some(snap) = snapshot
                    && self.can_act_on_dirty(snap)
                {
                    if scope == snap.discard_scope() {
                        events.push(WorkspaceEvent::DiscardWorkspaceEdits {
                            project: snap.project.clone(),
                            expected: Some(scope),
                        });
                    } else {
                        self.local_notice = Some(
                            "Your changes updated — review the latest changes before discarding."
                                .to_owned(),
                        );
                    }
                }
            }
            ProjectWorkspaceIntent::CancelDiscard => {
                self.confirming_discard = None;
            }
            ProjectWorkspaceIntent::ClickResolveWithAgent { model } => {
                if let Some(snap) = snapshot
                    && snap.has_conflicts()
                    && !snap.resolving_with_agent
                {
                    events.push(
                        WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
                            project: snap.project.clone(),
                            model,
                        },
                    );
                }
            }
            ProjectWorkspaceIntent::ApplyManualResolution {
                repo,
                path,
                choice,
            } => {
                if let Some(snap) = snapshot
                    && let Some(conflict) = snap
                        .conflicts
                        .iter()
                        .find(|c| c.repo == repo && c.path == path)
                {
                    let allowed = match choice {
                        ManualConflictChoice::WorkingCopy => {
                            conflict.resolution_state
                                == ConflictResolutionState::ReadyToApply
                        }
                        ManualConflictChoice::KeepPresent
                        | ManualConflictChoice::Delete => conflict
                            .resolution_state
                            == ConflictResolutionState::MarkerlessNeedsChoice,
                    };
                    if allowed {
                        events.push(
                            WorkspaceEvent::ApplyManualWorkspaceResolution {
                                project: snap.project.clone(),
                                repo,
                                path,
                                choice,
                            },
                        );
                    }
                }
            }
            ProjectWorkspaceIntent::RetryRefresh => {
                if let Some(snap) = snapshot {
                    events.push(WorkspaceEvent::RefreshProjectWorkspace {
                        project: snap.project.clone(),
                    });
                }
            }
            ProjectWorkspaceIntent::ToggleTerminalPicker => {
                if snapshot.is_some_and(|s| s.repo_names.len() > 1) {
                    self.terminal_picker_open = !self.terminal_picker_open;
                } else {
                    self.terminal_picker_open = false;
                }
            }
            ProjectWorkspaceIntent::CloseTerminalPicker => {
                self.terminal_picker_open = false;
            }
            ProjectWorkspaceIntent::ClickOpenTerminal { repo } => {
                self.terminal_picker_open = false;
                if let Some(snap) = snapshot
                    && !snap.repo_names.is_empty()
                    && repo
                        .as_ref()
                        .is_none_or(|name| snap.repo_names.contains(name))
                {
                    events.push(WorkspaceEvent::OpenProjectTerminal {
                        project: snap.project.clone(),
                        repo,
                    });
                }
            }
            ProjectWorkspaceIntent::ClickOpenInEditor { file } => {
                if let Some(snap) = snapshot
                    && !snap.repo_names.is_empty()
                    && file.as_ref().is_none_or(|(repo, path)| {
                        snap.repo_names.contains(repo) && !path.is_empty()
                    })
                {
                    events.push(WorkspaceEvent::OpenProjectInEditor {
                        project: snap.project.clone(),
                        file,
                    });
                }
            }
        }

        self.sanitize(snapshot);
        events
    }

    fn can_act_on_dirty(&self, snap: &ProjectWorkspaceSnapshot) -> bool {
        !snap.repo_names.is_empty()
            && snap.is_dirty()
            && !snap.has_conflicts()
            && self.effective_queued_route(snap).is_none()
            && self.pending_move.is_none()
            && self.pending_extract.is_none()
    }

    fn begin_move_to_run(
        &mut self,
        snap: &ProjectWorkspaceSnapshot,
        target_run: RunId,
        title: String,
        events: &mut Vec<WorkspaceEvent>,
    ) {
        self.had_dirty_or_queued = true;
        self.confirming_discard = None;
        self.local_notice = None;
        self.pending_move = Some(PendingWorkspaceMove {
            request: None,
            target_run: target_run.clone(),
            title: title.clone(),
            submitted_revision: snap.revision,
        });
        self.move_feedback = Some(WorkspaceMoveFeedback::Pending {
            target_run: target_run.clone(),
        });
        events.push(WorkspaceEvent::MoveWorkspaceToRun {
            project: snap.project.clone(),
            target_run,
            title,
            request: None,
        });
    }

    fn empty_view_model(
        surface: ProjectWorkspaceSurface,
    ) -> ProjectWorkspaceViewModel {
        ProjectWorkspaceViewModel {
            project: None,
            snapshot_loaded: false,
            surface,
            primary_action: None,
            sidebar_indicator: None,
            repo_names: Vec::new(),
            runs: Vec::new(),
            included_run_count: 0,
            target_run: None,
            selected_file: None,
            selected_diff: None,
            selected_diff_state: None,
            conflicts: Vec::new(),
            dirty_files: Vec::new(),
            dirty_repo_count: 0,
            dirty_file_count: 0,
            dirty_added: 0,
            dirty_removed: 0,
            user_commits_above_megamerge: 0,
            visible_combined_files: Vec::new(),
            total_combined_file_count: 0,
            omitted_large_files: Vec::new(),
            repo_errors: Vec::new(),
            repo_filter: None,
            run_filter: None,
            commit_title: String::new(),
            queued_route: None,
            move_feedback: None,
            extract_outcome: None,
            dependency_block: None,
            origin_sync: WorkspaceOriginSync::default(),
            resolving_with_agent: false,
            last_notice: None,
            confirming_discard: false,
            terminal_picker_open: false,
            can_move_to_run: false,
            can_start_new_run: false,
            can_discard: false,
        }
    }

    /// Builds an honest loading [`ProjectWorkspaceViewModel`] when a project
    /// has listed repositories in the catalog but the first authoritative
    /// [`ProjectWorkspaceSnapshot`] has not arrived from the host yet.
    pub fn loading_view_model(
        project: ProjectId,
        repo_names: Vec<String>,
    ) -> ProjectWorkspaceViewModel {
        let surface = if repo_names.is_empty() {
            ProjectWorkspaceSurface::EmptyNoRepos
        } else {
            ProjectWorkspaceSurface::CombinedDiff
        };
        ProjectWorkspaceViewModel {
            project: Some(project),
            repo_names,
            ..Self::empty_view_model(surface)
        }
    }

    /// Computes the pure, fully sanitized [`ProjectWorkspaceViewModel`] for
    /// rendering the Workspace screen.
    pub fn view_model(
        &self,
        snapshot: Option<&ProjectWorkspaceSnapshot>,
    ) -> ProjectWorkspaceViewModel {
        let surface = surface_of(snapshot);
        let primary_action = primary_action_for(surface);
        let repo_filter = self.sanitized_repo_filter(snapshot);
        let run_filter = self.sanitized_run_filter(snapshot);
        let target_run = self.sanitized_target_run(snapshot);
        let selected_file = self.sanitized_selected_file(
            snapshot,
            surface,
            repo_filter.as_deref(),
            run_filter.as_ref(),
        );
        let commit_title = sanitize_single_line(&self.commit_title);

        let Some(snap) = snapshot else {
            return ProjectWorkspaceViewModel {
                primary_action,
                commit_title,
                ..Self::empty_view_model(surface)
            };
        };

        let queued_route = self.effective_queued_route(snap).cloned();
        let dependency_block = self.effective_dependency_block(snap);

        let mut included_run_count = 0usize;
        let runs: Vec<ProjectWorkspaceRunRow> = snap
            .runs
            .iter()
            .map(|entry| {
                let effective_excluded =
                    self.effective_excluded(snap, &entry.run);
                if !effective_excluded {
                    included_run_count += 1;
                }
                let optimistic_pending = self
                    .optimistic_excluded
                    .get(&entry.run)
                    .is_some_and(|(_, ex)| *ex != entry.excluded);
                let run_queued = queued_route
                    .as_ref()
                    .filter(|qr| qr.target_run == entry.run)
                    .cloned();
                let needs_rebase =
                    snap.origin_sync.un_rebased_runs.contains(&entry.run);
                let main_conflict_paths = snap
                    .origin_sync
                    .main_conflicted_runs
                    .iter()
                    .find(|(r, _)| r == &entry.run)
                    .map(|(_, paths)| paths.clone())
                    .unwrap_or_default();
                ProjectWorkspaceRunRow {
                    run: entry.run.clone(),
                    title: entry.title.clone(),
                    status: entry.status,
                    running: entry.running,
                    effective_excluded,
                    optimistic_pending,
                    touched_repos: entry.touched_repos.clone(),
                    conflicted: entry.conflicted,
                    queued_route: run_queued,
                    needs_rebase,
                    main_conflict_paths,
                }
            })
            .collect();

        let visible_combined_files: Vec<ProjectWorkspaceCombinedFile> =
            Self::visible_combined_files(
                snap,
                repo_filter.as_deref(),
                run_filter.as_ref(),
            )
            .into_iter()
            .cloned()
            .collect();

        let selected_diff =
            selected_file
                .as_ref()
                .and_then(|(repo, path)| match surface {
                    ProjectWorkspaceSurface::EmptyNoRepos => None,
                    ProjectWorkspaceSurface::Conflicts => snap
                        .conflicts
                        .iter()
                        .find(|c| &c.repo == repo && &c.path == path)
                        .and_then(|c| c.diff.clone()),
                    ProjectWorkspaceSurface::YourChanges => snap
                        .dirty_files
                        .iter()
                        .find(|f| &f.repo == repo && &f.path == path)
                        .and_then(|f| f.diff.clone()),
                    ProjectWorkspaceSurface::CombinedDiff => self
                        .loaded_combined_diffs
                        .get(&(repo.clone(), path.clone()))
                        .filter(|cached| {
                            cached.diff_key == snap.diff_key_for(repo)
                                && snap.combined_files.iter().any(|f| {
                                    &f.repo == repo
                                        && &f.path == path
                                        && f.kind == cached.diff.kind
                                        && f.added == cached.diff.added
                                        && f.removed == cached.diff.removed
                                })
                        })
                        .map(|cached| cached.diff.clone()),
                });

        let selected_diff_state = if surface
            == ProjectWorkspaceSurface::CombinedDiff
            && let Some((repo, path)) = &selected_file
        {
            if let Some(diff) = &selected_diff {
                Some(CombinedDiffLoadState::Loaded(diff.clone()))
            } else if let Some(cached) = self
                .combined_diff_outcomes
                .get(&(repo.clone(), path.clone()))
                .filter(|cached| cached.diff_key == snap.diff_key_for(repo))
            {
                Some(match &cached.outcome {
                    CombinedDiffOutcome::Unavailable { reason } => {
                        CombinedDiffLoadState::Unavailable {
                            reason: reason.clone(),
                        }
                    }
                    CombinedDiffOutcome::Failed { message } => {
                        CombinedDiffLoadState::Failed {
                            message: message.clone(),
                        }
                    }
                })
            } else {
                Some(CombinedDiffLoadState::Loading)
            }
        } else {
            None
        };

        let has_repos = !snap.repo_names.is_empty();
        let routing_busy =
            self.pending_move.is_some() || self.pending_extract.is_some();
        let can_move_to_run = has_repos
            && surface == ProjectWorkspaceSurface::YourChanges
            && queued_route.is_none()
            && !routing_busy
            && target_run.is_some();
        let can_start_new_run = has_repos
            && surface == ProjectWorkspaceSurface::YourChanges
            && queued_route.is_none()
            && !routing_busy;
        let can_discard = has_repos
            && snap.is_dirty()
            && !snap.has_conflicts()
            && queued_route.is_none()
            && !routing_busy;
        let confirming_discard = can_discard
            && self
                .confirming_discard
                .as_ref()
                .is_some_and(|scope| *scope == snap.discard_scope());
        let terminal_picker_open =
            self.terminal_picker_open && snap.repo_names.len() > 1;
        let dirty_file_count = snap.dirty_files.len();
        let dirty_repo_count = snap
            .dirty_files
            .iter()
            .map(|f| f.repo.as_str())
            .filter(|r| !r.is_empty())
            .collect::<BTreeSet<_>>()
            .len();

        let last_notice = self
            .local_notice
            .clone()
            .or_else(|| snap.last_notice.clone());

        ProjectWorkspaceViewModel {
            project: Some(snap.project.clone()),
            snapshot_loaded: true,
            surface,
            primary_action,
            sidebar_indicator: snap.sidebar_indicator(),
            repo_names: snap.repo_names.clone(),
            runs,
            included_run_count,
            target_run,
            selected_file,
            selected_diff,
            selected_diff_state,
            conflicts: snap.conflicts.clone(),
            dirty_files: snap.dirty_files.clone(),
            dirty_repo_count,
            dirty_file_count,
            dirty_added: snap.dirty_added,
            dirty_removed: snap.dirty_removed,
            user_commits_above_megamerge: snap.user_commits_above_megamerge,
            visible_combined_files,
            total_combined_file_count: snap.combined_files.len(),
            omitted_large_files: snap.omitted_large_files.clone(),
            repo_errors: snap.repo_errors.clone(),
            repo_filter,
            run_filter,
            commit_title,
            queued_route,
            move_feedback: self.move_feedback.clone(),
            extract_outcome: self.extract_outcome.clone(),
            dependency_block,
            origin_sync: snap.origin_sync.clone(),
            resolving_with_agent: snap.resolving_with_agent,
            last_notice,
            confirming_discard,
            terminal_picker_open,
            can_move_to_run,
            can_start_new_run,
            can_discard,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hegel::{Generator as _, TestCase, generators as gs};
    use heiko_crdt::{canonical, dot::DotContext};
    use heiko_ui_data::diff::{DiffKind, Hunk, HunkLine};
    use heiko_ui_plugin::RepoId;

    use super::*;
    use crate::{
        catalog::{Catalog, Project, Repo},
        class_a::ClassAState,
        class_b::ClassBMerkle,
        models::Effort,
        route::Route,
        test_support::{replica, run_id},
        update::HostUpdate,
        workspace::headless::HeadlessWorkspace,
    };

    fn sample_model() -> ModelChoice {
        ModelChoice::new("gpt-5.4", Effort::Medium)
    }

    fn dirty_mod(
        repo: &str,
        path: &str,
        added: usize,
        removed: usize,
    ) -> ProjectWorkspaceDirtyFile {
        ProjectWorkspaceDirtyFile {
            repo: repo.into(),
            path: path.into(),
            kind: ChangeKind::Modified,
            added,
            removed,
            diff: None,
        }
    }

    fn dirty_added(
        repo: &str,
        path: &str,
        added: usize,
    ) -> ProjectWorkspaceDirtyFile {
        ProjectWorkspaceDirtyFile {
            kind: ChangeKind::Added,
            ..dirty_mod(repo, path, added, 0)
        }
    }

    fn conflict(
        repo: &str,
        path: &str,
        resolution_state: ConflictResolutionState,
    ) -> ProjectWorkspaceConflict {
        ProjectWorkspaceConflict {
            repo: repo.into(),
            path: path.into(),
            colliding_runs: vec![run_id("run-a"), run_id("run-b")],
            resolution_state,
            diff: None,
        }
    }

    fn sample_diff(
        path: &str,
        kind: ChangeKind,
        added: usize,
        removed: usize,
    ) -> FileDiff {
        let mut lines = Vec::new();
        for idx in 0..removed {
            lines.push(HunkLine {
                kind: DiffKind::Removed,
                old: Some((idx + 1) as u32),
                new: None,
                text: format!("old-{idx}"),
            });
        }
        for idx in 0..added {
            lines.push(HunkLine {
                kind: DiffKind::Added,
                old: None,
                new: Some((idx + 1) as u32),
                text: format!("new-{idx}"),
            });
        }
        FileDiff {
            path: path.to_owned(),
            kind,
            hunks: vec![Hunk {
                header: format!("@@ -1,{removed} +1,{added} @@"),
                lines,
            }],
            added,
            removed,
            binary: false,
            old_mode: None,
            new_mode: None,
            truncated: false,
        }
    }

    fn base_snapshot(revision: u64) -> ProjectWorkspaceSnapshot {
        ProjectWorkspaceSnapshot {
            project: ProjectId("proj-alpha".into()),
            revision,
            repo_names: vec!["api".into(), "web".into()],
            runs: vec![
                ProjectWorkspaceRun {
                    run: run_id("run-a"),
                    title: "Auth middleware".into(),
                    status: WorkspaceRunStatus::InProgress,
                    running: false,
                    excluded: false,
                    touched_repos: vec!["api".into()],
                    conflicted: false,
                },
                ProjectWorkspaceRun {
                    run: run_id("run-b"),
                    title: "Profile cards".into(),
                    status: WorkspaceRunStatus::InReview,
                    running: false,
                    excluded: false,
                    touched_repos: vec!["web".into()],
                    conflicted: false,
                },
            ],
            combined_files: vec![
                ProjectWorkspaceCombinedFile {
                    repo: "api".into(),
                    path: "src/auth.rs".into(),
                    kind: ChangeKind::Modified,
                    added: 4,
                    removed: 1,
                    touched_by: vec![run_id("run-a")],
                },
                ProjectWorkspaceCombinedFile {
                    repo: "web".into(),
                    path: "src/card.tsx".into(),
                    kind: ChangeKind::Added,
                    added: 12,
                    removed: 0,
                    touched_by: vec![run_id("run-b")],
                },
            ],
            repo_revisions: [
                (
                    "api".to_owned(),
                    ("trunk-1".to_owned(), format!("m-api-{revision}")),
                ),
                (
                    "web".to_owned(),
                    ("trunk-1".to_owned(), format!("m-web-{revision}")),
                ),
            ]
            .into_iter()
            .collect(),
            ..ProjectWorkspaceSnapshot::default()
        }
    }

    #[test]
    fn sidebar_indicator_prioritizes_conflict_over_dirty_and_stays_quiet_when_clean()
     {
        let mut snap = base_snapshot(1);
        assert!(!snap.has_conflicts());
        assert!(!snap.is_dirty());
        assert_eq!(snap.sidebar_indicator(), None);

        snap.dirty_files.push(dirty_mod("api", "src/auth.rs", 2, 1));
        assert!(snap.is_dirty());
        assert_eq!(
            snap.sidebar_indicator(),
            Some(WorkspaceSidebarIndicator::Dirty)
        );

        snap.conflicts.push(conflict(
            "api",
            "src/auth.rs",
            ConflictResolutionState::Unresolved,
        ));
        assert!(snap.has_conflicts());
        assert_eq!(
            snap.sidebar_indicator(),
            Some(WorkspaceSidebarIndicator::Conflict)
        );
    }

    #[test]
    fn surface_and_primary_action_follow_adr_0078_priority_order() {
        let view = ProjectWorkspaceViewState::default();

        // 0-repo project -> EmptyNoRepos, no primary action.
        let mut empty = base_snapshot(1);
        empty.repo_names.clear();
        empty.runs.clear();
        empty.combined_files.clear();
        let vm = view.view_model(Some(&empty));
        assert_eq!(vm.surface, ProjectWorkspaceSurface::EmptyNoRepos);
        assert_eq!(vm.primary_action, None);

        // Clean 2-repo project -> CombinedDiff + OpenTerminal.
        let clean = base_snapshot(2);
        let vm = view.view_model(Some(&clean));
        assert_eq!(vm.surface, ProjectWorkspaceSurface::CombinedDiff);
        assert_eq!(
            vm.primary_action,
            Some(WorkspacePrimaryAction::OpenTerminal)
        );

        // Dirty -> YourChanges + MoveToRun.
        let mut dirty = clean.clone();
        dirty
            .dirty_files
            .push(dirty_mod("api", "src/auth.rs", 3, 0));
        let vm = view.view_model(Some(&dirty));
        assert_eq!(vm.surface, ProjectWorkspaceSurface::YourChanges);
        assert_eq!(vm.primary_action, Some(WorkspacePrimaryAction::MoveToRun));

        // Dirty + conflicted -> Conflicts wins + ResolveConflicts.
        let mut conflicted = dirty;
        conflicted.conflicts.push(conflict(
            "api",
            "src/auth.rs",
            ConflictResolutionState::Unresolved,
        ));
        let vm = view.view_model(Some(&conflicted));
        assert_eq!(vm.surface, ProjectWorkspaceSurface::Conflicts);
        assert_eq!(
            vm.primary_action,
            Some(WorkspacePrimaryAction::ResolveConflicts)
        );
    }

    #[test]
    fn optimistic_exclude_holds_across_stale_revisions_and_converges_on_advance()
     {
        let mut view = ProjectWorkspaceViewState::default();
        let snap5 = base_snapshot(5);
        view.on_snapshot(&snap5);
        assert_eq!(view.target_run, Some(run_id("run-a")));

        // Toggle run-a excluded at revision 5: target_run immediately falls back
        // to run-b!
        let events = view.reduce(
            Some(&snap5),
            ProjectWorkspaceIntent::ToggleExclude {
                run: run_id("run-a"),
            },
        );
        assert_eq!(
            events,
            vec![WorkspaceEvent::SetRunWorkspaceExcluded {
                project: ProjectId("proj-alpha".into()),
                run: run_id("run-a"),
                excluded: true,
            }]
        );
        assert_eq!(view.target_run, Some(run_id("run-b")));
        assert!(view.effective_excluded(&snap5, &run_id("run-a")));

        // Out-of-order stale snapshot at rev 4 (even if excluded happened to be
        // true at rev 3 and false at rev 4) must NOT drop the rev-5 toggle.
        let mut stale3 = base_snapshot(3);
        stale3.runs[0].excluded = true;
        view.on_snapshot(&stale3);
        let stale4 = base_snapshot(4);
        view.on_snapshot(&stale4);
        assert!(view.effective_excluded(&stale4, &run_id("run-a")));
        assert_eq!(view.target_run, Some(run_id("run-b")));

        // Advancing snapshot at rev 6 prunes the optimistic entry and converges
        // to backend truth (even if backend rejected or a peer re-included it).
        let snap6 = base_snapshot(6);
        view.on_snapshot(&snap6);
        assert!(view.optimistic_excluded.is_empty());
        assert!(!view.effective_excluded(&snap6, &run_id("run-a")));
    }

    #[test]
    fn dirty_only_actions_are_refused_when_clean_or_conflicted() {
        let mut view = ProjectWorkspaceViewState::default();
        let clean = base_snapshot(1);
        view.on_snapshot(&clean);

        assert!(
            view.reduce(Some(&clean), ProjectWorkspaceIntent::ClickMoveToRun)
                .is_empty()
        );
        assert!(
            view.reduce(
                Some(&clean),
                ProjectWorkspaceIntent::ClickStartNewRun {
                    model: sample_model(),
                    request: None,
                },
            )
            .is_empty()
        );
        assert!(
            view.reduce(Some(&clean), ProjectWorkspaceIntent::ClickDiscard)
                .is_empty()
        );

        let mut dirty = clean;
        dirty.revision = 2;
        dirty
            .dirty_files
            .push(dirty_mod("api", "src/auth.rs", 1, 0));
        view.on_snapshot(&dirty);
        let _ = view.reduce(
            Some(&dirty),
            ProjectWorkspaceIntent::EditCommitTitle(
                "fix(api): guard\nnewline".into(),
            ),
        );
        assert_eq!(view.commit_title, "fix(api): guardnewline");

        let move_ev =
            view.reduce(Some(&dirty), ProjectWorkspaceIntent::ClickMoveToRun);
        assert_eq!(
            move_ev,
            vec![WorkspaceEvent::MoveWorkspaceToRun {
                project: ProjectId("proj-alpha".into()),
                target_run: run_id("run-a"),
                title: "fix(api): guardnewline".into(),
                request: None,
            }]
        );
    }

    #[test]
    fn selected_file_loads_combined_diff_once_and_clears_when_filtered_out() {
        let mut view = ProjectWorkspaceViewState::default();
        let snap = base_snapshot(1);
        view.on_snapshot(&snap);

        let ev = view.reduce(
            Some(&snap),
            ProjectWorkspaceIntent::SelectFile(Some((
                "api".into(),
                "src/auth.rs".into(),
            ))),
        );
        assert_eq!(
            ev,
            vec![WorkspaceEvent::LoadProjectWorkspaceFileDiff {
                project: ProjectId("proj-alpha".into()),
                repo: "api".into(),
                path: "src/auth.rs".into(),
                diff_key: ("trunk-1".into(), "m-api-1".into()),
            }]
        );

        let diff = sample_diff("src/auth.rs", ChangeKind::Modified, 4, 1);
        view.on_file_diff(
            Some(&snap),
            "api".into(),
            "src/auth.rs".into(),
            ("trunk-1".into(), "m-api-1".into()),
            Some(diff.clone()),
            None,
        );
        let vm = view.view_model(Some(&snap));
        assert_eq!(vm.selected_diff, Some(diff));

        // Re-selecting an already loaded file does not re-fetch.
        let again = view.reduce(
            Some(&snap),
            ProjectWorkspaceIntent::SelectFile(Some((
                "api".into(),
                "src/auth.rs".into(),
            ))),
        );
        assert!(again.is_empty());

        // Filtering to "web" hides "api/src/auth.rs", clearing selected_file.
        let _ = view.reduce(
            Some(&snap),
            ProjectWorkspaceIntent::SetRepoFilter(Some("web".into())),
        );
        assert_eq!(view.selected_file, None);
    }

    #[test]
    fn orphaned_queued_route_and_dependency_block_never_survive_into_view_model()
     {
        let mut snap = base_snapshot(1);
        snap.dirty_files.push(dirty_mod("api", "src/auth.rs", 2, 0));
        snap.queued_route = Some(QueuedWorkspaceRoute {
            target_run: run_id("closed-run"),
            commit_title: "wip".into(),
            file_count: 1,
        });
        snap.dependency_block = Some(WorkspaceDependencyBlock {
            blocking_runs: vec![run_id("closed-run")],
            paths: vec!["src/auth.rs".into()],
            commit_title: "wip".into(),
        });

        let mut view = ProjectWorkspaceViewState::default();
        view.on_snapshot(&snap);
        let vm = view.view_model(Some(&snap));
        assert_eq!(vm.queued_route, None);
        assert_eq!(vm.dependency_block, None);
        assert!(
            view.reduce(Some(&snap), ProjectWorkspaceIntent::CancelQueuedRoute)
                .is_empty()
        );
    }

    #[test]
    fn headless_workspace_refreshes_on_workspace_route_and_prunes_removed_projects()
     {
        let mut ws = HeadlessWorkspace::new(replica(3));
        let mut catalog = Catalog {
            projects: vec![
                Project::new(
                    "proj-alpha",
                    "Alpha",
                    [RepoId("repo-api".to_owned())],
                ),
                Project::new(
                    "proj-beta",
                    "Beta",
                    [RepoId("repo-web".to_owned())],
                ),
            ],
            repos: vec![
                Repo {
                    id: RepoId("repo-api".into()),
                    project: ProjectId("proj-alpha".into()),
                    name: "api".into(),
                    ..Repo::default()
                },
                Repo {
                    id: RepoId("repo-web".into()),
                    project: ProjectId("proj-beta".into()),
                    name: "web".into(),
                    ..Repo::default()
                },
            ],
            ..Catalog::default()
        };
        ws.apply(&HostUpdate::Catalog(Box::new(catalog.clone())), 10);

        let nav_events = ws.navigate(Route::Workspace);
        assert_eq!(
            nav_events,
            vec![WorkspaceEvent::RefreshProjectWorkspace {
                project: ProjectId("proj-alpha".into()),
            }]
        );

        let snap = base_snapshot(1);
        ws.apply(&HostUpdate::ProjectWorkspace(Box::new(snap)), 20);
        assert!(
            ws.synced
                .project_workspaces
                .contains_key(&ProjectId("proj-alpha".into()))
        );
        assert!(
            ws.project_workspace_views
                .contains_key(&ProjectId("proj-alpha".into()))
        );

        // Removing proj-alpha from Catalog prunes both Synced and local view.
        catalog.projects.retain(|p| p.id != "proj-alpha");
        catalog.repos.retain(|r| r.project != "proj-alpha");
        ws.apply(&HostUpdate::Catalog(Box::new(catalog)), 30);
        assert!(
            !ws.synced
                .project_workspaces
                .contains_key(&ProjectId("proj-alpha".into()))
        );
        assert!(
            !ws.project_workspace_views
                .contains_key(&ProjectId("proj-alpha".into()))
        );
    }

    // -----------------------------------------------------------------------
    // ADR 0078 Layer 3: UI Reducer `#[hegel::state_machine]` Model
    // -----------------------------------------------------------------------

    struct WorkspaceReducerMachine {
        project: ProjectId,
        backend: ProjectWorkspaceSnapshot,
        history: Vec<ProjectWorkspaceSnapshot>,
        current_snapshot: Option<ProjectWorkspaceSnapshot>,
        view: ProjectWorkspaceViewState,
        toggles: BTreeMap<RunId, (u64, bool)>,
        desktop_ws: HeadlessWorkspace,
        phone_ws: HeadlessWorkspace,
        clock: u64,
        next_run_seq: u32,
    }

    impl WorkspaceReducerMachine {
        fn new() -> Self {
            let project = ProjectId("proj-alpha".into());
            let catalog = Catalog {
                projects: vec![Project::new(
                    project.clone(),
                    "Alpha",
                    [RepoId("r-api".into()), RepoId("r-web".into())],
                )],
                repos: vec![
                    Repo {
                        id: RepoId("r-api".into()),
                        project: project.clone(),
                        name: "api".into(),
                        ..Repo::default()
                    },
                    Repo {
                        id: RepoId("r-web".into()),
                        project: project.clone(),
                        name: "web".into(),
                        ..Repo::default()
                    },
                ],
                ..Catalog::default()
            };

            let mut desktop_ws = HeadlessWorkspace::new(replica(1));
            let mut phone_ws = HeadlessWorkspace::new(replica(2));
            let cat_up = HostUpdate::Catalog(Box::new(catalog));
            desktop_ws.apply(&cat_up, 1);
            let phone_cat = cat_up.for_phones().expect("catalog for phones");
            phone_ws.apply(&phone_cat, 1);

            let initial = base_snapshot(1);
            Self {
                project,
                backend: initial.clone(),
                history: vec![initial],
                current_snapshot: None,
                view: ProjectWorkspaceViewState::default(),
                toggles: BTreeMap::new(),
                desktop_ws,
                phone_ws,
                clock: 10,
                next_run_seq: 2,
            }
        }

        fn tick(&mut self) -> u64 {
            self.clock += 10;
            self.clock
        }

        fn candidate_runs(&self) -> Vec<RunId> {
            let mut runs: Vec<RunId> =
                self.backend.runs.iter().map(|r| r.run.clone()).collect();
            runs.push(run_id("run-closed-ghost"));
            runs.push(run_id("run-a"));
            runs
        }

        fn candidate_files(&self) -> Vec<(String, String)> {
            vec![
                ("api".into(), "src/auth.rs".into()),
                ("api".into(), "src/db.rs".into()),
                ("web".into(), "src/card.tsx".into()),
                ("ghost".into(), "missing.rs".into()),
            ]
        }

        fn rebuild_combined_files(&mut self) {
            if self.backend.repo_names.is_empty() {
                self.backend.conflicts.clear();
                self.backend.dirty_files.clear();
                self.backend.dirty_added = 0;
                self.backend.dirty_removed = 0;
                self.backend.user_commits_above_megamerge = 0;
                self.backend.combined_files.clear();
                self.backend.queued_route = None;
                self.backend.dependency_block = None;
                return;
            }
            let mut combined = Vec::new();
            let included: Vec<RunId> = self
                .backend
                .runs
                .iter()
                .filter(|r| !r.excluded && !r.touched_repos.is_empty())
                .map(|r| r.run.clone())
                .collect();
            if !included.is_empty() {
                let first_repo = self.backend.repo_names[0].clone();
                combined.push(ProjectWorkspaceCombinedFile {
                    repo: first_repo,
                    path: "src/auth.rs".into(),
                    kind: ChangeKind::Modified,
                    added: included.len() * 3,
                    removed: 1,
                    touched_by: included.clone(),
                });
                if self.backend.repo_names.len() > 1 {
                    combined.push(ProjectWorkspaceCombinedFile {
                        repo: self.backend.repo_names[1].clone(),
                        path: "src/card.tsx".into(),
                        kind: ChangeKind::Added,
                        added: 8,
                        removed: 0,
                        touched_by: vec![included[0].clone()],
                    });
                }
            }
            self.backend.combined_files = combined;
        }

        fn deliver_snapshot(&mut self, snap: ProjectWorkspaceSnapshot) {
            self.view.on_snapshot(&snap);
            self.current_snapshot = Some(snap.clone());

            let now = self.tick();
            let update = HostUpdate::ProjectWorkspace(Box::new(snap));
            self.desktop_ws.apply(&update, now);
            let phone_update = update
                .for_phones()
                .expect("ProjectWorkspace update crosses to phones");
            let wire =
                canonical::encode(&phone_update).expect("encode wire CBOR");
            let wire_str = String::from_utf8_lossy(&wire);
            assert!(
                !wire_str.contains("/home/") && !wire_str.contains("/tmp/"),
                "phone wire payload leaked a host path: {wire_str}"
            );
            let decoded: HostUpdate =
                canonical::decode(&wire).expect("decode wire CBOR");
            self.phone_ws.apply(&decoded, now);
            self.check(&[], None, None);
        }

        fn advance_and_deliver(&mut self) {
            self.backend.revision += 1;
            let rev = self.backend.revision;
            self.backend.repo_revisions.clear();
            for repo in &self.backend.repo_names {
                self.backend.repo_revisions.insert(
                    repo.clone(),
                    ("trunk-1".to_owned(), format!("m-{repo}-{rev}")),
                );
            }
            self.rebuild_combined_files();
            let snap = self.backend.clone();
            self.history.push(snap.clone());
            if self.history.len() > 12 {
                self.history.remove(0);
            }
            self.deliver_snapshot(snap);
        }

        fn apply_intent(&mut self, intent: ProjectWorkspaceIntent) {
            let pre_snap = self.current_snapshot.clone();
            let pre_view = self.view.clone();
            if let ProjectWorkspaceIntent::ToggleExclude { ref run } = intent
                && let Some(ref snap) = pre_snap
                && snap.runs.iter().any(|r| &r.run == run)
            {
                let next_ex = !pre_view.effective_excluded(snap, run);
                self.toggles.insert(run.clone(), (snap.revision, next_ex));
            }
            let events =
                self.view.reduce(self.current_snapshot.as_ref(), intent);
            self.check(&events, pre_snap.as_ref(), Some(&pre_view));
        }

        fn check(
            &self,
            emitted: &[WorkspaceEvent],
            pre_snap: Option<&ProjectWorkspaceSnapshot>,
            pre_view: Option<&ProjectWorkspaceViewState>,
        ) {
            // 1. No impossible events emitted.
            for event in emitted {
                match event {
                    WorkspaceEvent::MoveWorkspaceToRun {
                        target_run, ..
                    } => {
                        let snap =
                            pre_snap.expect("MoveWorkspaceToRun needs snap");
                        let pv = pre_view.expect("pre_view");
                        assert!(!snap.repo_names.is_empty());
                        assert!(snap.is_dirty());
                        assert!(!snap.has_conflicts());
                        assert!(pv.effective_queued_route(snap).is_none());
                        assert!(
                            pv.pending_move.is_none()
                                && pv.pending_extract.is_none(),
                            "MoveWorkspaceToRun emitted while another routing op was pending"
                        );
                        assert!(
                            snap.runs.iter().any(|r| &r.run == target_run)
                                && !pv.effective_excluded(snap, target_run),
                            "MoveWorkspaceToRun targeted missing/excluded run"
                        );
                    }
                    WorkspaceEvent::StartRunFromWorkspace { .. } => {
                        let snap =
                            pre_snap.expect("StartRunFromWorkspace needs snap");
                        let pv = pre_view.expect("pre_view");
                        assert!(!snap.repo_names.is_empty());
                        assert!(snap.is_dirty());
                        assert!(!snap.has_conflicts());
                        assert!(pv.effective_queued_route(snap).is_none());
                        assert!(
                            pv.pending_move.is_none()
                                && pv.pending_extract.is_none(),
                            "StartRunFromWorkspace emitted while another routing op was pending"
                        );
                    }
                    WorkspaceEvent::DiscardWorkspaceEdits {
                        expected, ..
                    } => {
                        let snap =
                            pre_snap.expect("DiscardWorkspaceEdits needs snap");
                        let pv = pre_view.expect("pre_view");
                        assert_eq!(
                            pv.confirming_discard.as_ref(),
                            Some(&snap.discard_scope()),
                            "DiscardWorkspaceEdits emitted without matching confirming_discard scope"
                        );
                        assert_eq!(
                            expected.as_ref(),
                            Some(&snap.discard_scope()),
                            "DiscardWorkspaceEdits must carry exact reviewed scope"
                        );
                        assert!(
                            self.view.confirming_discard.is_none(),
                            "confirming_discard must clear on dispatch"
                        );
                        assert!(!snap.repo_names.is_empty());
                        assert!(snap.is_dirty());
                        assert!(!snap.has_conflicts());
                        assert!(pv.effective_queued_route(snap).is_none());
                    }
                    WorkspaceEvent::OpenProjectTerminal { .. } => {
                        assert!(
                            !self.view.terminal_picker_open,
                            "terminal_picker_open must clear on OpenProjectTerminal dispatch"
                        );
                    }
                    WorkspaceEvent::ForkRunFromWorkspaceDependency {
                        parent_run,
                        ..
                    } => {
                        let snap = pre_snap.expect("ForkDependency needs snap");
                        let pv = pre_view.expect("pre_view");
                        assert!(snap.is_dirty() && !snap.has_conflicts());
                        let block = pv
                            .effective_dependency_block(snap)
                            .expect("active dependency block");
                        assert!(block.blocking_runs.contains(parent_run));
                    }
                    WorkspaceEvent::CancelQueuedWorkspaceRoute { .. } => {
                        let snap =
                            pre_snap.expect("CancelQueuedRoute needs snap");
                        let pv = pre_view.expect("pre_view");
                        assert!(pv.effective_queued_route(snap).is_some());
                    }
                    WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
                        ..
                    } => {
                        let snap =
                            pre_snap.expect("ResolveWithAgent needs snap");
                        assert!(
                            snap.has_conflicts() && !snap.resolving_with_agent
                        );
                    }
                    WorkspaceEvent::ApplyManualWorkspaceResolution {
                        repo,
                        path,
                        choice,
                        ..
                    } => {
                        let snap =
                            pre_snap.expect("ApplyManualResolution needs snap");
                        let conflict = snap
                            .conflicts
                            .iter()
                            .find(|c| &c.repo == repo && &c.path == path)
                            .expect(
                                "ApplyManualResolution targets real conflict",
                            );
                        match choice {
                            ManualConflictChoice::WorkingCopy => assert_eq!(
                                conflict.resolution_state,
                                ConflictResolutionState::ReadyToApply
                            ),
                            ManualConflictChoice::KeepPresent
                            | ManualConflictChoice::Delete => assert_eq!(
                                conflict.resolution_state,
                                ConflictResolutionState::MarkerlessNeedsChoice
                            ),
                        }
                    }
                    WorkspaceEvent::LoadProjectWorkspaceFileDiff {
                        repo,
                        path,
                        diff_key,
                        ..
                    } => {
                        let snap = pre_snap.expect("LoadFileDiff needs snap");
                        assert_eq!(
                            surface_of(Some(snap)),
                            ProjectWorkspaceSurface::CombinedDiff
                        );
                        assert_eq!(diff_key, &snap.diff_key_for(repo));
                        assert!(
                            snap.combined_files
                                .iter()
                                .any(|f| &f.repo == repo && &f.path == path)
                        );
                    }
                    _ => {}
                }
            }

            // 2. No impossible states in view_state or view_model().
            let vm = self.view.view_model(self.current_snapshot.as_ref());
            assert!(
                !self.view.commit_title.contains(['\n', '\r']),
                "commit_title must stay single-line"
            );
            assert_eq!(self.view.target_run, vm.target_run);
            assert_eq!(self.view.selected_file, vm.selected_file);
            assert_eq!(self.view.repo_filter, vm.repo_filter);
            assert_eq!(self.view.run_filter, vm.run_filter);
            assert_eq!(
                self.view.confirming_discard.is_some(),
                vm.confirming_discard
            );
            assert_eq!(self.view.terminal_picker_open, vm.terminal_picker_open);

            match &self.current_snapshot {
                None => {
                    assert_eq!(vm.target_run, None);
                    assert_eq!(vm.selected_file, None);
                    assert_eq!(vm.queued_route, None);
                    assert_eq!(vm.dependency_block, None);
                    assert_eq!(vm.sidebar_indicator, None);
                    assert!(!vm.confirming_discard);
                    assert!(!vm.terminal_picker_open);
                }
                Some(snap) => {
                    if snap.repo_names.is_empty()
                        || !snap.is_dirty()
                        || snap.has_conflicts()
                        || vm.queued_route.is_some()
                    {
                        assert!(
                            !vm.confirming_discard,
                            "confirming_discard must auto-clear on clean/conflict/queued/empty"
                        );
                    }
                    if snap.repo_names.len() <= 1 {
                        assert!(
                            !vm.terminal_picker_open,
                            "terminal_picker_open must auto-clear when <=1 repo"
                        );
                    }
                    // Sidebar indicator priority: Conflict > Dirty > None.
                    let expected_ind = if snap.has_conflicts() {
                        Some(WorkspaceSidebarIndicator::Conflict)
                    } else if snap.is_dirty() {
                        Some(WorkspaceSidebarIndicator::Dirty)
                    } else {
                        None
                    };
                    assert_eq!(vm.sidebar_indicator, expected_ind);

                    // target_run is never closed/missing or effectively excluded.
                    let included: Vec<&ProjectWorkspaceRun> = snap
                        .runs
                        .iter()
                        .filter(|r| !self.view.effective_excluded(snap, &r.run))
                        .collect();
                    assert_eq!(vm.included_run_count, included.len());
                    match &vm.target_run {
                        Some(tr) => {
                            assert!(
                                included.iter().any(|r| &r.run == tr),
                                "target_run {tr:?} is missing or excluded"
                            );
                        }
                        None => {
                            assert!(
                                included.is_empty(),
                                "target_run was None while included runs exist"
                            );
                        }
                    }

                    // No orphaned queued_route.
                    if let Some(qr) = &vm.queued_route {
                        assert!(
                            included.iter().any(|r| r.run == qr.target_run),
                            "orphaned queued_route survived: {qr:?}"
                        );
                    }

                    // No orphaned dependency_block.
                    if let Some(db) = &vm.dependency_block {
                        assert!(snap.is_dirty() && !snap.has_conflicts());
                        assert!(!db.blocking_runs.is_empty());
                        for br in &db.blocking_runs {
                            assert!(included.iter().any(|r| &r.run == br));
                        }
                    }

                    // No stale selected_file across surface transitions.
                    if let Some((repo, path)) = &vm.selected_file {
                        match vm.surface {
                            ProjectWorkspaceSurface::EmptyNoRepos => {
                                panic!("selected_file on EmptyNoRepos")
                            }
                            ProjectWorkspaceSurface::Conflicts => {
                                assert!(vm.conflicts.iter().any(|c| &c.repo
                                    == repo
                                    && &c.path == path));
                            }
                            ProjectWorkspaceSurface::YourChanges => {
                                assert!(vm.dirty_files.iter().any(|f| &f.repo
                                    == repo
                                    && &f.path == path));
                            }
                            ProjectWorkspaceSurface::CombinedDiff => {
                                assert!(vm.visible_combined_files.iter().any(
                                    |f| { &f.repo == repo && &f.path == path }
                                ));
                            }
                        }
                    }

                    // 3. Optimistic convergence: whenever snapshot.revision >
                    // toggle_revision, displayed excluded equals snapshot truth.
                    for row in &vm.runs {
                        let snap_run = snap
                            .runs
                            .iter()
                            .find(|r| r.run == row.run)
                            .expect("row in snapshot");
                        if let Some((toggle_rev, desired)) =
                            self.toggles.get(&row.run)
                        {
                            if snap.revision > *toggle_rev {
                                assert!(
                                    !self
                                        .view
                                        .optimistic_excluded
                                        .contains_key(&row.run)
                                );
                                assert_eq!(
                                    row.effective_excluded, snap_run.excluded,
                                    "failed optimistic convergence at rev {}",
                                    snap.revision
                                );
                                assert!(!row.optimistic_pending);
                            } else if snap.revision < *toggle_rev
                                && self
                                    .view
                                    .optimistic_excluded
                                    .contains_key(&row.run)
                            {
                                assert_eq!(
                                    row.effective_excluded, *desired,
                                    "stale snapshot flickered optimistic toggle"
                                );
                            }
                        }
                    }
                }
            }

            // 4. Wire determinism: full JSON + canonical CBOR round-trip of
            // both ProjectWorkspaceViewState and ProjectWorkspaceSnapshot
            // yields identical state and identical view_model() output.
            let view_json =
                serde_json::to_string(&self.view).expect("view to JSON");
            let view_from_json: ProjectWorkspaceViewState =
                serde_json::from_str(&view_json).expect("view from JSON");
            assert_eq!(view_from_json, self.view);

            let view_cbor =
                canonical::encode(&self.view).expect("view to canonical CBOR");
            let view_from_cbor: ProjectWorkspaceViewState =
                canonical::decode(&view_cbor).expect("view from CBOR");
            assert_eq!(view_from_cbor, self.view);

            if let Some(snap) = &self.current_snapshot {
                let snap_json =
                    serde_json::to_string(snap).expect("snap to JSON");
                let snap_from_json: ProjectWorkspaceSnapshot =
                    serde_json::from_str(&snap_json).expect("snap from JSON");
                assert_eq!(&snap_from_json, snap);

                let snap_cbor =
                    canonical::encode(snap).expect("snap to canonical CBOR");
                let snap_from_cbor: ProjectWorkspaceSnapshot =
                    canonical::decode(&snap_cbor).expect("snap from CBOR");
                assert_eq!(&snap_from_cbor, snap);

                assert_eq!(
                    view_from_json.view_model(Some(&snap_from_json)),
                    vm
                );
                assert_eq!(
                    view_from_cbor.view_model(Some(&snap_from_cbor)),
                    vm
                );
            } else {
                assert_eq!(view_from_json.view_model(None), vm);
                assert_eq!(view_from_cbor.view_model(None), vm);
            }

            // Desktop and phone Synced + ClassBMerkle stay bit-for-bit aligned.
            assert_eq!(
                self.desktop_ws.synced.project_workspaces,
                self.phone_ws.synced.project_workspaces
            );
            let merkle = ClassBMerkle::from_synced(
                &self.desktop_ws.synced,
                &BTreeMap::new(),
            );
            let restored = merkle
                .to_synced(ClassAState::new())
                .expect("ClassBMerkle::to_synced");
            assert_eq!(
                restored.project_workspaces,
                self.desktop_ws.synced.project_workspaces
            );
            let phone_merkle = ClassBMerkle::from_synced(
                &self.phone_ws.synced,
                &BTreeMap::new(),
            );
            assert_eq!(
                merkle
                    .root_digest(&ClassAState::new(), &DotContext::new())
                    .root_hash(),
                phone_merkle
                    .root_digest(&ClassAState::new(), &DotContext::new())
                    .root_hash(),
            );
        }
    }

    #[hegel::state_machine]
    impl WorkspaceReducerMachine {
        #[rule(weight = 3)]
        fn intent_toggle_exclude(&mut self, tc: TestCase) {
            let run = tc
                .draw(gs::sampled_from(self.candidate_runs()).print_as_debug());
            if tc.draw(gs::booleans())
                && let Some(entry) =
                    self.backend.runs.iter_mut().find(|r| r.run == run)
            {
                // Sometimes backend eventually reflects the toggle; sometimes it
                // disagrees so optimistic convergence on revision advance is
                // exercised in both directions.
                entry.excluded = !entry.excluded;
            }
            self.apply_intent(ProjectWorkspaceIntent::ToggleExclude { run });
        }

        #[rule(weight = 3)]
        fn intent_select_file(&mut self, tc: TestCase) {
            let pick = if tc.draw(gs::booleans()) {
                Some(tc.draw(gs::sampled_from(self.candidate_files())))
            } else {
                None
            };
            self.apply_intent(ProjectWorkspaceIntent::SelectFile(pick));
        }

        #[rule(weight = 2)]
        fn intent_set_filters(&mut self, tc: TestCase) {
            if tc.draw(gs::booleans()) {
                let repo = tc.draw(gs::sampled_from(vec![
                    None,
                    Some("api".to_owned()),
                    Some("web".to_owned()),
                    Some("ghost".to_owned()),
                ]));
                self.apply_intent(ProjectWorkspaceIntent::SetRepoFilter(repo));
            } else {
                let mut opts: Vec<Option<RunId>> = vec![None];
                opts.extend(self.candidate_runs().into_iter().map(Some));
                let run = tc.draw(gs::sampled_from(opts).print_as_debug());
                self.apply_intent(ProjectWorkspaceIntent::SetRunFilter(run));
            }
        }

        #[rule(weight = 2)]
        fn intent_edit_title_and_pick_target(&mut self, tc: TestCase) {
            if tc.draw(gs::booleans()) {
                let title = tc.draw(gs::sampled_from(vec![
                    "".to_owned(),
                    "fix(api): handle token expiry".to_owned(),
                    "feat: line1\nline2\r\n".to_owned(),
                    "   spaced title   ".to_owned(),
                ]));
                self.apply_intent(ProjectWorkspaceIntent::EditCommitTitle(
                    title,
                ));
            } else {
                let run = tc.draw(
                    gs::sampled_from(self.candidate_runs()).print_as_debug(),
                );
                self.apply_intent(ProjectWorkspaceIntent::PickTargetRun(run));
            }
        }

        #[rule(weight = 3)]
        fn intent_dirty_routing_actions(&mut self, tc: TestCase) {
            match tc.draw(gs::integers::<u8>().max_value(4)) {
                0 => self.apply_intent(ProjectWorkspaceIntent::ClickMoveToRun),
                1 => {
                    let req = format!("req-{}", self.clock);
                    self.apply_intent(
                        ProjectWorkspaceIntent::ClickStartNewRun {
                            model: sample_model(),
                            request: Some(req),
                        },
                    );
                }
                2 => self.apply_intent(ProjectWorkspaceIntent::ClickDiscard),
                3 => self.apply_intent(ProjectWorkspaceIntent::ConfirmDiscard),
                _ => self.apply_intent(ProjectWorkspaceIntent::CancelDiscard),
            }
        }

        #[rule(weight = 2)]
        fn intent_dependency_and_queue_actions(&mut self, tc: TestCase) {
            let run = tc
                .draw(gs::sampled_from(self.candidate_runs()).print_as_debug());
            match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 => self.apply_intent(
                    ProjectWorkspaceIntent::ChooseDependencyFork {
                        parent_run: run,
                        model: sample_model(),
                    },
                ),
                1 => self.apply_intent(
                    ProjectWorkspaceIntent::ChooseDependencyMove {
                        target_run: run,
                    },
                ),
                2 => {
                    self.apply_intent(ProjectWorkspaceIntent::DismissDependency)
                }
                _ => {
                    self.apply_intent(ProjectWorkspaceIntent::CancelQueuedRoute)
                }
            }
        }

        #[rule(weight = 2)]
        fn intent_sync_conflict_and_desktop_actions(&mut self, tc: TestCase) {
            match tc.draw(gs::integers::<u8>().max_value(8)) {
                0 => self
                    .apply_intent(ProjectWorkspaceIntent::ClickUpdateFromMain),
                1 => {
                    let run = tc.draw(
                        gs::sampled_from(self.candidate_runs())
                            .print_as_debug(),
                    );
                    self.apply_intent(
                        ProjectWorkspaceIntent::ClickRebaseConflictedRun {
                            run,
                        },
                    );
                }
                2 => self.apply_intent(
                    ProjectWorkspaceIntent::ClickResolveWithAgent {
                        model: sample_model(),
                    },
                ),
                3 => {
                    let (repo, path) =
                        tc.draw(gs::sampled_from(self.candidate_files()));
                    let choice =
                        match tc.draw(gs::integers::<u8>().max_value(2)) {
                            0 => ManualConflictChoice::WorkingCopy,
                            1 => ManualConflictChoice::KeepPresent,
                            _ => ManualConflictChoice::Delete,
                        };
                    self.apply_intent(
                        ProjectWorkspaceIntent::ApplyManualResolution {
                            repo,
                            path,
                            choice,
                        },
                    );
                }
                4 => self.apply_intent(ProjectWorkspaceIntent::RetryRefresh),
                5 => self
                    .apply_intent(ProjectWorkspaceIntent::ToggleTerminalPicker),
                6 => self
                    .apply_intent(ProjectWorkspaceIntent::CloseTerminalPicker),
                7 => {
                    let repo = tc.draw(gs::sampled_from(vec![
                        None,
                        Some("api".to_owned()),
                        Some("web".to_owned()),
                        Some("ghost".to_owned()),
                    ]));
                    self.apply_intent(
                        ProjectWorkspaceIntent::ClickOpenTerminal { repo },
                    );
                }
                _ => {
                    let file = if tc.draw(gs::booleans()) {
                        Some(tc.draw(gs::sampled_from(self.candidate_files())))
                    } else {
                        None
                    };
                    self.apply_intent(
                        ProjectWorkspaceIntent::ClickOpenInEditor { file },
                    );
                }
            }
        }

        #[rule(weight = 2)]
        fn backend_run_added_or_closed(&mut self, tc: TestCase) {
            if self.backend.runs.is_empty() || tc.draw(gs::booleans()) {
                self.next_run_seq += 1;
                let id = run_id(&format!("run-{}", self.next_run_seq));
                let status = if tc.draw(gs::booleans()) {
                    WorkspaceRunStatus::InProgress
                } else {
                    WorkspaceRunStatus::InReview
                };
                self.backend.runs.push(ProjectWorkspaceRun {
                    run: id,
                    title: format!("Task {}", self.next_run_seq),
                    status,
                    running: tc.draw(gs::booleans()),
                    excluded: tc.draw(gs::booleans()),
                    touched_repos: self.backend.repo_names.clone(),
                    conflicted: false,
                });
            } else {
                let idx = tc.draw(
                    gs::integers::<usize>()
                        .max_value(self.backend.runs.len() - 1),
                );
                let removed = self.backend.runs.remove(idx);
                // Intentionally leave queued_route untouched half the time to
                // verify orphaned queued_route protection across transitions!
                if tc.draw(gs::booleans())
                    && self
                        .backend
                        .queued_route
                        .as_ref()
                        .is_some_and(|qr| qr.target_run == removed.run)
                {
                    self.backend.queued_route = None;
                }
            }
            self.advance_and_deliver();
        }

        #[rule(weight = 3)]
        fn backend_conflict_or_dirty_changed(&mut self, tc: TestCase) {
            if tc.draw(gs::booleans()) {
                // ConflictDetected or cleared.
                if self.backend.conflicts.is_empty()
                    && !self.backend.repo_names.is_empty()
                {
                    let repo = self.backend.repo_names[0].clone();
                    let colliding: Vec<RunId> = self
                        .backend
                        .runs
                        .iter()
                        .filter(|r| !r.excluded)
                        .take(2)
                        .map(|r| r.run.clone())
                        .collect();
                    let resolution_state =
                        match tc.draw(gs::integers::<u8>().max_value(2)) {
                            0 => ConflictResolutionState::Unresolved,
                            1 => ConflictResolutionState::ReadyToApply,
                            _ => ConflictResolutionState::MarkerlessNeedsChoice,
                        };
                    self.backend.conflicts.push(ProjectWorkspaceConflict {
                        repo,
                        path: "src/auth.rs".into(),
                        colliding_runs: colliding,
                        resolution_state,
                        diff: Some(sample_diff(
                            "src/auth.rs",
                            ChangeKind::Modified,
                            2,
                            2,
                        )),
                    });
                    self.backend.resolving_with_agent = tc.draw(gs::booleans());
                } else {
                    self.backend.conflicts.clear();
                    self.backend.resolving_with_agent = false;
                }
            } else {
                // DirtyChanged.
                if self.backend.dirty_files.is_empty()
                    && !self.backend.repo_names.is_empty()
                {
                    let repo = self.backend.repo_names[0].clone();
                    self.backend.dirty_files =
                        vec![ProjectWorkspaceDirtyFile {
                            repo,
                            path: "src/db.rs".into(),
                            kind: ChangeKind::Modified,
                            added: 5,
                            removed: 1,
                            diff: Some(sample_diff(
                                "src/db.rs",
                                ChangeKind::Modified,
                                5,
                                1,
                            )),
                        }];
                    self.backend.dirty_added = 5;
                    self.backend.dirty_removed = 1;
                    self.backend.user_commits_above_megamerge =
                        tc.draw(gs::integers::<usize>().max_value(2));
                } else {
                    self.backend.dirty_files.clear();
                    self.backend.dirty_added = 0;
                    self.backend.dirty_removed = 0;
                    self.backend.user_commits_above_megamerge = 0;
                    self.backend.dependency_block = None;
                }
            }
            self.advance_and_deliver();
        }

        #[rule(weight = 2)]
        fn backend_queue_dependency_and_origin_transitions(
            &mut self,
            tc: TestCase,
        ) {
            match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 => {
                    // QueuedRouteSet.
                    if let Some(target) =
                        self.backend.runs.iter().find(|r| !r.excluded)
                    {
                        self.backend.queued_route =
                            Some(QueuedWorkspaceRoute {
                                target_run: target.run.clone(),
                                commit_title: "fix: queued patch".into(),
                                file_count: 1,
                            });
                    }
                }
                1 => {
                    // QueuedRouteApplied: route clears and workspace becomes clean.
                    self.backend.queued_route = None;
                    self.backend.dirty_files.clear();
                    self.backend.dirty_added = 0;
                    self.backend.dirty_removed = 0;
                    self.backend.user_commits_above_megamerge = 0;
                    self.backend.last_notice = None;
                }
                2 => {
                    // QueuedRouteReturned: collision mid-turn returns edits to
                    // Your changes intact with notice.
                    self.backend.queued_route = None;
                    if !self.backend.repo_names.is_empty()
                        && self.backend.dirty_files.is_empty()
                    {
                        self.backend.dirty_files.push(dirty_mod(
                            &self.backend.repo_names[0],
                            "src/db.rs",
                            3,
                            1,
                        ));
                        self.backend.dirty_added = 3;
                        self.backend.dirty_removed = 1;
                    }
                    self.backend.last_notice = Some(
                        "Target run modified overlapping lines; your changes remain in Workspace."
                            .into(),
                    );
                }
                _ => {
                    // DependencyBlocked + origin sync status.
                    let included: Vec<RunId> = self
                        .backend
                        .runs
                        .iter()
                        .filter(|r| !r.excluded)
                        .take(2)
                        .map(|r| r.run.clone())
                        .collect();
                    self.backend.dependency_block = (!included.is_empty())
                        .then(|| WorkspaceDependencyBlock {
                            blocking_runs: included.clone(),
                            paths: vec!["src/auth.rs".into()],
                            commit_title: "feat: follow-up".into(),
                        });
                    let behind = tc.draw(gs::integers::<usize>().max_value(4));
                    let fetch_errors = if tc.draw(gs::booleans()) {
                        vec![("api".into(), "offline".into())]
                    } else {
                        Vec::new()
                    };
                    self.backend.origin_sync = WorkspaceOriginSync {
                        up_to_date: behind == 0
                            && included.is_empty()
                            && fetch_errors.is_empty(),
                        behind_commits: behind,
                        un_rebased_runs: included.clone(),
                        main_conflicted_runs: included
                            .first()
                            .map(|r| {
                                vec![(r.clone(), vec!["src/auth.rs".into()])]
                            })
                            .unwrap_or_default(),
                        fetch_errors,
                    };
                    if tc.draw(gs::booleans()) {
                        self.backend.omitted_large_files =
                            vec![ProjectWorkspaceOmittedFile {
                                repo: "api".into(),
                                path: "assets/big.bin".into(),
                                size: 2_000_000,
                                max_size: 1_048_576,
                            }];
                    } else {
                        self.backend.omitted_large_files.clear();
                    }
                    if tc.draw(gs::booleans()) {
                        self.backend.repo_errors =
                            vec![("web".into(), "checkout missing".into())];
                    } else {
                        self.backend.repo_errors.clear();
                    }
                }
            }
            self.advance_and_deliver();
        }

        #[rule(weight = 2)]
        fn backend_repo_topology_or_stale_delivery(&mut self, tc: TestCase) {
            if tc.draw(gs::booleans()) && !self.history.is_empty() {
                // Out-of-order / stale-revision snapshot delivery!
                let idx = tc.draw(
                    gs::integers::<usize>().max_value(self.history.len() - 1),
                );
                let stale = self.history[idx].clone();
                self.deliver_snapshot(stale);
            } else {
                self.backend.repo_names =
                    match tc.draw(gs::integers::<u8>().max_value(2)) {
                        0 => Vec::new(),
                        1 => vec!["api".into()],
                        _ => vec!["api".into(), "web".into()],
                    };
                self.advance_and_deliver();
            }
        }

        #[rule(weight = 2)]
        fn backend_file_diff_response(&mut self, tc: TestCase) {
            let (repo, path) =
                tc.draw(gs::sampled_from(self.candidate_files()));
            let diff_key = if tc.draw(gs::booleans()) {
                self.current_snapshot
                    .as_ref()
                    .map(|s| s.diff_key_for(&repo))
                    .unwrap_or_default()
            } else {
                ("trunk-stale".into(), "m-stale".into())
            };
            let diff = if tc.draw(gs::booleans()) {
                let matching = self
                    .current_snapshot
                    .as_ref()
                    .and_then(|s| {
                        s.combined_files
                            .iter()
                            .find(|f| f.repo == repo && f.path == path)
                    })
                    .map(|f| (f.kind, f.added, f.removed))
                    .unwrap_or((ChangeKind::Modified, 2, 1));
                Some(sample_diff(&path, matching.0, matching.1, matching.2))
            } else {
                None
            };
            let error: Option<String> =
                if diff.is_none() && tc.draw(gs::booleans()) {
                    Some("transient diff error".into())
                } else {
                    None
                };
            self.view.on_file_diff(
                self.current_snapshot.as_ref(),
                repo.clone(),
                path.clone(),
                diff_key.clone(),
                diff.clone(),
                error.clone(),
            );
            let now = self.tick();
            let update = HostUpdate::ProjectWorkspaceFileDiff {
                project: self.project.clone(),
                repo,
                path,
                diff_key,
                diff,
                error,
            };
            self.desktop_ws.apply(&update, now);
            let phone_up = update
                .for_phones()
                .expect("ProjectWorkspaceFileDiff crosses to phones");
            self.phone_ws.apply(&phone_up, now);
            self.check(&[], None, None);
        }

        #[rule(weight = 2)]
        fn intent_retry_diff_or_clear_filters(&mut self, tc: TestCase) {
            if tc.draw(gs::booleans()) {
                let (repo, path) =
                    tc.draw(gs::sampled_from(self.candidate_files()));
                self.apply_intent(ProjectWorkspaceIntent::RetryFileDiff {
                    repo,
                    path,
                });
            } else {
                self.apply_intent(ProjectWorkspaceIntent::ClearFilters);
            }
        }

        #[rule(weight = 2)]
        fn deliver_host_move_or_extract_failure(&mut self, tc: TestCase) {
            let now = self.tick();
            if tc.draw(gs::booleans()) {
                check_move_rejection_schedule(tc, &self.project);
                self.view.on_move_failed(None, "busy".into());
                self.check(&[], None, None);
                return;
            }
            let Some(request) = self
                .view
                .pending_extract
                .as_ref()
                .and_then(|p| p.request.clone())
            else {
                return;
            };
            self.view.on_extract_failed(Some(&request), "busy".into());
            let update = HostUpdate::ProjectWorkspaceRejected {
                project: self.project.clone(),
                operation: WorkspaceOperation::Extract,
                request,
                error: "busy".into(),
            };
            self.desktop_ws.apply(&update, now);
            let phone_up =
                update.for_phones().expect("rejection crosses to phones");
            self.phone_ws.apply(&phone_up, now);
            self.check(&[], None, None);
        }
    }

    fn check_move_rejection_schedule(tc: TestCase, project: &ProjectId) {
        let mut ws = HeadlessWorkspace::new(replica(3));
        let mut dirty = base_snapshot(1);
        assert_eq!(&dirty.project, project);
        dirty
            .dirty_files
            .push(dirty_mod("api", "src/auth.rs", 2, 0));
        let cross_phone = tc.draw(gs::booleans());
        let apply = |ws: &mut HeadlessWorkspace, update: HostUpdate| {
            let update = if cross_phone {
                let bytes =
                    canonical::encode(&update.for_phones().unwrap()).unwrap();
                canonical::decode(&bytes).unwrap()
            } else {
                update
            };
            ws.apply(&update, 1);
        };
        apply(&mut ws, HostUpdate::ProjectWorkspace(Box::new(dirty)));
        let summary = "Keep the typed summary";
        ws.project_workspace_intent(
            project.clone(),
            ProjectWorkspaceIntent::EditCommitTitle(summary.into()),
        );
        let submit = |ws: &mut HeadlessWorkspace| {
            ws.project_workspace_intent(
                project.clone(),
                ProjectWorkspaceIntent::ClickMoveToRun,
            )
        };
        let submitted = |events: Vec<WorkspaceEvent>| match events.as_slice() {
            [
                WorkspaceEvent::MoveWorkspaceToRun {
                    project: actual_project,
                    target_run,
                    title,
                    request: Some(id),
                },
            ] => {
                assert_eq!(actual_project, project);
                assert_eq!(target_run, &run_id("run-a"));
                assert_eq!(title, summary);
                assert!(!id.is_empty());
                id.clone()
            }
            _ => panic!("expected one identified Move, got {events:?}"),
        };
        let request = submitted(submit(&mut ws));
        let reject = |project, operation, request| {
            HostUpdate::ProjectWorkspaceRejected {
                project,
                operation,
                request,
                error: "busy".into(),
            }
        };
        let mut unrelated = [
            HostUpdate::Alert {
                title: "Notification".into(),
                message: "busy".into(),
            },
            reject(
                ProjectId("other".into()),
                WorkspaceOperation::Move,
                request.clone(),
            ),
            reject(
                project.clone(),
                WorkspaceOperation::Extract,
                request.clone(),
            ),
            reject(
                project.clone(),
                WorkspaceOperation::Move,
                format!("old-{request}"),
            ),
        ];
        for last in (1..unrelated.len()).rev() {
            let index = tc.draw(gs::integers::<usize>().max_value(last));
            unrelated.swap(index, last);
        }
        let pending = |ws: &HeadlessWorkspace| {
            assert!(matches!(
                ws.project_workspace_view_model(project).move_feedback,
                Some(WorkspaceMoveFeedback::Pending { .. })
            ));
        };
        for update in unrelated {
            apply(&mut ws, update);
            pending(&ws);
            assert!(submit(&mut ws).is_empty());
        }
        let reply =
            reject(project.clone(), WorkspaceOperation::Move, request.clone());
        apply(&mut ws, reply.clone());
        let failed = ws.project_workspace_view_model(project);
        assert!(matches!(
            failed.move_feedback,
            Some(WorkspaceMoveFeedback::Failed { .. })
        ));
        assert_eq!(failed.commit_title, summary);
        assert_ne!(submitted(submit(&mut ws)), request);
        apply(&mut ws, reply);
        pending(&ws);
        assert!(submit(&mut ws).is_empty());
    }

    #[test]
    fn manual_conflict_resolution_intent_respects_resolution_state() {
        let mut view = ProjectWorkspaceViewState::default();
        let mut snap = base_snapshot(1);
        snap.conflicts = vec![
            conflict(
                "api",
                "unresolved.rs",
                ConflictResolutionState::Unresolved,
            ),
            conflict("api", "ready.rs", ConflictResolutionState::ReadyToApply),
            conflict(
                "api",
                "deleted.bin",
                ConflictResolutionState::MarkerlessNeedsChoice,
            ),
        ];
        view.on_snapshot(&snap);

        assert!(
            view.reduce(
                Some(&snap),
                ProjectWorkspaceIntent::ApplyManualResolution {
                    repo: "api".into(),
                    path: "unresolved.rs".into(),
                    choice: ManualConflictChoice::WorkingCopy,
                },
            )
            .is_empty()
        );
        assert_eq!(
            view.reduce(
                Some(&snap),
                ProjectWorkspaceIntent::ApplyManualResolution {
                    repo: "api".into(),
                    path: "ready.rs".into(),
                    choice: ManualConflictChoice::WorkingCopy,
                },
            ),
            vec![WorkspaceEvent::ApplyManualWorkspaceResolution {
                project: ProjectId("proj-alpha".into()),
                repo: "api".into(),
                path: "ready.rs".into(),
                choice: ManualConflictChoice::WorkingCopy,
            }]
        );
        assert_eq!(
            view.reduce(
                Some(&snap),
                ProjectWorkspaceIntent::ApplyManualResolution {
                    repo: "api".into(),
                    path: "deleted.bin".into(),
                    choice: ManualConflictChoice::Delete,
                },
            ),
            vec![WorkspaceEvent::ApplyManualWorkspaceResolution {
                project: ProjectId("proj-alpha".into()),
                repo: "api".into(),
                path: "deleted.bin".into(),
                choice: ManualConflictChoice::Delete,
            }]
        );
    }

    #[test]
    fn combined_diff_cache_invalidates_on_revision_change_and_rejects_stale_reply()
     {
        let mut view = ProjectWorkspaceViewState::default();
        let mut snap1 = base_snapshot(1);
        snap1.combined_files = vec![ProjectWorkspaceCombinedFile {
            repo: "api".into(),
            path: "src/auth.rs".into(),
            kind: ChangeKind::Modified,
            added: 1,
            removed: 1,
            touched_by: vec![run_id("run-a")],
        }];
        let key1 = snap1.diff_key_for("api");
        view.on_snapshot(&snap1);

        let ev = view.reduce(
            Some(&snap1),
            ProjectWorkspaceIntent::SelectFile(Some((
                "api".into(),
                "src/auth.rs".into(),
            ))),
        );
        assert_eq!(
            ev,
            vec![WorkspaceEvent::LoadProjectWorkspaceFileDiff {
                project: ProjectId("proj-alpha".into()),
                repo: "api".into(),
                path: "src/auth.rs".into(),
                diff_key: key1.clone(),
            }]
        );

        let mut diff_v1 =
            sample_diff("src/auth.rs", ChangeKind::Modified, 1, 1);
        diff_v1.hunks[0].lines[1].text = "old-body".into();
        view.on_file_diff(
            Some(&snap1),
            "api".into(),
            "src/auth.rs".into(),
            key1.clone(),
            Some(diff_v1.clone()),
            None,
        );
        assert_eq!(
            view.view_model(Some(&snap1)).selected_diff,
            Some(diff_v1.clone())
        );

        // Revision 2 keeps IDENTICAL kind/added/removed (1 add / 1 remove),
        // but advances `repo_revisions["api"]`.
        let mut snap2 = snap1.clone();
        snap2.revision = 2;
        let key2 = ("trunk-1".to_owned(), "m-api-2".to_owned());
        snap2.repo_revisions.insert("api".into(), key2.clone());
        let reload_events = view.on_snapshot(&snap2);
        assert_eq!(
            reload_events,
            vec![WorkspaceEvent::LoadProjectWorkspaceFileDiff {
                project: ProjectId("proj-alpha".into()),
                repo: "api".into(),
                path: "src/auth.rs".into(),
                diff_key: key2.clone(),
            }]
        );
        assert_eq!(view.view_model(Some(&snap2)).selected_diff, None);

        // Stale out-of-order reply for key1 must be rejected!
        view.on_file_diff(
            Some(&snap2),
            "api".into(),
            "src/auth.rs".into(),
            key1.clone(),
            Some(diff_v1.clone()),
            None,
        );
        assert_eq!(view.view_model(Some(&snap2)).selected_diff, None);

        // Reply for key2 is accepted, and a subsequent stale key1 reply must
        // not overwrite or erase it.
        let mut diff_v2 =
            sample_diff("src/auth.rs", ChangeKind::Modified, 1, 1);
        diff_v2.hunks[0].lines[1].text = "new-body".into();
        view.on_file_diff(
            Some(&snap2),
            "api".into(),
            "src/auth.rs".into(),
            key2,
            Some(diff_v2.clone()),
            None,
        );
        view.on_file_diff(
            Some(&snap2),
            "api".into(),
            "src/auth.rs".into(),
            key1,
            Some(diff_v1),
            None,
        );
        assert_eq!(view.view_model(Some(&snap2)).selected_diff, Some(diff_v2));
    }

    #[test]
    fn retry_refresh_intent_and_error_fields_project_into_view_model() {
        let mut view = ProjectWorkspaceViewState::default();
        let mut snap = base_snapshot(1);
        snap.repo_errors = vec![("web".into(), "broken checkout".into())];
        snap.omitted_large_files = vec![ProjectWorkspaceOmittedFile {
            repo: "api".into(),
            path: "blob.bin".into(),
            size: 2_000_000,
            max_size: 1_048_576,
        }];
        snap.origin_sync.fetch_errors =
            vec![("api".into(), "network timeout".into())];
        snap.origin_sync.up_to_date = false;

        view.on_snapshot(&snap);
        let vm = view.view_model(Some(&snap));
        assert_eq!(vm.repo_errors, snap.repo_errors);
        assert_eq!(vm.omitted_large_files, snap.omitted_large_files);
        assert_eq!(vm.origin_sync.fetch_errors, snap.origin_sync.fetch_errors);
        assert!(!vm.origin_sync.up_to_date);

        let ev = view.reduce(Some(&snap), ProjectWorkspaceIntent::RetryRefresh);
        assert_eq!(
            ev,
            vec![WorkspaceEvent::RefreshProjectWorkspace {
                project: ProjectId("proj-alpha".into()),
            }]
        );
    }

    #[test]
    fn discard_requires_confirmation_and_auto_clears_on_state_change() {
        let mut view = ProjectWorkspaceViewState::default();
        let mut dirty = base_snapshot(1);
        dirty.dirty_files = vec![
            dirty_mod("api", "src/a.rs", 3, 1),
            dirty_added("web", "src/b.ts", 4),
        ];
        dirty.dirty_added = 7;
        dirty.dirty_removed = 1;
        dirty.user_commits_above_megamerge = 2;
        view.on_snapshot(&dirty);

        // ConfirmDiscard without prior ClickDiscard must never emit an event.
        assert!(
            view.reduce(Some(&dirty), ProjectWorkspaceIntent::ConfirmDiscard)
                .is_empty()
        );
        assert!(view.confirming_discard.is_none());

        // ClickDiscard opens confirmation without emitting DiscardWorkspaceEdits.
        assert!(
            view.reduce(Some(&dirty), ProjectWorkspaceIntent::ClickDiscard)
                .is_empty()
        );
        let vm = view.view_model(Some(&dirty));
        assert!(vm.confirming_discard);
        assert_eq!(vm.dirty_repo_count, 2);
        assert_eq!(vm.dirty_file_count, 2);
        assert_eq!(vm.user_commits_above_megamerge, 2);

        // CancelDiscard clears confirmation without emitting an event.
        assert!(
            view.reduce(Some(&dirty), ProjectWorkspaceIntent::CancelDiscard)
                .is_empty()
        );
        assert!(!view.view_model(Some(&dirty)).confirming_discard);

        // ClickDiscard + ConfirmDiscard dispatches DiscardWorkspaceEdits once and clears.
        assert!(
            view.reduce(Some(&dirty), ProjectWorkspaceIntent::ClickDiscard)
                .is_empty()
        );
        assert_eq!(
            view.reduce(Some(&dirty), ProjectWorkspaceIntent::ConfirmDiscard),
            vec![WorkspaceEvent::DiscardWorkspaceEdits {
                project: ProjectId("proj-alpha".into()),
                expected: Some(dirty.discard_scope()),
            }]
        );
        assert!(view.confirming_discard.is_none());

        // Auto-clears on conflict, queued route, or clean snapshot.
        let _ = view.reduce(Some(&dirty), ProjectWorkspaceIntent::ClickDiscard);
        assert!(view.confirming_discard.is_some());
        let mut conflicted = dirty.clone();
        conflicted.revision = 2;
        conflicted.conflicts.push(ProjectWorkspaceConflict {
            colliding_runs: vec![run_id("run-a")],
            ..conflict("api", "src/a.rs", ConflictResolutionState::Unresolved)
        });
        view.on_snapshot(&conflicted);
        assert!(view.confirming_discard.is_none());

        view.on_snapshot(&dirty);
        let _ = view.reduce(Some(&dirty), ProjectWorkspaceIntent::ClickDiscard);
        assert!(view.confirming_discard.is_some());
        let mut queued = dirty.clone();
        queued.revision = 3;
        queued.queued_route = Some(QueuedWorkspaceRoute {
            target_run: run_id("run-a"),
            commit_title: "fix".into(),
            file_count: 2,
        });
        view.on_snapshot(&queued);
        assert!(view.confirming_discard.is_none());

        view.on_snapshot(&dirty);
        let _ = view.reduce(Some(&dirty), ProjectWorkspaceIntent::ClickDiscard);
        assert!(view.confirming_discard.is_some());
        let clean = base_snapshot(4);
        view.on_snapshot(&clean);
        assert!(view.confirming_discard.is_none());
    }

    #[test]
    fn terminal_picker_toggles_only_for_multi_repo_and_clears_on_dispatch() {
        let mut view = ProjectWorkspaceViewState::default();
        let multi = base_snapshot(1);
        view.on_snapshot(&multi);

        // Toggle open & close on multi-repo.
        assert!(
            view.reduce(
                Some(&multi),
                ProjectWorkspaceIntent::ToggleTerminalPicker,
            )
            .is_empty()
        );
        assert!(view.view_model(Some(&multi)).terminal_picker_open);

        assert!(
            view.reduce(
                Some(&multi),
                ProjectWorkspaceIntent::CloseTerminalPicker,
            )
            .is_empty()
        );
        assert!(!view.view_model(Some(&multi)).terminal_picker_open);

        // Opening a repo terminal closes the picker and dispatches the repo target.
        let _ = view
            .reduce(Some(&multi), ProjectWorkspaceIntent::ToggleTerminalPicker);
        assert_eq!(
            view.reduce(
                Some(&multi),
                ProjectWorkspaceIntent::ClickOpenTerminal {
                    repo: Some("web".into()),
                },
            ),
            vec![WorkspaceEvent::OpenProjectTerminal {
                project: ProjectId("proj-alpha".into()),
                repo: Some("web".into()),
            }]
        );
        assert!(!view.terminal_picker_open);

        // Shrinking to single repo auto-clears picker and refuses ToggleTerminalPicker.
        let _ = view
            .reduce(Some(&multi), ProjectWorkspaceIntent::ToggleTerminalPicker);
        assert!(view.terminal_picker_open);
        let mut single = multi.clone();
        single.revision = 2;
        single.repo_names = vec!["api".into()];
        view.on_snapshot(&single);
        assert!(!view.terminal_picker_open);
        let _ = view.reduce(
            Some(&single),
            ProjectWorkspaceIntent::ToggleTerminalPicker,
        );
        assert!(!view.terminal_picker_open);
    }

    #[test]
    fn discard_confirmation_invalidates_on_same_count_replacement_and_binds_exact_scope()
     {
        let mut view = ProjectWorkspaceViewState::default();
        let mut snap_a = base_snapshot(1);
        snap_a.dirty_files = vec![dirty_mod("api", "src/a.rs", 2, 0)];
        snap_a.repo_edit_identities.insert(
            "api".into(),
            WorkspaceRepoEditIdentity {
                megamerge_commit_id: "m-api-1".into(),
                wc_commit_id: "wc-api-a".into(),
                user_commits_above_megamerge: 0,
            },
        );
        view.on_snapshot(&snap_a);

        assert!(
            view.reduce(Some(&snap_a), ProjectWorkspaceIntent::ClickDiscard)
                .is_empty()
        );
        assert!(view.view_model(Some(&snap_a)).confirming_discard);

        // Replace with a different single file in repo `web` (same count = 1!).
        let mut snap_b = base_snapshot(2);
        snap_b.dirty_files = vec![dirty_mod("web", "src/b.tsx", 2, 0)];
        snap_b.repo_edit_identities.insert(
            "web".into(),
            WorkspaceRepoEditIdentity {
                megamerge_commit_id: "m-web-2".into(),
                wc_commit_id: "wc-web-b".into(),
                user_commits_above_megamerge: 0,
            },
        );
        view.on_snapshot(&snap_b);

        let vm_b = view.view_model(Some(&snap_b));
        assert!(
            !vm_b.confirming_discard,
            "same-count replacement must invalidate open discard confirmation"
        );
        assert!(vm_b.last_notice.is_some());
        assert!(
            view.reduce(Some(&snap_b), ProjectWorkspaceIntent::ConfirmDiscard)
                .is_empty(),
            "stale ConfirmDiscard must not emit DiscardWorkspaceEdits"
        );

        // Re-confirming binds to snap_b's exact scope.
        let _ =
            view.reduce(Some(&snap_b), ProjectWorkspaceIntent::ClickDiscard);
        assert_eq!(
            view.reduce(Some(&snap_b), ProjectWorkspaceIntent::ConfirmDiscard),
            vec![WorkspaceEvent::DiscardWorkspaceEdits {
                project: ProjectId("proj-alpha".into()),
                expected: Some(snap_b.discard_scope()),
            }]
        );
    }

    #[test]
    fn loading_view_model_and_filter_empty_states_are_distinct() {
        let loading = ProjectWorkspaceViewState::loading_view_model(
            ProjectId("proj-alpha".into()),
            vec!["api".into(), "web".into()],
        );
        assert!(!loading.snapshot_loaded);
        assert_eq!(loading.primary_action, None);
        assert_eq!(loading.surface, ProjectWorkspaceSurface::CombinedDiff);

        let mut view = ProjectWorkspaceViewState::default();
        let mut snap = base_snapshot(1);
        snap.combined_files.retain(|f| f.repo == "api");
        view.on_snapshot(&snap);

        let _ = view.reduce(
            Some(&snap),
            ProjectWorkspaceIntent::SetRepoFilter(Some("web".into())),
        );
        let filtered = view.view_model(Some(&snap));
        assert!(filtered.snapshot_loaded);
        assert!(filtered.visible_combined_files.is_empty());
        assert_eq!(filtered.total_combined_file_count, 1);

        let _ = view.reduce(Some(&snap), ProjectWorkspaceIntent::ClearFilters);
        let cleared = view.view_model(Some(&snap));
        assert_eq!(cleared.visible_combined_files.len(), 1);
        assert_eq!(cleared.repo_filter, None);
        assert_eq!(cleared.run_filter, None);
    }

    #[hegel::test(test_cases = 100)]
    fn combined_diff_requests_coalesce_and_current_success_wins(tc: TestCase) {
        let steps: Vec<usize> =
            tc.draw(gs::vecs(gs::integers().max_value(19)).max_size(50));
        let (repo, path) = ("api".to_owned(), "src/auth.rs".to_owned());
        let file = (repo.clone(), path.clone());
        let mut snapshots = [base_snapshot(1), base_snapshot(1)];
        snapshots[1].project = ProjectId("proj-beta".into());
        let mut views = [
            ProjectWorkspaceViewState::default(),
            ProjectWorkspaceViewState::default(),
        ];
        let mut selected = [false, false];
        let mut hidden = [false, false];
        let mut pending = BTreeSet::new();
        let mut outcomes = BTreeMap::new();

        for choice in steps {
            let project = choice % 2;
            let step = choice / 2;
            let view = &mut views[project];
            let snap = &mut snapshots[project];
            let current = snap.diff_key_for(&repo);
            let key = (snap.project.clone(), file.clone(), current.clone());
            let mut requested = false;
            let events = match step {
                0 | 1 | 2 => {
                    let intent = match step {
                        0 => ProjectWorkspaceIntent::SelectFile(Some(
                            file.clone(),
                        )),
                        1 => ProjectWorkspaceIntent::RetryFileDiff {
                            repo: repo.clone(),
                            path: path.clone(),
                        },
                        _ => ProjectWorkspaceIntent::SelectFile(None),
                    };
                    if step == 2 {
                        selected[project] = false;
                    } else if !hidden[project] {
                        selected[project] = true;
                        if !matches!(
                            outcomes.get(&key),
                            Some(CombinedDiffLoadState::Loaded(_))
                        ) && pending.insert(key.clone())
                        {
                            outcomes.remove(&key);
                            requested = true;
                        }
                    }
                    view.reduce(Some(snap), intent)
                }
                3 => {
                    hidden[project] = !hidden[project];
                    selected[project] = false;
                    let filter = hidden[project].then(|| "web".to_owned());
                    view.reduce(
                        Some(snap),
                        ProjectWorkspaceIntent::SetRepoFilter(filter),
                    )
                }
                4 => {
                    let observed =
                        pending.remove(&key) || outcomes.remove(&key).is_some();
                    let project_id = snap.project.clone();
                    *snap = base_snapshot(snap.revision + 1);
                    snap.project = project_id;
                    if selected[project] && observed {
                        pending.insert((
                            snap.project.clone(),
                            file.clone(),
                            snap.diff_key_for(&repo),
                        ));
                        requested = true;
                    }
                    view.on_snapshot(snap)
                }
                5..=8 => {
                    let incoming = if step == 8 {
                        base_snapshot(snap.revision.saturating_sub(1))
                            .diff_key_for(&repo)
                    } else {
                        current
                    };
                    let diff = (step == 5).then(|| {
                        let mut diff =
                            sample_diff(&path, ChangeKind::Modified, 4, 1);
                        diff.hunks[0].lines[0].text = format!(
                            "{} revision {}",
                            snap.project.0, snap.revision
                        );
                        diff
                    });
                    let error = (step == 6 || step == 8)
                        .then(|| "read failed".to_owned());
                    view.on_file_diff(
                        Some(snap),
                        repo.clone(),
                        path.clone(),
                        incoming,
                        diff.clone(),
                        error.clone(),
                    );
                    if step != 8 {
                        pending.remove(&key);
                        if !matches!(
                            outcomes.get(&key),
                            Some(CombinedDiffLoadState::Loaded(_))
                        ) {
                            let outcome = match (diff, error) {
                                (Some(diff), _) => {
                                    CombinedDiffLoadState::Loaded(diff)
                                }
                                (None, Some(message)) => {
                                    CombinedDiffLoadState::Failed { message }
                                }
                                (None, None) => {
                                    CombinedDiffLoadState::Unavailable {
                                        reason: None,
                                    }
                                }
                            };
                            outcomes.insert(key, outcome);
                        }
                    }
                    Vec::new()
                }
                _ => view.on_snapshot(snap),
            };
            let reply_key = snap.diff_key_for(&repo);
            let expected_events = requested.then(|| {
                WorkspaceEvent::LoadProjectWorkspaceFileDiff {
                    project: snap.project.clone(),
                    repo: repo.clone(),
                    path: path.clone(),
                    diff_key: reply_key,
                }
            });
            assert_eq!(events, expected_events.into_iter().collect::<Vec<_>>());

            for (index, (view, snap)) in
                views.iter().zip(&snapshots).enumerate()
            {
                let revision = snap.diff_key_for(&repo);
                let key =
                    (snap.project.clone(), file.clone(), revision.clone());
                assert_eq!(
                    view.pending_combined_diffs.get(&file),
                    pending.contains(&key).then_some(&revision),
                );
                let model = view.view_model(Some(snap));
                assert_eq!(
                    model.selected_file,
                    selected[index].then(|| file.clone())
                );
                let expected = selected[index].then(|| {
                    outcomes
                        .get(&key)
                        .cloned()
                        .unwrap_or(CombinedDiffLoadState::Loading)
                });
                assert_eq!(model.selected_diff_state, expected);
            }
        }
    }

    #[test]
    fn combined_diff_unavailable_error_retry_and_stale_reply_handling() {
        let mut view = ProjectWorkspaceViewState::default();
        let snap = base_snapshot(1);
        let key1 = snap.diff_key_for("api");
        view.on_snapshot(&snap);

        let _ = view.reduce(
            Some(&snap),
            ProjectWorkspaceIntent::SelectFile(Some((
                "api".into(),
                "src/auth.rs".into(),
            ))),
        );
        assert_eq!(
            view.view_model(Some(&snap)).selected_diff_state,
            Some(CombinedDiffLoadState::Loading)
        );

        // No-body reply -> Unavailable (not stuck on Loading).
        view.on_file_diff(
            Some(&snap),
            "api".into(),
            "src/auth.rs".into(),
            key1.clone(),
            None,
            None,
        );
        assert_eq!(
            view.view_model(Some(&snap)).selected_diff_state,
            Some(CombinedDiffLoadState::Unavailable { reason: None })
        );

        // Retry resets to Loading and re-emits LoadProjectWorkspaceFileDiff.
        let retry_ev = view.reduce(
            Some(&snap),
            ProjectWorkspaceIntent::RetryFileDiff {
                repo: "api".into(),
                path: "src/auth.rs".into(),
            },
        );
        assert_eq!(
            retry_ev,
            vec![WorkspaceEvent::LoadProjectWorkspaceFileDiff {
                project: ProjectId("proj-alpha".into()),
                repo: "api".into(),
                path: "src/auth.rs".into(),
                diff_key: key1.clone(),
            }]
        );
        assert_eq!(
            view.view_model(Some(&snap)).selected_diff_state,
            Some(CombinedDiffLoadState::Loading)
        );

        // Host error -> Failed with message.
        view.on_file_diff(
            Some(&snap),
            "api".into(),
            "src/auth.rs".into(),
            key1.clone(),
            None,
            Some("repo locked".into()),
        );
        assert_eq!(
            view.view_model(Some(&snap)).selected_diff_state,
            Some(CombinedDiffLoadState::Failed {
                message: "repo locked".into(),
            })
        );

        // Retry -> successful load.
        let _ = view.reduce(
            Some(&snap),
            ProjectWorkspaceIntent::RetryFileDiff {
                repo: "api".into(),
                path: "src/auth.rs".into(),
            },
        );
        let diff = sample_diff("src/auth.rs", ChangeKind::Modified, 4, 1);
        view.on_file_diff(
            Some(&snap),
            "api".into(),
            "src/auth.rs".into(),
            key1,
            Some(diff.clone()),
            None,
        );
        assert_eq!(
            view.view_model(Some(&snap)).selected_diff_state,
            Some(CombinedDiffLoadState::Loaded(diff.clone()))
        );

        // Stale out-of-order error for old key does not clobber Loaded.
        view.on_file_diff(
            Some(&snap),
            "api".into(),
            "src/auth.rs".into(),
            ("trunk-0".into(), "m-api-0".into()),
            None,
            Some("late failure".into()),
        );
        assert_eq!(
            view.view_model(Some(&snap)).selected_diff_state,
            Some(CombinedDiffLoadState::Loaded(diff))
        );
    }

    #[test]
    fn pending_move_blocks_duplicate_dispatch_and_handles_queued_applied_and_failed()
     {
        let mut view = ProjectWorkspaceViewState::default();
        let mut dirty = base_snapshot(1);
        dirty
            .dirty_files
            .push(dirty_mod("api", "src/auth.rs", 2, 0));
        view.on_snapshot(&dirty);
        let _ = view.reduce(
            Some(&dirty),
            ProjectWorkspaceIntent::EditCommitTitle("Keep my summary".into()),
        );

        let first =
            view.reduce(Some(&dirty), ProjectWorkspaceIntent::ClickMoveToRun);
        assert_eq!(first.len(), 1);
        let vm_pending = view.view_model(Some(&dirty));
        assert!(!vm_pending.can_move_to_run);
        assert_eq!(
            vm_pending.move_feedback,
            Some(WorkspaceMoveFeedback::Pending {
                target_run: run_id("run-a"),
            })
        );

        // Repeat click before acknowledgment emits nothing.
        assert!(
            view.reduce(Some(&dirty), ProjectWorkspaceIntent::ClickMoveToRun)
                .is_empty()
        );

        // Host failure clears pending guard, shows Failed, and preserves summary.
        view.on_move_failed(None, "target busy".into());
        let vm_failed = view.view_model(Some(&dirty));
        assert!(vm_failed.can_move_to_run);
        assert_eq!(vm_failed.commit_title, "Keep my summary");
        assert_eq!(
            vm_failed.move_feedback,
            Some(WorkspaceMoveFeedback::Failed {
                target_run: run_id("run-a"),
                message: "target busy".into(),
            })
        );

        // Retry -> host queues move while target run is mid-turn.
        assert_eq!(
            view.reduce(Some(&dirty), ProjectWorkspaceIntent::ClickMoveToRun)
                .len(),
            1
        );
        let mut queued = dirty.clone();
        queued.revision = 2;
        queued.queued_route = Some(QueuedWorkspaceRoute {
            target_run: run_id("run-a"),
            commit_title: "Keep my summary".into(),
            file_count: 1,
        });
        view.on_snapshot(&queued);
        assert_eq!(
            view.view_model(Some(&queued)).move_feedback,
            Some(WorkspaceMoveFeedback::Queued {
                target_run: run_id("run-a"),
                file_count: 1,
            })
        );

        // Clean snapshot after turn completes -> transitions to Applied.
        let clean = base_snapshot(3);
        view.on_snapshot(&clean);
        assert_eq!(
            view.view_model(Some(&clean)).move_feedback,
            Some(WorkspaceMoveFeedback::Applied {
                target_run: run_id("run-a"),
            })
        );
    }

    #[test]
    fn extract_correlates_exact_request_ignores_unrelated_run_and_handles_ordering()
     {
        let mut view = ProjectWorkspaceViewState::default();
        let mut dirty = base_snapshot(1);
        dirty.dirty_files.push(dirty_added("api", "src/new.rs", 5));
        view.on_snapshot(&dirty);

        let ev = view.reduce(
            Some(&dirty),
            ProjectWorkspaceIntent::ClickStartNewRun {
                model: sample_model(),
                request: Some("req-extract-1".into()),
            },
        );
        assert_eq!(
            ev,
            vec![WorkspaceEvent::StartRunFromWorkspace {
                project: ProjectId("proj-alpha".into()),
                title: String::new(),
                model: sample_model(),
                request: Some("req-extract-1".into()),
            }]
        );
        assert_eq!(
            view.view_model(Some(&dirty)).extract_outcome,
            Some(WorkspaceExtractOutcome::Pending)
        );

        // Concurrent unrelated run does not match or clear Pending.
        assert!(!view.on_extracted_run(
            &run_id("run-other"),
            "Unrelated",
            Some("req-other"),
        ));
        assert!(!view.on_extracted_run(
            &run_id("run-other"),
            "Unrelated",
            None
        ));
        assert_eq!(
            view.view_model(Some(&dirty)).extract_outcome,
            Some(WorkspaceExtractOutcome::Pending)
        );

        // Clean snapshot arrives BEFORE matching HostUpdate::Run.
        let clean = base_snapshot(2);
        view.on_snapshot(&clean);
        assert!(view.pending_extract.is_some());

        // Matching HostUpdate::Run completes the handoff with file count.
        assert!(view.on_extracted_run(
            &run_id("run-created"),
            "Extracted work",
            Some("req-extract-1"),
        ));
        assert_eq!(
            view.view_model(Some(&clean)).extract_outcome,
            Some(WorkspaceExtractOutcome::Created {
                run: run_id("run-created"),
                title: "Extracted work".into(),
                file_count: 1,
            })
        );

        // Dependency block clears pending_extract distinctly.
        let mut dirty2 = dirty.clone();
        dirty2.revision = 3;
        view.on_snapshot(&dirty2);
        let _ = view.reduce(
            Some(&dirty2),
            ProjectWorkspaceIntent::ClickStartNewRun {
                model: sample_model(),
                request: Some("req-extract-2".into()),
            },
        );
        let mut blocked = dirty2.clone();
        blocked.revision = 4;
        blocked.dependency_block = Some(WorkspaceDependencyBlock {
            blocking_runs: vec![run_id("run-a")],
            paths: vec!["src/new.rs".into()],
            commit_title: String::new(),
        });
        view.on_snapshot(&blocked);
        assert!(view.pending_extract.is_none());
        assert_eq!(view.view_model(Some(&blocked)).extract_outcome, None);
    }

    #[hegel::test(test_cases = 250)]
    fn project_workspace_ui_reducer_state_machine_laws(tc: TestCase) {
        hegel::stateful::machine(WorkspaceReducerMachine::new())
            .steps(35)
            .run(tc);
    }
}

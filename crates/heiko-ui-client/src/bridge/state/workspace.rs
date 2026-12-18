//! Typed bridge state structs for `workspace_rail`, `workspace_diff`,
//! `workspace_conflicts`, `workspace_move`, `workspace_extract`, and
//! `workspace_discard`.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceModelRef {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub model: String,
    pub effort: String,
    pub speed: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OriginSyncState {
    pub up_to_date: bool,
    pub behind_commits: usize,
}

impl Default for OriginSyncState {
    fn default() -> Self {
        Self {
            up_to_date: true,
            behind_commits: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceQueuedRoute {
    pub target_run: String,
    pub commit_title: String,
    pub file_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceRailRun {
    pub id: String,
    pub title: String,
    pub status: &'static str,
    pub running: bool,
    pub excluded: bool,
    pub optimistic_pending: bool,
    pub touched_repos: Vec<String>,
    pub conflicted: bool,
    pub needs_rebase: bool,
    pub main_conflict_paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_route: Option<WorkspaceQueuedRoute>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceRepoError {
    pub repo: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceOmittedFile {
    pub repo: String,
    pub path: String,
    pub size: u64,
    pub max_size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceMoveFeedback {
    Pending {
        target_run: String,
        target_title: String,
    },
    Queued {
        target_run: String,
        target_title: String,
        file_count: usize,
    },
    Applied {
        target_run: String,
        target_title: String,
    },
    Failed {
        target_run: String,
        target_title: String,
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceExtractOutcome {
    Pending,
    Created {
        run: String,
        title: String,
        file_count: usize,
    },
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct WorkspaceRailState {
    pub project: String,
    pub snapshot_revision: u64,
    pub snapshot_loaded: bool,
    pub surface: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_action: Option<&'static str>,
    pub can_open_terminal: bool,
    pub can_open_editor: bool,
    pub resolving_with_agent: bool,
    pub terminal_picker_open: bool,
    pub has_dirty: bool,
    pub dirty_added: usize,
    pub dirty_removed: usize,
    pub user_commits_above_megamerge: usize,
    pub repo_names: Vec<String>,
    pub included_run_count: usize,
    pub runs: Vec<WorkspaceRailRun>,
    pub origin_sync: OriginSyncState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_notice: Option<String>,
    pub repo_errors: Vec<WorkspaceRepoError>,
    pub omitted_large_files: Vec<WorkspaceOmittedFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub move_feedback: Option<WorkspaceMoveFeedback>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extract_outcome: Option<WorkspaceExtractOutcome>,
    pub has_surface: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceRunLabel {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceDiffFile {
    pub repo: String,
    pub path: String,
    pub kind: &'static str,
    pub added: usize,
    pub removed: usize,
    pub touched_by: Vec<String>,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceDiffSelectedState {
    Loaded {
        slot: &'static str,
    },
    Unavailable {
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Failed {
        message: String,
    },
    Loading,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct WorkspaceDiffState {
    pub project: String,
    pub snapshot_revision: u64,
    pub snapshot_loaded: bool,
    pub repo_names: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_filter: Option<String>,
    pub runs: Vec<WorkspaceRunLabel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_filter: Option<String>,
    pub total_file_count: usize,
    pub has_repo_errors: bool,
    pub has_omitted_files: bool,
    pub files: Vec<WorkspaceDiffFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_state: Option<WorkspaceDiffSelectedState>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceConflictItem {
    pub repo: String,
    pub path: String,
    pub colliding_runs: Vec<String>,
    pub resolution_state: &'static str,
    pub added: usize,
    pub removed: usize,
    pub can_open_editor: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_preview: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceConflictsState {
    pub project: String,
    pub snapshot_revision: u64,
    pub multi_repo: bool,
    pub resolving_with_agent: bool,
    pub selected_model: WorkspaceModelRef,
    pub colliding_runs: Vec<WorkspaceRunLabel>,
    pub conflicts: Vec<WorkspaceConflictItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceTargetRun {
    pub id: String,
    pub title: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceDependencyBlock {
    pub blocking_runs: Vec<String>,
    pub first_run_id: String,
    pub first_run_title: String,
    pub paths: Vec<String>,
    pub selected_model: WorkspaceModelRef,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceQueuedSlip {
    pub target_title: String,
    pub file_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceDirtyFile {
    pub repo: String,
    pub path: String,
    pub kind: &'static str,
    pub added: usize,
    pub removed: usize,
    pub selected: bool,
    pub can_open_editor: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceMoveState {
    pub project: String,
    pub snapshot_revision: u64,
    pub multi_repo: bool,
    pub dirty_file_count: usize,
    pub dirty_repo_count: usize,
    pub dirty_added: usize,
    pub dirty_removed: usize,
    pub user_commits_above_megamerge: usize,
    pub target_runs: Vec<WorkspaceTargetRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_run: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_title: Option<String>,
    pub can_move_to_run: bool,
    pub can_start_new_run: bool,
    pub can_discard: bool,
    pub confirming_discard: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discard_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub move_pending_title: Option<String>,
    pub extract_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependency: Option<WorkspaceDependencyBlock>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_slip: Option<WorkspaceQueuedSlip>,
    pub dirty_files: Vec<WorkspaceDirtyFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceExtractState {
    pub project: String,
    pub snapshot_revision: u64,
    pub can_start: bool,
    pub phase: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<WorkspaceModelRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_run: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_title: Option<String>,
    pub file_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceDiscardRepo {
    pub repo: String,
    pub megamerge_commit_id: String,
    pub wc_commit_id: String,
    pub user_commits_above_megamerge: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceDiscardFile {
    pub repo: String,
    pub path: String,
    pub kind: &'static str,
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceDiscardState {
    pub project: String,
    pub snapshot_revision: u64,
    pub phase: &'static str,
    pub can_offer: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    pub repos: Vec<WorkspaceDiscardRepo>,
    pub files: Vec<WorkspaceDiscardFile>,
    pub user_commits_above_megamerge: usize,
}

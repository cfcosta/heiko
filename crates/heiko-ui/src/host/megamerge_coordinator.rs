//! Pure decision and crash-recovery logic for always-on project megamerge
//! orchestration (ADR 0078):
//! - Per-project exponential backoff and retry-pause scheduling
//!   ([`RefreshBackoff`], [`RefreshEligibility`]).
//! - Atomic queued-route + pinned-patch state ([`QueuedRouteState`]).
//! - Durable multi-repository Workspace op-journal ([`PendingWorkspaceOp`],
//!   [`PendingWorkspaceOpKind`], [`PendingWorkspaceRepoStep`]) and its
//!   idempotent crash-recovery predicates.

use std::{collections::BTreeMap, path::PathBuf, time::Duration};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{ProjectId, RepoId, vcs::PinnedPatch};
use heiko_ui_state::project_workspace::QueuedWorkspaceRoute;

/// Maximum automatic retries for a persistently failing dirty-project refresh
/// before pausing until `wanted_seq` advances or an explicit retry arrives.
pub const MAX_REFRESH_RETRIES: u32 = 4;

/// Base exponential backoff delay for retrying a failing project refresh.
pub const REFRESH_BACKOFF_BASE: Duration = Duration::from_millis(250);

/// Maximum exponential backoff delay between automatic refresh retries.
pub const REFRESH_BACKOFF_CAP: Duration = Duration::from_secs(5);

/// Computes the exponential backoff delay for `consecutive_failures` (1-based).
pub fn compute_backoff_delay(consecutive_failures: u32) -> Duration {
    let exp = consecutive_failures.saturating_sub(1).min(6);
    REFRESH_BACKOFF_BASE
        .saturating_mul(1u32 << exp)
        .min(REFRESH_BACKOFF_CAP)
}

/// Scheduling decision for a single project's dirty-refresh worker poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshEligibility {
    /// `wanted_seq == done_seq`; nothing to refresh.
    Clean,
    /// Persistent failures hit [`MAX_REFRESH_RETRIES`] at this `wanted_seq`
    /// and automatic retries are paused until a new dirty event arrives.
    Paused,
    /// Backoff timer has not elapsed yet; wake up at the returned instant.
    WaitingUntil(tokio::time::Instant),
    /// Project is due for a refresh pass for `wanted_seq`.
    Due(u64),
}

/// Per-project retry/backoff state for the dirty-project refresh worker.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct RefreshBackoff {
    pub consecutive_failures: u32,
    pub next_retry_at: Option<tokio::time::Instant>,
    pub paused_at_seq: Option<u64>,
}

impl RefreshBackoff {
    /// Clears any active pause or pending retry timer when a new dirty event
    /// arrives so the worker attempts a fresh refresh immediately.
    pub fn mark_dirty(&mut self) {
        self.paused_at_seq = None;
        self.next_retry_at = None;
    }

    /// Resets failure count and timers after a clean refresh.
    pub fn reset(&mut self) {
        self.consecutive_failures = 0;
        self.next_retry_at = None;
        self.paused_at_seq = None;
    }

    /// Records a failed refresh attempt at `attempted_seq`, either pausing
    /// once [`MAX_REFRESH_RETRIES`] is reached or scheduling exponential
    /// backoff from `now`.
    pub fn record_failure(
        &mut self,
        attempted_seq: u64,
        now: tokio::time::Instant,
    ) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= MAX_REFRESH_RETRIES {
            self.paused_at_seq = Some(attempted_seq);
            self.next_retry_at = None;
        } else {
            let delay = compute_backoff_delay(self.consecutive_failures);
            self.next_retry_at = Some(now + delay);
        }
    }

    /// Evaluates whether a project with `(wanted_seq, done_seq)` is clean,
    /// paused, waiting on backoff, or due for a refresh at `now`.
    pub fn poll_eligibility(
        &self,
        wanted_seq: u64,
        done_seq: u64,
        now: tokio::time::Instant,
    ) -> RefreshEligibility {
        if wanted_seq == done_seq {
            return RefreshEligibility::Clean;
        }
        if self.paused_at_seq == Some(wanted_seq) {
            return RefreshEligibility::Paused;
        }
        if let Some(retry_at) = self.next_retry_at
            && retry_at > now
        {
            return RefreshEligibility::WaitingUntil(retry_at);
        }
        RefreshEligibility::Due(wanted_seq)
    }
}

/// Atomic queued-route state coupling the user-visible [`QueuedWorkspaceRoute`]
/// with the exact per-repository [`PinnedPatch`]es captured at confirmation
/// time so the two can never drift out of sync.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct QueuedRouteState {
    route: Option<QueuedWorkspaceRoute>,
    patches: BTreeMap<RepoId, PinnedPatch>,
}

impl QueuedRouteState {
    pub fn enqueue(
        &mut self,
        route: QueuedWorkspaceRoute,
        patches: BTreeMap<RepoId, PinnedPatch>,
    ) {
        self.route = Some(route);
        self.patches = patches;
    }

    pub fn clear(&mut self) {
        self.route = None;
        self.patches.clear();
    }

    pub fn is_targeting(&self, run: &RunId) -> bool {
        self.route.as_ref().is_some_and(|q| &q.target_run == run)
    }

    /// Clears the queued route only if it targets `run`; returns whether it
    /// was cleared.
    pub fn clear_if_target(&mut self, run: &RunId) -> bool {
        if self.is_targeting(run) {
            self.clear();
            true
        } else {
            false
        }
    }

    pub fn route(&self) -> Option<&QueuedWorkspaceRoute> {
        self.route.as_ref()
    }

    pub fn route_cloned(&self) -> Option<QueuedWorkspaceRoute> {
        self.route.clone()
    }

    pub fn patches_cloned(&self) -> BTreeMap<RepoId, PinnedPatch> {
        self.patches.clone()
    }

    /// Synchronizes stored route with a newly built snapshot's `queued_route`:
    /// if the snapshot dropped it (`None`), clears pinned patches too.
    pub fn sync_from_snapshot(
        &mut self,
        snapshot_route: Option<QueuedWorkspaceRoute>,
    ) {
        match snapshot_route {
            None => self.clear(),
            Some(route) => self.route = Some(route),
        }
    }
}

/// Durable journal for multi-repository Workspace move, extract, and fork
/// operations so a crash or partial failure after repo 0 completes idempotently
/// on recovery without losing edits or transcript links.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingWorkspaceOp {
    pub op_id: String,
    pub project: ProjectId,
    pub kind: PendingWorkspaceOpKind,
    pub target_run: RunId,
    pub commit_title: String,
    pub repos: Vec<PendingWorkspaceRepoStep>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PendingWorkspaceOpKind {
    Move {
        latest_turn: u32,
        target_ws_name: Option<String>,
        home_repo_id: Option<RepoId>,
    },
    Extract {
        ws_name: String,
        run_root_dir: PathBuf,
        model: String,
        effort: String,
    },
    Fork {
        parent_run: RunId,
        ws_name: String,
        run_root_dir: PathBuf,
        model: String,
        effort: String,
        fork_turn: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingWorkspaceRepoStep {
    pub repo_id: RepoId,
    pub repo_name: String,
    pub pinned: Option<PinnedPatch>,
    pub prior_run_head: Option<String>,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub link_written: bool,
    #[serde(default)]
    pub commit_id: Option<String>,
    #[serde(default)]
    pub change_id: Option<String>,
    #[serde(default)]
    pub paths: Vec<String>,
}

impl PendingWorkspaceRepoStep {
    /// Returns whether a `Move` step already committed its change to the
    /// target run before a crash (so recovery skips re-running
    /// `move_megamerge_to_run` and proceeds directly to transcript link
    /// persistence).
    pub fn is_move_already_committed(
        &self,
        current_head: Option<&str>,
        current_description: Option<&str>,
        commit_title: &str,
    ) -> bool {
        let Some(head) = current_head else {
            return false;
        };
        if self.prior_run_head.as_deref() == Some(head) {
            return false;
        }
        current_description
            .is_some_and(|desc| desc.trim() == commit_title.trim())
    }

    pub fn mark_done_with_commit(
        &mut self,
        commit_id: String,
        change_id: Option<String>,
        paths: Vec<String>,
    ) {
        self.commit_id = Some(commit_id);
        if let Some(cid) = change_id {
            self.change_id = Some(cid);
        }
        self.paths = paths;
        self.done = true;
    }

    pub fn mark_done_empty(&mut self) {
        self.done = true;
    }
}

impl PendingWorkspaceOp {
    /// Returns the included run list with `target_run` appended when `self` is
    /// an `Extract` operation and `target_run` is not already present.
    pub fn effective_included_runs(
        &self,
        included_runs: &[RunId],
    ) -> Vec<RunId> {
        let mut with_new = included_runs.to_vec();
        if matches!(self.kind, PendingWorkspaceOpKind::Extract { .. })
            && !with_new.contains(&self.target_run)
        {
            with_new.push(self.target_run.clone());
        }
        with_new
    }

    /// Formats a routed path for user-facing notices, prefixing `repo_name/`
    /// when the project has multiple repositories.
    pub fn format_routed_path(
        repo_name: &str,
        path: &str,
        multi_repo: bool,
    ) -> String {
        if multi_repo {
            format!("{repo_name}/{path}")
        } else {
            path.to_owned()
        }
    }

    pub fn all_steps_done(&self) -> bool {
        self.repos.iter().all(|s| s.done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_progresses_exponentially_pauses_at_cap_and_resets_on_dirty() {
        let t0 = tokio::time::Instant::now();
        let mut bo = RefreshBackoff::default();

        assert_eq!(bo.poll_eligibility(0, 0, t0), RefreshEligibility::Clean);
        assert_eq!(bo.poll_eligibility(1, 0, t0), RefreshEligibility::Due(1));

        // Failure 1 -> 250ms
        bo.record_failure(1, t0);
        assert_eq!(bo.consecutive_failures, 1);
        assert_eq!(
            bo.poll_eligibility(1, 0, t0),
            RefreshEligibility::WaitingUntil(t0 + Duration::from_millis(250))
        );
        assert_eq!(
            bo.poll_eligibility(1, 0, t0 + Duration::from_millis(250)),
            RefreshEligibility::Due(1)
        );

        // Failure 2 -> 500ms, Failure 3 -> 1000ms
        bo.record_failure(1, t0);
        assert_eq!(bo.next_retry_at, Some(t0 + Duration::from_millis(500)));
        bo.record_failure(1, t0);
        assert_eq!(bo.next_retry_at, Some(t0 + Duration::from_secs(1)));

        // Failure 4 -> paused at seq 1
        bo.record_failure(1, t0);
        assert_eq!(bo.poll_eligibility(1, 0, t0), RefreshEligibility::Paused);
        // Advancing wanted_seq unpauses even before mark_dirty
        assert_eq!(bo.poll_eligibility(2, 0, t0), RefreshEligibility::Due(2));

        // mark_dirty unpauses seq 1 immediately
        bo.mark_dirty();
        assert_eq!(bo.poll_eligibility(1, 0, t0), RefreshEligibility::Due(1));

        // reset clears consecutive_failures
        bo.reset();
        assert_eq!(bo.consecutive_failures, 0);
        assert_eq!(bo.paused_at_seq, None);
        assert_eq!(bo.next_retry_at, None);
    }

    #[test]
    fn queued_route_state_keeps_route_and_patches_coupled() {
        let run_a = RunId("run-a".into());
        let run_b = RunId("run-b".into());
        let mut state = QueuedRouteState::default();
        let mut patches = BTreeMap::new();
        patches.insert(
            RepoId("r1".into()),
            PinnedPatch {
                m_commit_id: "m1".into(),
                wc_commit_id: "w1".into(),
            },
        );
        state.enqueue(
            QueuedWorkspaceRoute {
                target_run: run_a.clone(),
                commit_title: "feat: x".into(),
                file_count: 1,
            },
            patches,
        );

        assert!(state.is_targeting(&run_a));
        assert!(!state.is_targeting(&run_b));
        assert!(!state.clear_if_target(&run_b));
        assert!(state.route().is_some());
        assert_eq!(state.patches_cloned().len(), 1);

        // Snapshot dropping queued_route clears patches too.
        state.sync_from_snapshot(None);
        assert!(state.route().is_none());
        assert!(state.patches_cloned().is_empty());
    }

    #[test]
    fn move_step_recovery_detects_prior_commit_only_when_head_and_title_match()
    {
        let step = PendingWorkspaceRepoStep {
            repo_id: RepoId("r1".into()),
            repo_name: "api".into(),
            pinned: None,
            prior_run_head: Some("old-head".into()),
            done: false,
            link_written: false,
            commit_id: None,
            change_id: None,
            paths: Vec::new(),
        };

        assert!(!step.is_move_already_committed(None, None, "fix: bug"));
        assert!(!step.is_move_already_committed(
            Some("old-head"),
            Some("fix: bug"),
            "fix: bug"
        ));
        assert!(!step.is_move_already_committed(
            Some("new-head"),
            Some("other commit"),
            "fix: bug"
        ));
        assert!(step.is_move_already_committed(
            Some("new-head"),
            Some("  fix: bug\n"),
            "fix: bug"
        ));
    }
}
